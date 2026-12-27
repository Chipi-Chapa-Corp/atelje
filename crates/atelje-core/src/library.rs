use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use anyhow::Result;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::inspector::PhotoIssue;
use crate::pipeline::EditRecipe;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PhotoDecision {
    #[default]
    Undecided,
    Kept,
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    LocalFolder,
    PhoneAdb,
    GooglePhotos,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalFolder => "Folder",
            Self::PhoneAdb => "Phone",
            Self::GooglePhotos => "Google Photos",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumSource {
    pub kind: SourceKind,
    pub name: String,
    pub path: PathBuf,
    pub device_serial: Option<String>,
    pub remote_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PhotoItem {
    pub id: usize,
    pub path: PathBuf,
    pub remote_url: Option<String>,
    pub file_name: String,
    pub width: u32,
    pub height: u32,
    pub aspect: f32,
    pub modified_secs: u64,
    pub file_size: u64,
    pub decision: PhotoDecision,
    pub quality_score: f32,
    pub sharpness: f32,
    pub focus_point: (f32, f32),
    pub issues: Vec<PhotoIssue>,
    pub recipe: EditRecipe,
    pub stack_id: usize,
}

impl PhotoItem {
    pub fn has_edits(&self) -> bool {
        !self.recipe.is_identity()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedPhotoState {
    pub decision: PhotoDecision,
    pub recipe: EditRecipe,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AlbumSidecar {
    pub photos: HashMap<String, PersistedPhotoState>,
    #[serde(default)]
    pub unstacked_keys: std::collections::HashSet<String>,
}

impl AlbumSidecar {
    pub fn path_for_folder(folder: &Path) -> PathBuf {
        folder.join(".atelje-state.json")
    }

    pub fn load(folder: &Path) -> Self {
        let p = Self::path_for_folder(folder);
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, folder: &Path) -> Result<()> {
        let p = Self::path_for_folder(folder);
        let text = serde_json::to_string_pretty(self)?;
        fs::write(p, text)?;
        Ok(())
    }
}

const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let lower = e.to_ascii_lowercase();
            IMAGE_EXTS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct SubfolderEntry {
    pub name: String,
    pub path: PathBuf,
    pub photo_count: usize,
    pub cover_path: Option<PathBuf>,
}

pub fn scan_subfolders(folder: &Path) -> Vec<SubfolderEntry> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_dir() && !name.starts_with('.') {
                Some((name, p))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by_key(|a| a.0.to_lowercase());

    dirs.into_par_iter()
        .filter_map(|(name, path)| {
            let mut count = 0usize;
            let mut cover: Option<PathBuf> = None;
            count_images_recursive(&path, 0, &mut count, &mut cover);
            if count > 0 || has_non_hidden_subdir(&path) {
                Some(SubfolderEntry {
                    name,
                    path,
                    photo_count: count,
                    cover_path: cover,
                })
            } else {
                None
            }
        })
        .collect()
}

fn has_non_hidden_subdir(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.')
    })
}

fn count_images_recursive(
    dir: &Path,
    depth: usize,
    count: &mut usize,
    cover: &mut Option<PathBuf>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_file() && is_supported_image(&p) {
            *count += 1;
            if cover.is_none() {
                *cover = Some(p);
            }
        } else if p.is_dir() && depth < 3 {
            count_images_recursive(&p, depth + 1, count, cover);
        }
    }
}

pub fn scan_folder(folder: &Path) -> Result<Vec<PhotoItem>> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return Ok(Vec::new());
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_file() && is_supported_image(&p) {
            files.push(p);
        }
    }
    files.sort();

    let sidecar = AlbumSidecar::load(folder);

    let mut items: Vec<PhotoItem> = files
        .into_par_iter()
        .enumerate()
        .filter_map(|(idx, path)| {
            let meta = fs::metadata(&path).ok()?;
            let file_size = meta.len();
            let modified_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let (width, height) = imagesize::size(&path)
                .map(|s| (s.width as u32, s.height as u32))
                .unwrap_or((1600, 1200));
            let width = width.max(1);
            let height = height.max(1);
            let aspect = (width as f32 / height as f32).clamp(0.45, 2.4);
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("photo.jpg")
                .to_string();
            let rel_key = path
                .strip_prefix(folder)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let saved = sidecar.photos.get(&rel_key);
            Some(PhotoItem {
                id: idx,
                path,
                remote_url: None,
                file_name,
                width,
                height,
                aspect,
                modified_secs,
                file_size,
                decision: saved.map(|s| s.decision).unwrap_or_default(),
                quality_score: 0.5,
                sharpness: 0.0,
                focus_point: (0.5, 0.35),
                issues: Vec::new(),
                recipe: saved.map(|s| s.recipe.clone()).unwrap_or_default(),
                stack_id: idx,
            })
        })
        .collect();

    items.sort_by(|a, b| {
        a.modified_secs
            .cmp(&b.modified_secs)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    for (idx, item) in items.iter_mut().enumerate() {
        item.id = idx;
        item.stack_id = idx;
    }
    Ok(items)
}

pub fn save_album_state(folder: &Path, photos: &[PhotoItem]) -> Result<()> {
    let existing = AlbumSidecar::load(folder);
    let mut sidecar = AlbumSidecar {
        photos: HashMap::new(),
        unstacked_keys: existing.unstacked_keys,
    };
    for photo in photos {
        if photo.decision != PhotoDecision::Undecided || photo.has_edits() {
            let rel_key = photo
                .path
                .strip_prefix(folder)
                .unwrap_or(&photo.path)
                .to_string_lossy()
                .to_string();
            sidecar.photos.insert(
                rel_key,
                PersistedPhotoState {
                    decision: photo.decision,
                    recipe: photo.recipe.clone(),
                },
            );
        }
    }
    sidecar.save(folder)
}

pub fn mark_photos_unstacked(folder: &Path, photos: &[PhotoItem], indices: &[usize]) -> Result<()> {
    let mut sidecar = AlbumSidecar::load(folder);
    for &idx in indices {
        if let Some(photo) = photos.get(idx) {
            let rel_key = photo
                .path
                .strip_prefix(folder)
                .unwrap_or(&photo.path)
                .to_string_lossy()
                .to_string();
            sidecar.unstacked_keys.insert(rel_key);
        }
    }
    sidecar.save(folder)
}

pub fn apply_unstacked_splits(
    folder: &Path,
    photos: &mut [PhotoItem],
    stacks: Vec<crate::PhotoStack>,
) -> Vec<crate::PhotoStack> {
    let sidecar = AlbumSidecar::load(folder);
    if sidecar.unstacked_keys.is_empty() {
        return stacks;
    }
    let mut out = Vec::with_capacity(stacks.len());
    for stack in stacks {
        if stack.photo_indices.len() <= 1 {
            let id = out.len();
            if let Some(&p) = stack.photo_indices.first()
                && let Some(item) = photos.get_mut(p)
            {
                item.stack_id = id;
            }
            out.push(crate::PhotoStack { id, ..stack });
            continue;
        }
        let mut remaining = Vec::new();
        let mut split_out = Vec::new();
        for &p in &stack.photo_indices {
            let key = photos
                .get(p)
                .map(|ph| {
                    ph.path
                        .strip_prefix(folder)
                        .unwrap_or(&ph.path)
                        .to_string_lossy()
                        .to_string()
                })
                .unwrap_or_default();
            if sidecar.unstacked_keys.contains(&key) {
                split_out.push(p);
            } else {
                remaining.push(p);
            }
        }
        if !remaining.is_empty() {
            let id = out.len();
            let best_idx = if remaining.contains(&stack.best_idx) {
                stack.best_idx
            } else {
                remaining[0]
            };
            for &p in &remaining {
                if let Some(item) = photos.get_mut(p) {
                    item.stack_id = id;
                }
            }
            out.push(crate::PhotoStack {
                id,
                photo_indices: remaining,
                best_idx,
            });
        }
        for p in split_out {
            let id = out.len();
            if let Some(item) = photos.get_mut(p) {
                item.stack_id = id;
            }
            out.push(crate::PhotoStack {
                id,
                photo_indices: vec![p],
                best_idx: p,
            });
        }
    }
    out
}

pub fn apply_cull_to_trash(folder: &Path, photos: &[PhotoItem]) -> Result<usize> {
    let trash_dir = folder.join(".atelje-trash");
    let mut moved = 0usize;
    for photo in photos {
        if photo.decision == PhotoDecision::Dropped && photo.path.exists() {
            fs::create_dir_all(&trash_dir)?;
            let dest = trash_dir.join(&photo.file_name);
            let final_dest = if dest.exists() {
                trash_dir.join(format!("{}_{}", photo.id, photo.file_name))
            } else {
                dest
            };
            fs::rename(&photo.path, &final_dest)?;
            moved += 1;
        }
    }
    Ok(moved)
}

#[derive(Debug, Clone)]
pub struct AdbDevice {
    pub serial: String,
    pub model: String,
    pub albums: Vec<String>,
}

pub fn detect_adb_devices() -> Vec<AdbDevice> {
    let Ok(out) = Command::new("adb").args(["devices", "-l"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut devices = Vec::new();
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && parts[1] == "device" {
            let serial = parts[0].to_string();
            let model = parts
                .iter()
                .find_map(|p| p.strip_prefix("model:"))
                .map(|m| m.replace('_', " "))
                .unwrap_or_else(|| serial.clone());
            let albums = list_adb_albums(&serial);
            devices.push(AdbDevice {
                serial,
                model,
                albums,
            });
        }
    }
    devices
}

fn list_adb_albums(serial: &str) -> Vec<String> {
    let Ok(out) = Command::new("adb")
        .args([
            "-s",
            serial,
            "shell",
            "ls -1 /sdcard/DCIM 2>/dev/null; ls -1 /sdcard/Pictures 2>/dev/null",
        ])
        .output()
    else {
        return vec!["Camera".into()];
    };
    let mut albums: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.'))
        .map(ToString::to_string)
        .collect();
    albums.sort();
    albums.dedup();
    if albums.is_empty() {
        albums.push("Camera".into());
    }
    albums
}

pub fn sync_adb_album(serial: &str, album: &str, cache_root: &Path) -> Result<PathBuf> {
    let dest = cache_root.join("phone").join(serial).join(album);
    fs::create_dir_all(&dest)?;
    let remote_dcim = format!("/sdcard/DCIM/{album}/.");
    let status = Command::new("adb")
        .args(["-s", serial, "pull", &remote_dcim, &dest.to_string_lossy()])
        .status()?;
    if !status.success() {
        let remote_pic = format!("/sdcard/Pictures/{album}/.");
        let _ = Command::new("adb")
            .args(["-s", serial, "pull", &remote_pic, &dest.to_string_lossy()])
            .status();
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_extensions_case_insensitively() {
        assert!(is_supported_image(Path::new("IMG_001.JPG")));
        assert!(is_supported_image(Path::new("frame.webp")));
        assert!(!is_supported_image(Path::new("notes.txt")));
    }
}
