use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use rayon::prelude::*;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inspector::PhotoIssue;
use crate::library::{AlbumSidecar, PhotoItem};

const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GPhotosAlbum {
    pub media_key: String,
    pub title: String,
    pub item_count: usize,
    pub is_shared: bool,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GPhotosMediaItem {
    pub media_key: String,
    pub url_base: String,
    pub width: u32,
    pub height: u32,
    pub timestamp_ms: u64,
    pub is_video: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedPhotoMeta {
    pub descriptor: Vec<f32>,
    pub sharpness: f32,
    pub quality_score: f32,
    pub focus_point: (f32, f32),
    pub issues: Vec<PhotoIssue>,
    pub seed_rgb: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AlbumDiskCache {
    pub album_title: String,
    pub items: Vec<GPhotosMediaItem>,
    pub analysis: HashMap<String, CachedPhotoMeta>,
}

pub fn load_album_cache(album_dir: &Path) -> Option<AlbumDiskCache> {
    let path = album_dir.join("manifest.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_album_cache(album_dir: &Path, cache: &AlbumDiskCache) {
    let _ = fs::create_dir_all(album_dir);
    let path = album_dir.join("manifest.json");
    let tmp = album_dir.join("manifest.json.tmp");
    if let Ok(json) = serde_json::to_string(cache)
        && fs::write(&tmp, json).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

#[derive(Debug, Clone, Default)]
pub struct GPhotosBenchStats {
    pub account: String,
    pub album_title: String,
    pub total_items: usize,
    pub photo_count: usize,
    pub video_skipped: usize,
    pub connect_ms: u128,
    pub list_items_ms: u128,
    pub download_ms: u128,
    pub bytes_downloaded: u64,
    pub cached_hits: usize,
    pub failed_downloads: usize,
}

#[derive(Debug, Clone)]
struct WizSession {
    at: String,
    f_sid: String,
    bl: String,
    path: String,
    source_path: String,
    account: String,
}

#[derive(Clone)]
pub struct GPhotosClient {
    http: Client,
    wiz: WizSession,
}

impl GPhotosClient {
    pub fn account(&self) -> &str {
        &self.wiz.account
    }

    pub fn connect_from_browser(
        preferred_slot: Option<usize>,
    ) -> Result<(Self, Vec<GPhotosAlbum>, usize, u128)> {
        let t0 = Instant::now();
        let db = discover_browser_cookie_db()
            .ok_or_else(|| anyhow!("No Firefox or Zen Browser cookie database found"))?;
        let jar = load_google_cookie_jar(&db)?;

        let http = Client::builder()
            .cookie_provider(jar)
            .timeout(Duration::from_secs(45))
            .pool_max_idle_per_host(40)
            .build()?;

        if let Some(slot) = preferred_slot
            && let Ok(wiz) = fetch_wiz_session(&http, Some(slot))
        {
            let client = Self {
                http: http.clone(),
                wiz,
            };
            if let Ok(mut albums) = client.list_albums()
                && !albums.is_empty()
            {
                albums.sort_by(|a, b| {
                    b.item_count
                        .cmp(&a.item_count)
                        .then_with(|| a.title.cmp(&b.title))
                });
                return Ok((client, albums, slot, t0.elapsed().as_millis()));
            }
        }

        let errors = std::sync::Mutex::new(Vec::<String>::new());
        let results: Vec<(usize, Self, Vec<GPhotosAlbum>)> = [0usize, 1, 2, 3]
            .par_iter()
            .filter_map(|&slot| {
                let wiz = match fetch_wiz_session(&http, Some(slot)) {
                    Ok(w) => w,
                    Err(e) => {
                        if let Ok(mut errs) = errors.lock() {
                            errs.push(format!("slot {slot}: {e}"));
                        }
                        return None;
                    }
                };
                let client = Self {
                    http: http.clone(),
                    wiz,
                };
                let mut albums = match client.list_albums() {
                    Ok(a) => a,
                    Err(e) => {
                        if let Ok(mut errs) = errors.lock() {
                            errs.push(format!("slot {slot} albums: {e}"));
                        }
                        return None;
                    }
                };
                albums.sort_by(|a, b| {
                    b.item_count
                        .cmp(&a.item_count)
                        .then_with(|| a.title.cmp(&b.title))
                });
                Some((slot, client, albums))
            })
            .collect();

        let best = results.into_iter().max_by_key(|(_, _, albums)| {
            let total: usize = albums.iter().map(|a| a.item_count).sum();
            (albums.len(), total)
        });

        let (slot, client, albums) = best.ok_or_else(|| {
            let detail = errors
                .into_inner()
                .map(|v| v.join("; "))
                .unwrap_or_default();
            anyhow!("Could not authenticate with Google Photos ({detail})")
        })?;
        Ok((client, albums, slot, t0.elapsed().as_millis()))
    }

    pub fn rpc(&self, rpcid: &str, request_data: &Value) -> Result<Value> {
        let req_str = serde_json::to_string(request_data)?;
        let wrapped = serde_json::json!([[[rpcid, req_str, Value::Null, "generic"]]]);
        let form = [
            ("f.req", serde_json::to_string(&wrapped)?),
            ("at", self.wiz.at.clone()),
        ];

        let mut url = url::Url::parse(&format!(
            "https://photos.google.com{}data/batchexecute",
            self.wiz.path
        ))?;
        url.query_pairs_mut()
            .append_pair("rpcids", rpcid)
            .append_pair("source-path", &self.wiz.source_path)
            .append_pair("f.sid", &self.wiz.f_sid)
            .append_pair("bl", &self.wiz.bl)
            .append_pair("pageId", "none")
            .append_pair("rt", "c");

        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(BROWSER_UA));
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded;charset=UTF-8"),
        );
        headers.insert(ORIGIN, HeaderValue::from_static("https://photos.google.com"));
        headers.insert(REFERER, HeaderValue::from_static("https://photos.google.com/"));
        headers.insert("X-Same-Domain", HeaderValue::from_static("1"));

        let backoffs = [2u64, 5, 12];
        for attempt in 0..=backoffs.len() {
            let resp = self
                .http
                .post(url.clone())
                .headers(headers.clone())
                .form(&form)
                .send();
            let text = match resp {
                Ok(r) if r.status().is_success() => r.text()?,
                Ok(r) if matches!(r.status().as_u16(), 429 | 500 | 502 | 503 | 504) && attempt < backoffs.len() => {
                    std::thread::sleep(Duration::from_secs(backoffs[attempt]));
                    continue;
                }
                Ok(r) => anyhow::bail!("Google Photos RPC {rpcid} HTTP {}", r.status()),
                Err(_) if attempt < backoffs.len() => {
                    std::thread::sleep(Duration::from_secs(backoffs[attempt]));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };

            let Some(line) = text.lines().find(|l| l.contains("wrb.fr")) else {
                if attempt < backoffs.len() {
                    std::thread::sleep(Duration::from_secs(backoffs[attempt]));
                    continue;
                }
                anyhow::bail!("Missing wrb.fr envelope in {rpcid} response");
            };

            let outer: Value = serde_json::from_str(line)?;
            let envelope = outer
                .get(0)
                .ok_or_else(|| anyhow!("Malformed wrb.fr array for {rpcid}"))?;
            let payload_str = envelope.get(2).and_then(Value::as_str).unwrap_or("");
            if payload_str.is_empty() {
                if attempt < backoffs.len() {
                    std::thread::sleep(Duration::from_secs(backoffs[attempt]));
                    continue;
                }
                anyhow::bail!("Empty RPC payload for {rpcid}");
            }
            return Ok(serde_json::from_str(payload_str)?);
        }
        anyhow::bail!("RPC {rpcid} exhausted retries")
    }

    pub fn list_albums(&self) -> Result<Vec<GPhotosAlbum>> {
        let mut albums = Vec::new();
        let mut page_id: Option<String> = None;
        let mut seen = HashSet::new();

        loop {
            let req = serde_json::json!([page_id, null, null, null, 1, null, null, 100, [2], 5]);
            let data = self.rpc("Z5xsfc", &req)?;
            if let Some(items) = data.get(0).and_then(Value::as_array) {
                for a in items {
                    let Some(arr) = a.as_array() else { continue };
                    let media_key = arr
                        .first()
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if media_key.is_empty() {
                        continue;
                    }
                    let cover_url = arr
                        .get(1)
                        .and_then(Value::as_array)
                        .and_then(|c| c.first())
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let meta = arr
                        .last()
                        .and_then(Value::as_object)
                        .and_then(|o| o.get("72930366"))
                        .and_then(Value::as_array);
                    let title = meta
                        .and_then(|m| m.get(1))
                        .and_then(Value::as_str)
                        .unwrap_or("Untitled")
                        .to_string();
                    let item_count = meta
                        .and_then(|m| m.get(3))
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize;
                    let is_shared = meta
                        .and_then(|m| m.get(4))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    albums.push(GPhotosAlbum {
                        media_key,
                        title,
                        item_count,
                        is_shared,
                        cover_url,
                    });
                }
            }
            let next = data.get(1).and_then(Value::as_str).map(ToString::to_string);
            match next {
                Some(tok) if !tok.is_empty() && seen.insert(tok.clone()) => page_id = Some(tok),
                _ => break,
            }
        }
        Ok(albums)
    }

    pub fn list_album_items(&self, album_key: &str) -> Result<Vec<GPhotosMediaItem>> {
        let mut out = Vec::new();
        let mut page_id: Option<String> = None;
        let mut seen = HashSet::new();

        loop {
            let req = serde_json::json!([album_key, page_id, null, null, 1]);
            let data = self.rpc("snAcKc", &req)?;
            if let Some(items) = data.get(1).and_then(Value::as_array) {
                for it in items {
                    let Some(arr) = it.as_array() else { continue };
                    let media_key = arr
                        .first()
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let info = arr.get(1).and_then(Value::as_array);
                    let url_base = info
                        .and_then(|i| i.first())
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if media_key.is_empty() || url_base.is_empty() {
                        continue;
                    }
                    let width = info
                        .and_then(|i| i.get(1))
                        .and_then(Value::as_u64)
                        .unwrap_or(1600)
                        .max(1) as u32;
                    let height = info
                        .and_then(|i| i.get(2))
                        .and_then(Value::as_u64)
                        .unwrap_or(1200)
                        .max(1) as u32;
                    let timestamp_ms = arr.get(2).and_then(Value::as_u64).unwrap_or(0);
                    let is_video = arr
                        .iter()
                        .any(|v| v.as_object().is_some_and(|o| o.contains_key("76647426")));
                    out.push(GPhotosMediaItem {
                        media_key,
                        url_base,
                        width,
                        height,
                        timestamp_ms,
                        is_video,
                    });
                }
            }
            let next = data.get(2).and_then(Value::as_str).map(ToString::to_string);
            match next {
                Some(tok) if !tok.is_empty() && seen.insert(tok.clone()) => page_id = Some(tok),
                _ => break,
            }
        }
        Ok(out)
    }

    pub fn download_image(&self, url_base: &str, max_edge: u32, dest: &Path) -> Result<u64> {
        if dest.exists() {
            return Ok(0);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let full_url = format!("{url_base}=s{max_edge}");
        let resp = self
            .http
            .get(&full_url)
            .header(USER_AGENT, BROWSER_UA)
            .send()?
            .error_for_status()?;
        let bytes = resp.bytes()?;
        let tmp = dest.with_extension("tmp");
        fs::write(&tmp, &bytes)?;
        fs::rename(&tmp, dest)?;
        Ok(bytes.len() as u64)
    }

    pub fn download_album_covers(
        &self,
        albums: &[GPhotosAlbum],
        cache_root: &Path,
    ) -> Vec<(String, PathBuf)> {
        let covers_dir = cache_root.join("gphotos").join("covers");
        let _ = fs::create_dir_all(&covers_dir);
        let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(16).build() else {
            return Vec::new();
        };
        pool.install(|| {
            albums
                .par_iter()
                .filter_map(|alb| {
                    let url_base = alb.cover_url.as_deref()?;
                    let dest = covers_dir.join(format!("{}.jpg", alb.media_key));
                    if !dest.exists() {
                        let full_url = format!("{url_base}=w320-h200-c");
                        let resp = self
                            .http
                            .get(&full_url)
                            .header(USER_AGENT, BROWSER_UA)
                            .send()
                            .ok()?
                            .error_for_status()
                            .ok()?;
                        let bytes = resp.bytes().ok()?;
                        let tmp = dest.with_extension("tmp");
                        fs::write(&tmp, &bytes).ok()?;
                        fs::rename(&tmp, &dest).ok()?;
                    }
                    Some((alb.media_key.clone(), dest))
                })
                .collect()
        })
    }

    pub fn build_photos_from_items(album_dir: &Path, items: &[GPhotosMediaItem]) -> Vec<PhotoItem> {
        let thumbs_dir = album_dir.join("thumbs");
        let sidecar = AlbumSidecar::load(album_dir);
        let mut photos: Vec<PhotoItem> = items
            .iter()
            .filter(|m| !m.is_video)
            .map(|meta| {
                let path = thumbs_dir.join(format!("{}.jpg", meta.media_key));
                let aspect = (meta.width as f32 / meta.height.max(1) as f32).clamp(0.45, 2.4);
                let file_name = format!("{}.jpg", meta.media_key);
                let rel_key = format!("thumbs/{file_name}");
                let saved = sidecar.photos.get(&rel_key);
                PhotoItem {
                    id: 0,
                    path,
                    remote_url: Some(meta.url_base.clone()),
                    file_name,
                    width: meta.width,
                    height: meta.height,
                    aspect,
                    modified_secs: meta.timestamp_ms / 1000,
                    file_size: 0,
                    decision: saved.map(|s| s.decision).unwrap_or_default(),
                    quality_score: 0.5,
                    sharpness: 0.0,
                    focus_point: (0.5, 0.35),
                    issues: Vec::new(),
                    recipe: saved.map(|s| s.recipe.clone()).unwrap_or_default(),
                    stack_id: 0,
                }
            })
            .collect();
        photos.sort_by(|a, b| {
            a.modified_secs
                .cmp(&b.modified_secs)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        for (i, p) in photos.iter_mut().enumerate() {
            p.id = i;
            p.stack_id = i;
        }
        photos
    }

    pub fn download_photo_batch(
        &self,
        photos: &[PhotoItem],
        indices: &[usize],
        thumb_edge: u32,
    ) -> (Vec<usize>, u64, usize, usize) {
        let bytes = AtomicU64::new(0);
        let cached = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(32).build() else {
            return (Vec::new(), 0, 0, indices.len());
        };
        let ready: Vec<usize> = pool.install(|| {
            indices
                .par_iter()
                .filter_map(|&idx| {
                    let photo = photos.get(idx)?;
                    if photo.path.exists() {
                        cached.fetch_add(1, Ordering::Relaxed);
                        return Some(idx);
                    }
                    let url_base = photo.remote_url.as_deref()?;
                    match self.download_image(url_base, thumb_edge, &photo.path) {
                        Ok(n) => {
                            bytes.fetch_add(n, Ordering::Relaxed);
                            Some(idx)
                        }
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            None
                        }
                    }
                })
                .collect()
        });
        (
            ready,
            bytes.load(Ordering::Relaxed),
            cached.load(Ordering::Relaxed),
            failed.load(Ordering::Relaxed),
        )
    }

    pub fn ensure_full_res(&self, album_dir: &Path, photo: &PhotoItem, max_edge: u32) -> PathBuf {
        let Some(url_base) = photo.remote_url.as_deref() else {
            return photo.path.clone();
        };
        let full_path = album_dir.join("full").join(&photo.file_name);
        if full_path.exists() {
            return full_path;
        }
        match self.download_image(url_base, max_edge, &full_path) {
            Ok(_) => full_path,
            Err(_) => photo.path.clone(),
        }
    }

    /// Downloads the original untouched file (`=d`) with full EXIF metadata for lossless editing & save.
    pub fn ensure_original_res(&self, album_dir: &Path, photo: &PhotoItem) -> PathBuf {
        let Some(url_base) = photo.remote_url.as_deref() else {
            return photo.path.clone();
        };
        let orig_path = album_dir.join("orig").join(&photo.file_name);
        if orig_path.exists() {
            return orig_path;
        }
        if let Some(parent) = orig_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let full_url = format!("{url_base}=d");
        if let Ok(resp) = self.http.get(&full_url).header(USER_AGENT, BROWSER_UA).send()
            && resp.status().is_success()
            && let Ok(bytes) = resp.bytes()
        {
            let tmp = orig_path.with_extension("tmp");
            if fs::write(&tmp, &bytes).is_ok() && fs::rename(&tmp, &orig_path).is_ok() {
                return orig_path;
            }
        }
        self.ensure_full_res(album_dir, photo, 2400)
    }

    /// Uploads a JPEG to Google Photos via resumable web upload, optionally adds to `album_key`
    /// and removes `replace_media_key` from the album only after upload+add succeed.
    pub fn upload_photo_to_album(
        &self,
        jpeg_path: &Path,
        album_key: Option<&str>,
        replace_media_key: Option<&str>,
    ) -> Result<String> {
        let bytes = fs::read(jpeg_path)?;
        let file_name = jpeg_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("photo_edited.jpg");

        // 1. Initiate resumable upload session
        let init_resp = self
            .http
            .post("https://photos.google.com/_/upload/uploadmedia/interactive")
            .header(USER_AGENT, BROWSER_UA)
            .header(ORIGIN, "https://photos.google.com")
            .header(REFERER, "https://photos.google.com/")
            .header("X-Goog-Upload-Command", "start")
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-File-Name", file_name)
            .header("X-Goog-Upload-Header-Content-Length", bytes.len().to_string())
            .header("X-Goog-Upload-Header-Content-Type", "image/jpeg")
            .send()?
            .error_for_status()?;

        let upload_url = init_resp
            .headers()
            .get("x-goog-upload-url")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| anyhow!("Google Photos upload did not return x-goog-upload-url"))?
            .to_string();

        // 2. Upload JPEG bytes & finalize
        let upload_token = self
            .http
            .put(&upload_url)
            .header(USER_AGENT, BROWSER_UA)
            .header("X-Goog-Upload-Command", "upload, finalize")
            .header("X-Goog-Upload-Offset", "0")
            .body(bytes)
            .send()?
            .error_for_status()?
            .text()?;

        // 3. Commit uploaded blob into Google Photos library (mdpdU)
        let commit_req = serde_json::json!([[[upload_token, file_name, 1, 1]]]);
        let commit_res = self.rpc("mdpdU", &commit_req)?;
        let new_media_key = commit_res
            .get(0)
            .and_then(|v| v.get(0))
            .and_then(|v| v.get(1))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Could not extract uploaded media key from Google Photos"))?
            .to_string();

        // 4. Add to album (E1Cajb) and optionally remove superseded item from album (ycV3Nd)
        if let Some(alb) = album_key {
            let add_req = serde_json::json!([[new_media_key], alb]);
            self.rpc("E1Cajb", &add_req)?;
            if let Some(old_key) = replace_media_key {
                let _ = self.rpc("ycV3Nd", &serde_json::json!([[old_key], alb]));
            }
        }
        Ok(new_media_key)
    }

    pub fn fetch_album_photos(
        &self,
        album: &GPhotosAlbum,
        cache_root: &Path,
        thumb_edge: u32,
        connect_ms: u128,
    ) -> Result<(PathBuf, Vec<PhotoItem>, GPhotosBenchStats)> {
        let t_list = Instant::now();
        let all_items = self.list_album_items(&album.media_key)?;
        let list_items_ms = t_list.elapsed().as_millis();

        let album_dir = cache_root.join("gphotos").join(&album.media_key);
        let thumbs_dir = album_dir.join("thumbs");
        fs::create_dir_all(&thumbs_dir)?;

        let total_items = all_items.len();
        let photo_items: Vec<GPhotosMediaItem> = all_items.into_iter().filter(|m| !m.is_video).collect();
        let video_skipped = total_items.saturating_sub(photo_items.len());

        let t_dl = Instant::now();
        let bytes_downloaded = AtomicU64::new(0);
        let cached_hits = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);

        let pool = rayon::ThreadPoolBuilder::new().num_threads(32).build()?;
        let downloaded_paths: Vec<Option<(usize, PathBuf, u64)>> = pool.install(|| {
            photo_items
                .par_iter()
                .enumerate()
                .map(|(idx, item)| {
                    let dest = thumbs_dir.join(format!("{}.jpg", item.media_key));
                    if dest.exists() {
                        cached_hits.fetch_add(1, Ordering::Relaxed);
                        let sz = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                        return Some((idx, dest, sz));
                    }
                    match self.download_image(&item.url_base, thumb_edge, &dest) {
                        Ok(n) => {
                            bytes_downloaded.fetch_add(n, Ordering::Relaxed);
                            Some((idx, dest, n))
                        }
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            None
                        }
                    }
                })
                .collect()
        });
        let download_ms = t_dl.elapsed().as_millis();

        let sidecar = AlbumSidecar::load(&album_dir);
        let mut photos = Vec::with_capacity(photo_items.len());
        for entry in downloaded_paths.into_iter().flatten() {
            let (idx, path, file_size) = entry;
            let meta = &photo_items[idx];
            let aspect = (meta.width as f32 / meta.height.max(1) as f32).clamp(0.45, 2.4);
            let file_name = format!("{}.jpg", meta.media_key);
            let rel_key = path
                .strip_prefix(&album_dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let saved = sidecar.photos.get(&rel_key);
            photos.push(PhotoItem {
                id: 0,
                path,
                remote_url: Some(meta.url_base.clone()),
                file_name,
                width: meta.width,
                height: meta.height,
                aspect,
                modified_secs: meta.timestamp_ms / 1000,
                file_size,
                decision: saved.map(|s| s.decision).unwrap_or_default(),
                quality_score: 0.5,
                sharpness: 0.0,
                focus_point: (0.5, 0.35),
                issues: Vec::new(),
                recipe: saved.map(|s| s.recipe.clone()).unwrap_or_default(),
                stack_id: 0,
            });
        }

        photos.sort_by(|a, b| {
            a.modified_secs
                .cmp(&b.modified_secs)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        for (i, p) in photos.iter_mut().enumerate() {
            p.id = i;
            p.stack_id = i;
        }

        let stats = GPhotosBenchStats {
            account: self.wiz.account.clone(),
            album_title: album.title.clone(),
            total_items,
            photo_count: photos.len(),
            video_skipped,
            connect_ms,
            list_items_ms,
            download_ms,
            bytes_downloaded: bytes_downloaded.load(Ordering::Relaxed),
            cached_hits: cached_hits.load(Ordering::Relaxed),
            failed_downloads: failed.load(Ordering::Relaxed),
        };

        Ok((album_dir, photos, stats))
    }
}

fn fetch_wiz_session(http: &Client, user_slot: Option<usize>) -> Result<WizSession> {
    let url = match user_slot {
        None => "https://photos.google.com/".to_string(),
        Some(slot) => format!("https://photos.google.com/u/{slot}/"),
    };
    let resp = http
        .get(&url)
        .header(USER_AGENT, BROWSER_UA)
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .send()?;
    let final_url = resp.url().clone();
    if final_url.host_str().unwrap_or("").contains("accounts.google.com") {
        anyhow::bail!("Redirected to Google login");
    }
    let html = resp.text()?;

    let at = extract_wiz_field(&html, "SNlM0e").ok_or_else(|| anyhow!("missing SNlM0e"))?;
    let f_sid = extract_wiz_field(&html, "FdrFJe").ok_or_else(|| anyhow!("missing FdrFJe"))?;
    let bl = extract_wiz_field(&html, "cfb2h").ok_or_else(|| anyhow!("missing cfb2h"))?;
    let path = extract_wiz_field(&html, "eptZe").ok_or_else(|| anyhow!("missing eptZe"))?;
    let account = extract_wiz_field(&html, "oPEP7c").unwrap_or_default();
    let source_path = final_url.path().to_string();

    Ok(WizSession {
        at,
        f_sid,
        bl,
        path,
        source_path: if source_path.is_empty() { "/".into() } else { source_path },
        account,
    })
}

fn extract_wiz_field(html: &str, key: &str) -> Option<String> {
    let needle_str = format!("\"{key}\":\"");
    if let Some(pos) = html.find(&needle_str) {
        let rest = &html[pos + needle_str.len()..];
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    let needle_num = format!("\"{key}\":");
    if let Some(pos) = html.find(&needle_num) {
        let rest = &html[pos + needle_num.len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '-'))
            .unwrap_or(rest.len());
        let val = &rest[..end];
        if !val.is_empty() {
            return Some(val.to_string());
        }
    }
    None
}

pub fn discover_browser_cookie_db() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let roots = [
        home.join(".var/app/app.zen_browser.zen/.zen"),
        home.join(".zen"),
        home.join(".mozilla/firefox"),
        home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
    ];
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let db = entry.path().join("cookies.sqlite");
            if db.is_file()
                && let Ok(meta) = fs::metadata(&db)
                && let Ok(mtime) = meta.modified()
            {
                candidates.push((mtime, db));
            }
        }
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn load_google_cookie_jar(db_path: &Path) -> Result<Arc<Jar>> {
    let tmp_dir = std::env::temp_dir().join(format!("atelje-cookies-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    let dst = tmp_dir.join("cookies.sqlite");
    fs::copy(db_path, &dst).with_context(|| "copy browser cookies.sqlite")?;
    for suffix in ["-wal", "-shm"] {
        let extra = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if extra.exists() {
            let _ = fs::copy(&extra, PathBuf::from(format!("{}{suffix}", dst.display())));
        }
    }

    let conn = Connection::open(&dst)?;
    let mut stmt = conn.prepare(
        "SELECT host, path, name, value, isSecure FROM moz_cookies
         WHERE originAttributes = ''
           AND (host LIKE '%.google.com' OR host = 'google.com'
                OR host LIKE '%.googleusercontent.com' OR host = 'googleusercontent.com')",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)? != 0,
        ))
    })?;

    let jar = Arc::new(Jar::default());
    let mut count = 0usize;
    for row in rows.flatten() {
        let (host, path, name, value, secure) = row;
        let clean_host = host.trim_start_matches('.');
        let Ok(url) = url::Url::parse(&format!("https://{clean_host}/")) else {
            continue;
        };
        let mut cookie_str = format!("{name}={value}; Path={path}");
        if host.starts_with('.') {
            cookie_str.push_str(&format!("; Domain={clean_host}"));
        }
        if secure {
            cookie_str.push_str("; Secure");
        }
        jar.add_cookie_str(&cookie_str, &url);
        count += 1;
    }
    drop(stmt);
    drop(conn);
    let _ = fs::remove_dir_all(&tmp_dir);

    if count == 0 {
        anyhow::bail!("No Google Photos session cookies found in browser profile");
    }
    Ok(jar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_string_and_numeric_wiz_fields() {
        let html = r#"{"SNlM0e":"tok123","FdrFJe":-987654321,"cfb2h":"boq_photos","eptZe":"/_/PhotosUi/","oPEP7c":"user@example.com"}"#;
        assert_eq!(extract_wiz_field(html, "SNlM0e").as_deref(), Some("tok123"));
        assert_eq!(extract_wiz_field(html, "FdrFJe").as_deref(), Some("-987654321"));
        assert_eq!(extract_wiz_field(html, "oPEP7c").as_deref(), Some("user@example.com"));
    }

    #[test]
    #[ignore]
    fn live_connect_smoke() {
        let (client, albums, slot, ms) = GPhotosClient::connect_from_browser(None).expect("connect");
        println!(
            "connected account={} slot={} albums={} ms={} top={:?}",
            client.account(),
            slot,
            albums.len(),
            ms,
            albums.first()
        );
    }
}
