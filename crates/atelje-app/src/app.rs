use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use atelje_core::{
    AdbDevice, AlbumDiskCache, CachedPhotoMeta, Config, DESCRIPTOR_DIM, DocScanMode, EditRecipe,
    GPhotosAlbum, GPhotosClient, GpuInfo, HotkeyMap, HotkeyPreset, IssueKind, M3Scheme, MaskData,
    PhotoDecision, PhotoItem, PhotoStack, SourceKind, SubfolderEntry, ThemeMode, VramProfile,
    WindowControlsMode, analyze_thumbnail, apply_cull_to_trash, build_stacks, detect_adb_devices,
    erase_masked_object, extract_loupe_crop, extract_seed_rgb, inspect_thumbnail, load_album_cache,
    render_edited, rgba_to_bgra, sample_average_color, save_album_cache, save_album_state,
    scan_folder, scan_subfolders, segment_at_point, sync_adb_album,
};
use gpui::{
    Context, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, RenderImage, ScrollHandle, Window,
};
use image::{Frame, RgbaImage};
use serde::Serialize;
use smallvec::smallvec;

use crate::theme::Theme;

#[derive(Debug, Clone)]
pub enum StartupAction {
    Default,
    OpenFolder(PathBuf),
    OpenGPhotosLargest,
    OpenGPhotosAlbum(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadBenchMetrics {
    pub account: String,
    pub album_title: String,
    pub source: String,
    pub total_items: usize,
    pub photo_count: usize,
    pub video_skipped: usize,
    pub stack_count: usize,
    pub burst_stacks: usize,
    pub issue_photos: usize,
    pub issue_stacks: usize,
    pub connect_ms: u128,
    pub list_items_ms: u128,
    pub first_screen_ms: u128,
    pub download_ms: u128,
    pub decode_analyze_ms: u128,
    pub stack_ms: u128,
    pub total_ms: u128,
    pub warm_manifest_hit: bool,
    pub bytes_downloaded: u64,
    pub cached_hits: usize,
    pub failed_downloads: usize,
    pub cache_disk_bytes: u64,
    pub rss_mb: f64,
    pub hwm_mb: f64,
    pub vram_mb: f64,
    pub cpu_user_ms: u64,
    pub cpu_sys_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Gallery,
    Cull,
    Darkroom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryFilter {
    All,
    Stacks,
    Issues,
    Kept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DarkroomTab {
    Tone,
    ColorPick,
    DoubleExposure,
    CropDoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaderKind {
    Shadows,
    Highlights,
    Dehaze,
    Denoise,
    Detail,
    Vibrance,
    ColorRadius,
    ColorTolerance,
    DoubleOpacity,
    Rotation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskBrushMode {
    ClickSegment,
    PaintAdd,
    PaintSubtract,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub created_at: Instant,
}

#[derive(Debug, Clone)]
pub enum UndoAction {
    Decision { photo_idx: usize, prev: PhotoDecision },
    Recipe { photo_idx: usize, prev: EditRecipe },
}

pub enum BgEvent {
    AlbumSkeletonReady {
        folder: PathBuf,
        display_name: String,
        source_kind: SourceKind,
        photos: Vec<PhotoItem>,
        stacks: Vec<PhotoStack>,
    },
    ThumbsBatchReady {
        thumbs: Vec<(usize, Arc<RenderImage>)>,
        loaded: usize,
        total: usize,
    },
    FolderLoaded {
        folder: PathBuf,
        display_name: String,
        source_kind: SourceKind,
        photos: Vec<PhotoItem>,
        stacks: Vec<PhotoStack>,
        subfolders: Vec<SubfolderEntry>,
        subfolder_covers: Vec<(PathBuf, Arc<RenderImage>)>,
        seed_rgb: u32,
        thumbs: Vec<(usize, Arc<RenderImage>)>,
        bench: Option<Box<LoadBenchMetrics>>,
    },
    PicturesSubfoldersReady {
        folders: Vec<SubfolderEntry>,
        covers: Vec<(PathBuf, Arc<RenderImage>)>,
    },
    GPhotosConnected {
        client: Arc<GPhotosClient>,
        albums: Vec<GPhotosAlbum>,
        slot: usize,
        connect_ms: u128,
    },
    GPhotosCoversReady(Vec<(String, Arc<RenderImage>)>),
    GPhotosFailed(String),
    StackThumbsReady(Vec<(usize, Arc<RenderImage>)>),
    FullPhotoReady {
        photo_idx: usize,
        rgba: Arc<RgbaImage>,
        preview_bgra: Arc<RenderImage>,
        seed_rgb: u32,
        elapsed_ms: u128,
        from_remote: bool,
    },
    EditedPreviewReady {
        photo_idx: usize,
        generation: u64,
        preview_bgra: Arc<RenderImage>,
    },
    LoupesReady {
        best_idx: usize,
        comp_idx: usize,
        best_crop: Arc<RenderImage>,
        comp_crop: Arc<RenderImage>,
        hero_img: Arc<RenderImage>,
        elapsed_ms: u128,
    },
    EraseFinished {
        photo_idx: usize,
        result: Result<PathBuf, String>,
    },
    ExportFinished(Result<PathBuf, String>),
    AdbDevicesReady(Vec<AdbDevice>),
    Toast(String),
}

pub struct AteljeApp {
    pub config: Config,
    pub config_path: PathBuf,
    pub gpu: GpuInfo,
    pub theme: Theme,
    pub album_seed_rgb: u32,

    pub view: ViewMode,
    pub filter: GalleryFilter,
    pub source_kind: SourceKind,
    pub current_folder: Option<PathBuf>,
    pub album_name: String,

    pub photos: Vec<PhotoItem>,
    pub stacks: Vec<PhotoStack>,
    pub subfolders: Vec<SubfolderEntry>,
    pub subfolder_covers: HashMap<PathBuf, Arc<RenderImage>>,
    pub pictures_subfolders: Vec<SubfolderEntry>,
    pub pictures_covers: HashMap<PathBuf, Arc<RenderImage>>,
    pub thumbs: HashMap<usize, Arc<RenderImage>>,
    thumbs_order: VecDeque<usize>,
    pending_thumb_decodes: HashSet<usize>,
    pub gallery_scroll: ScrollHandle,
    pub loading_library: bool,
    pub loading_status: String,
    pub stream_loaded: usize,
    pub stream_total: usize,

    // Google Photos state
    pub gphotos_client: Option<Arc<GPhotosClient>>,
    pub gphotos_albums: Vec<GPhotosAlbum>,
    pub gphotos_covers: HashMap<String, Arc<RenderImage>>,
    pub gphotos_connect_ms: u128,
    pub gphotos_connecting: bool,
    pub gphotos_error: Option<String>,
    pending_gphotos_auto: Option<StartupAction>,
    bench_out: Option<PathBuf>,

    // Gallery hover skimming (stack_id -> active frame index inside stack)
    pub hovered_stack: Option<usize>,
    pub skim_frame: HashMap<usize, usize>,

    // Culling Table state
    pub active_stack_idx: usize,
    pub active_frame_pos: usize,
    pub loupe_focus: (f32, f32),
    pub loupe_zoom: f32,
    pub dragging_reticle: bool,
    pub cull_hero_img: Option<Arc<RenderImage>>,
    pub cull_best_loupe: Option<Arc<RenderImage>>,
    pub cull_comp_loupe: Option<Arc<RenderImage>>,
    pub full_cache: HashMap<usize, Arc<RgbaImage>>,
    full_cache_order: VecDeque<usize>,

    // Darkroom state
    pub darkroom_photo_idx: Option<usize>,
    pub darkroom_tab: DarkroomTab,
    pub darkroom_original: Option<Arc<RenderImage>>,
    pub darkroom_edited: Option<Arc<RenderImage>>,
    pub darkroom_generation: u64,
    pub mask_silhouette: Option<Arc<RenderImage>>,
    pub mask_tool_active: bool,
    pub mask_brush_mode: MaskBrushMode,
    pub show_mask_overlay: bool,
    pub color_pick_cursor: Option<(f32, f32)>,
    pub darkroom_zoom: f32,
    pub darkroom_pan: (f32, f32),
    pub dragging_pan: bool,
    pub pan_last_pos: (f32, f32),
    pub erase_menu_open: bool,
    pub erase_busy: bool,
    pub split_compare: bool,
    pub split_pos: f32,
    pub dragging_split: bool,
    pub dragging_fader: Option<FaderKind>,
    pub panel_hidden: bool,

    // Popovers / Modals
    pub source_menu_open: bool,
    pub settings_open: bool,
    pub adb_devices: Vec<AdbDevice>,

    pub undo_stack: Vec<UndoAction>,
    pub toast: Option<Toast>,
    pub focus_handle: FocusHandle,

    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
}

impl Focusable for AteljeApp {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub fn rgba_image_to_render_image(rgba: RgbaImage) -> Arc<RenderImage> {
    let bgra = rgba_to_bgra(rgba);
    Arc::new(RenderImage::new(smallvec![Frame::new(bgra)]))
}

pub fn bgra_image_to_render_image(bgra: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec![Frame::new(bgra)]))
}

impl AteljeApp {
    pub fn new(
        startup: StartupAction,
        bench_out: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config_path = Config::default_path();
        let config = Config::load_or_create(&config_path).unwrap_or_default();
        let gpu = GpuInfo::detect();
        let seed_rgb = 0xF2C682;
        let theme = Theme::from_scheme(match config.theme_mode {
            ThemeMode::MonoChalk => M3Scheme::mono_chalk(),
            ThemeMode::StudioLight => M3Scheme::studio_light(),
            ThemeMode::RoseSilk => M3Scheme::rose_silk(),
            ThemeMode::NordicSage => M3Scheme::nordic_sage(),
            ThemeMode::DynamicDark => M3Scheme::mono_chalk(),
        });
        let (tx, rx) = mpsc::channel();
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let (startup_folder, pending_gphotos_auto) = match startup {
            StartupAction::OpenFolder(dir) => (Some(dir).filter(|p| p.is_dir()), None),
            StartupAction::OpenGPhotosLargest | StartupAction::OpenGPhotosAlbum(_) => {
                (None, Some(startup))
            }
            StartupAction::Default => (
                config
                    .last_folder
                    .clone()
                    .filter(|p| p.is_dir())
                    .or_else(default_pictures_dir),
                None,
            ),
        };

        let mut app = Self {
            config,
            config_path,
            gpu,
            theme,
            album_seed_rgb: seed_rgb,
            view: ViewMode::Gallery,
            filter: GalleryFilter::All,
            source_kind: SourceKind::LocalFolder,
            current_folder: None,
            album_name: "Open Folder".into(),
            photos: Vec::new(),
            stacks: Vec::new(),
            subfolders: Vec::new(),
            subfolder_covers: HashMap::new(),
            pictures_subfolders: Vec::new(),
            pictures_covers: HashMap::new(),
            thumbs: HashMap::new(),
            thumbs_order: VecDeque::new(),
            pending_thumb_decodes: HashSet::new(),
            gallery_scroll: ScrollHandle::new(),
            loading_library: false,
            loading_status: "Grouping bursts & inspecting photos…".into(),
            stream_loaded: 0,
            stream_total: 0,
            gphotos_client: None,
            gphotos_albums: Vec::new(),
            gphotos_covers: HashMap::new(),
            gphotos_connect_ms: 0,
            gphotos_connecting: false,
            gphotos_error: None,
            pending_gphotos_auto,
            bench_out,
            hovered_stack: None,
            skim_frame: HashMap::new(),
            active_stack_idx: 0,
            active_frame_pos: 0,
            loupe_focus: (0.5, 0.3),
            loupe_zoom: 2.0,
            dragging_reticle: false,
            cull_hero_img: None,
            cull_best_loupe: None,
            cull_comp_loupe: None,
            full_cache: HashMap::new(),
            full_cache_order: VecDeque::new(),
            darkroom_photo_idx: None,
            darkroom_tab: DarkroomTab::Tone,
            darkroom_original: None,
            darkroom_edited: None,
            darkroom_generation: 0,
            mask_silhouette: None,
            mask_tool_active: false,
            mask_brush_mode: MaskBrushMode::ClickSegment,
            show_mask_overlay: true,
            color_pick_cursor: None,
            darkroom_zoom: 1.0,
            darkroom_pan: (0.0, 0.0),
            dragging_pan: false,
            pan_last_pos: (0.0, 0.0),
            erase_menu_open: false,
            erase_busy: false,
            split_compare: false,
            split_pos: 0.5,
            dragging_split: false,
            dragging_fader: None,
            panel_hidden: false,
            source_menu_open: false,
            settings_open: false,
            adb_devices: Vec::new(),
            undo_stack: Vec::new(),
            toast: None,
            focus_handle,
            tx,
            rx,
        };

        // Background poll loop for async worker events
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(24))
                    .await;
                let ok = this.update(cx, |app, cx| {
                    app.drain_bg_events(cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        app.refresh_adb_devices();
        app.refresh_pictures_subfolders();
        if app.pending_gphotos_auto.is_some() {
            app.loading_library = true;
            app.loading_status = "Connecting to Google Photos…".into();
            app.source_kind = SourceKind::GooglePhotos;
            app.album_name = "Google Photos".into();
            app.connect_google_photos(cx);
        } else if let Some(dir) = startup_folder {
            app.load_folder(dir, SourceKind::LocalFolder, cx);
        }

        app
    }

    pub fn recompute_theme(&mut self) {
        let scheme = match self.config.theme_mode {
            ThemeMode::MonoChalk => M3Scheme::mono_chalk(),
            ThemeMode::StudioLight => M3Scheme::studio_light(),
            ThemeMode::RoseSilk => M3Scheme::rose_silk(),
            ThemeMode::NordicSage => M3Scheme::nordic_sage(),
            ThemeMode::DynamicDark => M3Scheme::from_seed_rgb(self.album_seed_rgb, true),
        };
        self.theme = Theme::from_scheme(scheme);
    }

    pub fn set_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(Toast {
            message: msg.into(),
            created_at: Instant::now(),
        });
        cx.notify();
    }

    pub fn refresh_adb_devices(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let devs = detect_adb_devices();
            let _ = tx.send(BgEvent::AdbDevicesReady(devs));
        });
    }

    pub fn refresh_pictures_subfolders(&self) {
        let Some(pic_dir) = default_pictures_dir() else {
            return;
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let folders = scan_subfolders(&pic_dir);
            let covers = decode_subfolder_covers(&folders);
            let _ = tx.send(BgEvent::PicturesSubfoldersReady { folders, covers });
        });
    }

    pub fn open_pictures_root(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = default_pictures_dir() {
            self.load_folder(dir, SourceKind::LocalFolder, cx);
        }
    }

    pub fn navigate_up_folder(&mut self, cx: &mut Context<Self>) {
        if self.source_kind != SourceKind::LocalFolder {
            return;
        }
        if let Some(cur) = &self.current_folder
            && let Some(parent) = cur.parent()
            && parent.is_dir()
        {
            self.load_folder(parent.to_path_buf(), SourceKind::LocalFolder, cx);
        }
    }

    pub fn connect_google_photos(&mut self, cx: &mut Context<Self>) {
        if self.gphotos_connecting {
            return;
        }
        self.gphotos_connecting = true;
        self.gphotos_error = None;
        let preferred_slot = self.config.gphotos_slot;
        let tx = self.tx.clone();
        std::thread::spawn(move || match GPhotosClient::connect_from_browser(preferred_slot) {
            Ok((client, albums, slot, connect_ms)) => {
                tracing::info!(
                    account = %client.account(),
                    slot,
                    albums = albums.len(),
                    connect_ms,
                    "Connected Google Photos"
                );
                let client = Arc::new(client);
                let covers_client = client.clone();
                let covers_albums = albums.clone();
                let covers_tx = tx.clone();
                let _ = tx.send(BgEvent::GPhotosConnected {
                    client,
                    albums,
                    slot,
                    connect_ms,
                });
                std::thread::spawn(move || {
                    let cache_root = Config::data_dir().join("cache");
                    let paths = covers_client.download_album_covers(&covers_albums, &cache_root);
                    use rayon::prelude::*;
                    let decoded: Vec<(String, Arc<RenderImage>)> = paths
                        .par_iter()
                        .filter_map(|(key, path)| {
                            let img = image::open(path).ok()?.to_rgba8();
                            Some((key.clone(), rgba_image_to_render_image(img)))
                        })
                        .collect();
                    if !decoded.is_empty() {
                        let _ = covers_tx.send(BgEvent::GPhotosCoversReady(decoded));
                    }
                });
            }
            Err(e) => {
                let _ = tx.send(BgEvent::GPhotosFailed(e.to_string()));
            }
        });
        cx.notify();
    }

    pub fn open_gphotos_album(&mut self, album: GPhotosAlbum, cx: &mut Context<Self>) {
        let Some(client) = self.gphotos_client.clone() else {
            self.set_toast("Connect Google Photos first", cx);
            return;
        };
        self.source_menu_open = false;
        self.loading_library = true;
        self.loading_status = format!("Loading {} ({} items)…", album.title, album.item_count);
        self.stream_loaded = 0;
        self.stream_total = album.item_count;
        self.source_kind = SourceKind::GooglePhotos;
        self.album_name = album.title.clone();
        self.view = ViewMode::Gallery;
        let tx = self.tx.clone();
        let sim_thresh = self.config.similarity_threshold;
        let connect_ms = self.gphotos_connect_ms;
        std::thread::spawn(move || {
            spawn_gphotos_load(client, album, sim_thresh, connect_ms, tx);
        });
        cx.notify();
    }

    fn insert_thumb_bounded(&mut self, idx: usize, img: Arc<RenderImage>) {
        self.pending_thumb_decodes.remove(&idx);
        if !self.thumbs.contains_key(&idx) {
            while self.thumbs_order.len() >= 220 {
                if let Some(evict) = self.thumbs_order.pop_front() {
                    self.thumbs.remove(&evict);
                }
            }
            self.thumbs_order.push_back(idx);
        }
        self.thumbs.insert(idx, img);
    }

    pub fn ensure_visible_thumbs_loaded(&mut self, indices: &[usize]) {
        let mut to_decode = Vec::new();
        for &idx in indices {
            if self.thumbs.contains_key(&idx) || self.pending_thumb_decodes.contains(&idx) {
                continue;
            }
            if let Some(photo) = self.photos.get(idx)
                && photo.path.exists()
            {
                self.pending_thumb_decodes.insert(idx);
                to_decode.push((idx, photo.path.clone()));
            }
        }
        if to_decode.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use rayon::prelude::*;
            let loaded: Vec<(usize, Arc<RenderImage>)> = to_decode
                .par_iter()
                .filter_map(|(idx, path)| {
                    let img = image::open(path).ok()?;
                    let thumb = img.thumbnail(260, 260).to_rgba8();
                    Some((*idx, rgba_image_to_render_image(thumb)))
                })
                .collect();
            if !loaded.is_empty() {
                let _ = tx.send(BgEvent::StackThumbsReady(loaded));
            }
        });
    }

    pub fn pick_local_folder(&mut self, cx: &mut Context<Self>) {
        self.source_menu_open = false;
        let tx = self.tx.clone();
        let sim_thresh = self.config.similarity_threshold;
        std::thread::spawn(move || {
            if let Some(folder) = rfd::FileDialog::new()
                .set_title("Open photo folder")
                .pick_folder()
            {
                spawn_folder_load(folder, SourceKind::LocalFolder, sim_thresh, tx);
            }
        });
        cx.notify();
    }

    pub fn open_adb_album(&mut self, serial: String, album: String, cx: &mut Context<Self>) {
        self.source_menu_open = false;
        self.loading_library = true;
        self.set_toast(format!("Syncing {album} from phone…"), cx);
        let tx = self.tx.clone();
        let sim_thresh = self.config.similarity_threshold;
        std::thread::spawn(move || {
            let cache_root = Config::data_dir().join("cache");
            match sync_adb_album(&serial, &album, &cache_root) {
                Ok(dir) => spawn_folder_load(dir, SourceKind::PhoneAdb, sim_thresh, tx),
                Err(e) => {
                    let _ = tx.send(BgEvent::Toast(format!("ADB sync failed: {e}")));
                }
            }
        });
        cx.notify();
    }

    pub fn load_folder(&mut self, folder: PathBuf, source_kind: SourceKind, cx: &mut Context<Self>) {
        self.source_menu_open = false;
        self.loading_library = true;
        self.loading_status = "Grouping bursts & inspecting photos…".into();
        self.album_name = folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Album")
            .to_string();
        self.source_kind = source_kind;
        self.config.record_recent_folder(folder.clone());
        let _ = self.config.save(&self.config_path);

        let tx = self.tx.clone();
        let sim_thresh = self.config.similarity_threshold;
        std::thread::spawn(move || {
            spawn_folder_load(folder, source_kind, sim_thresh, tx);
        });
        cx.notify();
    }

    fn drain_bg_events(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(t) = &self.toast
            && t.created_at.elapsed() > Duration::from_secs(3)
        {
            self.toast = None;
            changed = true;
        }
        while let Ok(ev) = self.rx.try_recv() {
            changed = true;
            match ev {
                BgEvent::AlbumSkeletonReady {
                    folder,
                    display_name,
                    source_kind,
                    photos,
                    stacks,
                } => {
                    self.current_folder = Some(folder);
                    self.source_kind = source_kind;
                    self.album_name = display_name;
                    self.stream_total = photos.len();
                    self.stream_loaded = 0;
                    self.photos = photos;
                    self.stacks = stacks;
                    self.thumbs.clear();
                    self.thumbs_order.clear();
                    self.pending_thumb_decodes.clear();
                    self.full_cache.clear();
                    self.full_cache_order.clear();
                    self.skim_frame.clear();
                    self.active_stack_idx = 0;
                    self.active_frame_pos = 0;
                    self.loading_library = false;
                }
                BgEvent::ThumbsBatchReady {
                    thumbs,
                    loaded,
                    total,
                } => {
                    for (idx, img) in thumbs {
                        self.insert_thumb_bounded(idx, img);
                    }
                    self.stream_loaded = loaded;
                    self.stream_total = total;
                }
                BgEvent::FolderLoaded {
                    folder,
                    display_name,
                    source_kind,
                    photos,
                    stacks,
                    subfolders,
                    subfolder_covers,
                    seed_rgb,
                    thumbs,
                    bench,
                } => {
                    self.current_folder = Some(folder.clone());
                    self.source_kind = source_kind;
                    self.album_name = display_name;
                    self.photos = photos;
                    self.stacks = stacks;
                    self.subfolders = subfolders;
                    self.subfolder_covers.clear();
                    for (p, img) in subfolder_covers {
                        self.subfolder_covers.insert(p, img);
                    }
                    self.thumbs.clear();
                    self.thumbs_order.clear();
                    self.pending_thumb_decodes.clear();
                    for (idx, img) in thumbs {
                        self.insert_thumb_bounded(idx, img);
                    }
                    self.full_cache.clear();
                    self.full_cache_order.clear();
                    self.skim_frame.clear();
                    self.active_stack_idx = 0;
                    self.active_frame_pos = 0;
                    self.loading_library = false;
                    self.stream_loaded = 0;
                    self.stream_total = 0;
                    self.album_seed_rgb = seed_rgb;
                    self.recompute_theme();

                    if self.view == ViewMode::Cull && !self.stacks.is_empty() {
                        self.refresh_cull_loupes(cx);
                    }

                    if let (Some(out_path), Some(mut metrics)) = (self.bench_out.clone(), bench) {
                        cx.spawn(async move |_, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(450))
                                .await;
                            let (rss_mb, hwm_mb) = sample_proc_memory_mb();
                            let (cpu_user_ms, cpu_sys_ms) = sample_proc_cpu_ms();
                            metrics.rss_mb = rss_mb;
                            metrics.hwm_mb = hwm_mb;
                            metrics.vram_mb = sample_gpu_vram_mb();
                            metrics.cpu_user_ms = cpu_user_ms;
                            metrics.cpu_sys_ms = cpu_sys_ms;
                            if let Ok(json) = serde_json::to_string_pretty(&*metrics) {
                                let _ = std::fs::write(&out_path, json);
                            }
                            tracing::info!(
                                album = %metrics.album_title,
                                photos = metrics.photo_count,
                                stacks = metrics.stack_count,
                                first_screen_ms = metrics.first_screen_ms,
                                total_ms = metrics.total_ms,
                                rss_mb = format!("{:.1}", metrics.rss_mb),
                                warm_manifest = metrics.warm_manifest_hit,
                                "Benchmark snapshot saved"
                            );
                        })
                        .detach();
                    }
                }
                BgEvent::PicturesSubfoldersReady { folders, covers } => {
                    self.pictures_subfolders = folders;
                    self.pictures_covers.clear();
                    for (p, img) in covers {
                        self.pictures_covers.insert(p, img);
                    }
                }
                BgEvent::GPhotosConnected {
                    client,
                    albums,
                    slot,
                    connect_ms,
                } => {
                    self.gphotos_connecting = false;
                    self.gphotos_error = None;
                    self.gphotos_connect_ms = connect_ms;
                    self.gphotos_client = Some(client);
                    self.gphotos_albums = albums;
                    if self.config.gphotos_slot != Some(slot) {
                        self.config.gphotos_slot = Some(slot);
                        let _ = self.config.save(&self.config_path);
                    }

                    if let Some(auto) = self.pending_gphotos_auto.take() {
                        let chosen = match auto {
                            StartupAction::OpenGPhotosLargest => self.gphotos_albums.first().cloned(),
                            StartupAction::OpenGPhotosAlbum(name) => {
                                let needle = name.to_lowercase();
                                self.gphotos_albums
                                    .iter()
                                    .find(|a| a.title.to_lowercase() == needle)
                                    .or_else(|| {
                                        self.gphotos_albums
                                            .iter()
                                            .find(|a| a.title.to_lowercase().contains(&needle))
                                    })
                                    .cloned()
                            }
                            _ => None,
                        };
                        if let Some(alb) = chosen {
                            self.open_gphotos_album(alb, cx);
                        } else {
                            self.loading_library = false;
                            self.set_toast("No matching Google Photos album found", cx);
                        }
                    }
                }
                BgEvent::GPhotosCoversReady(covers) => {
                    for (key, img) in covers {
                        self.gphotos_covers.insert(key, img);
                    }
                }
                BgEvent::GPhotosFailed(err) => {
                    tracing::warn!(error = %err, "Google Photos connect failed");
                    self.gphotos_connecting = false;
                    self.gphotos_error = Some(err.clone());
                    if self.pending_gphotos_auto.take().is_some() {
                        self.loading_library = false;
                        self.set_toast(format!("Google Photos: {err}"), cx);
                    }
                }
                BgEvent::StackThumbsReady(items) => {
                    for (idx, img) in items {
                        self.insert_thumb_bounded(idx, img);
                    }
                }
                BgEvent::FullPhotoReady {
                    photo_idx,
                    rgba,
                    preview_bgra,
                    seed_rgb,
                    elapsed_ms,
                    from_remote,
                } => {
                    tracing::info!(photo_idx, elapsed_ms, from_remote, "Single photo ready");
                    if !self.full_cache.contains_key(&photo_idx) {
                        if self.full_cache_order.len() >= 12
                            && let Some(evict) = self.full_cache_order.pop_front()
                        {
                            self.full_cache.remove(&evict);
                        }
                        self.full_cache_order.push_back(photo_idx);
                    }
                    self.full_cache.insert(photo_idx, rgba);
                    if self.darkroom_photo_idx == Some(photo_idx) {
                        self.darkroom_original = Some(preview_bgra.clone());
                        if self.config.theme_mode.is_dynamic() {
                            self.album_seed_rgb = seed_rgb;
                            self.recompute_theme();
                        }
                        self.schedule_darkroom_render(cx);
                    }
                }
                BgEvent::EditedPreviewReady {
                    photo_idx,
                    generation,
                    preview_bgra,
                } => {
                    if self.darkroom_photo_idx == Some(photo_idx)
                        && generation == self.darkroom_generation
                    {
                        self.darkroom_edited = Some(preview_bgra);
                    }
                }
                BgEvent::LoupesReady {
                    best_idx,
                    comp_idx,
                    best_crop,
                    comp_crop,
                    hero_img,
                    elapsed_ms,
                } => {
                    tracing::info!(best_idx, comp_idx, elapsed_ms, "Cull loupes ready");
                    if let Some(stack) = self.stacks.get(self.active_stack_idx) {
                        let cur_best = stack.best_idx;
                        let cur_comp = self.cull_compare_photo_idx(stack);
                        if cur_best == best_idx && cur_comp == comp_idx {
                            self.cull_best_loupe = Some(best_crop);
                            self.cull_comp_loupe = Some(comp_crop);
                            self.cull_hero_img = Some(hero_img);
                        }
                    }
                }
                BgEvent::EraseFinished { photo_idx, result } => {
                    self.erase_busy = false;
                    match result {
                        Ok(erased_path) => {
                            if let Some(photo) = self.photos.get_mut(photo_idx) {
                                photo.recipe.erased_override = Some(erased_path.clone());
                                photo.recipe.active_mask = None;
                            }
                            self.mask_silhouette = None;
                            self.full_cache.remove(&photo_idx);
                            self.load_full_photo(photo_idx);
                            self.set_toast("Object erased", cx);
                        }
                        Err(e) => {
                            self.set_toast(format!("Erase failed: {e}"), cx);
                        }
                    }
                }
                BgEvent::ExportFinished(res) => match res {
                    Ok(p) => self.set_toast(
                        format!(
                            "Exported {}",
                            p.file_name().and_then(|s| s.to_str()).unwrap_or("photo")
                        ),
                        cx,
                    ),
                    Err(e) => self.set_toast(format!("Export failed: {e}"), cx),
                },
                BgEvent::AdbDevicesReady(devs) => {
                    self.adb_devices = devs;
                }
                BgEvent::Toast(msg) => {
                    self.set_toast(msg, cx);
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub fn filtered_stack_indices(&self) -> Vec<usize> {
        self.stacks
            .iter()
            .enumerate()
            .filter(|(_, stack)| match self.filter {
                GalleryFilter::All => true,
                GalleryFilter::Stacks => stack.is_burst(),
                GalleryFilter::Issues => stack
                    .photo_indices
                    .iter()
                    .any(|&i| !self.photos[i].issues.is_empty()),
                GalleryFilter::Kept => stack
                    .photo_indices
                    .iter()
                    .any(|&i| self.photos[i].decision == PhotoDecision::Kept),
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn count_issues(&self) -> usize {
        self.stacks
            .iter()
            .filter(|s| {
                s.photo_indices
                    .iter()
                    .any(|&i| !self.photos[i].issues.is_empty())
            })
            .count()
    }

    pub fn count_kept(&self) -> usize {
        self.photos
            .iter()
            .filter(|p| p.decision == PhotoDecision::Kept)
            .count()
    }

    pub fn count_dropped(&self) -> usize {
        self.photos
            .iter()
            .filter(|p| p.decision == PhotoDecision::Dropped)
            .count()
    }

    pub fn ensure_stack_thumbs_loaded(&self, stack_idx: usize) {
        let Some(stack) = self.stacks.get(stack_idx) else {
            return;
        };
        let missing: Vec<(usize, PathBuf)> = stack
            .photo_indices
            .iter()
            .filter(|idx| !self.thumbs.contains_key(idx))
            .filter_map(|&idx| self.photos.get(idx).map(|p| (idx, p.path.clone())))
            .collect();
        if missing.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use rayon::prelude::*;
            let loaded: Vec<(usize, Arc<RenderImage>)> = missing
                .par_iter()
                .filter_map(|(idx, path)| {
                    let img = image::open(path).ok()?;
                    let thumb = img.thumbnail(260, 260).to_rgba8();
                    Some((*idx, rgba_image_to_render_image(thumb)))
                })
                .collect();
            if !loaded.is_empty() {
                let _ = tx.send(BgEvent::StackThumbsReady(loaded));
            }
        });
    }

    pub fn first_burst_stack_idx(&self) -> usize {
        self.stacks
            .iter()
            .position(|s| s.is_burst())
            .unwrap_or(0)
    }

    pub fn open_cull_at_stack(&mut self, stack_idx: usize, cx: &mut Context<Self>) {
        if self.stacks.is_empty() {
            return;
        }
        self.active_stack_idx = stack_idx.min(self.stacks.len() - 1);
        self.ensure_stack_thumbs_loaded(self.active_stack_idx);
        self.active_frame_pos = 0;
        let best_idx = self.stacks[self.active_stack_idx].best_idx;
        if let Some(p) = self.photos.get(best_idx) {
            self.loupe_focus = p.focus_point;
        }
        self.view = ViewMode::Cull;
        self.refresh_cull_loupes(cx);
        cx.notify();
    }

    pub fn open_darkroom(&mut self, photo_idx: usize, cx: &mut Context<Self>) {
        if photo_idx >= self.photos.len() {
            return;
        }
        self.darkroom_photo_idx = Some(photo_idx);
        self.view = ViewMode::Darkroom;
        self.split_compare = false;
        self.erase_menu_open = false;
        self.darkroom_zoom = 1.0;
        self.darkroom_pan = (0.0, 0.0);
        self.dragging_pan = false;
        self.mask_tool_active = false;
        self.color_pick_cursor = None;
        self.darkroom_original = self.thumbs.get(&photo_idx).cloned();
        self.darkroom_edited = self.thumbs.get(&photo_idx).cloned();
        self.rebuild_mask_silhouette();
        self.load_full_photo(photo_idx);
        cx.notify();
    }

    fn load_full_photo(&self, photo_idx: usize) {
        let Some(photo) = self.photos.get(photo_idx).cloned() else {
            return;
        };
        let gp_client = self.gphotos_client.clone();
        let album_dir = self.current_folder.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let mut from_remote = false;
            let path = if let Some(override_path) = photo.recipe.erased_override.clone() {
                override_path
            } else if let (Some(client), Some(dir)) = (gp_client, album_dir) {
                let full_candidate = dir.join("full").join(&photo.file_name);
                from_remote = photo.remote_url.is_some() && !full_candidate.exists();
                client.ensure_full_res(&dir, &photo, 1800)
            } else {
                photo.path.clone()
            };
            if let Ok(dyn_img) = image::open(&path) {
                let rgb = dyn_img.to_rgb8();
                let seed_rgb = extract_seed_rgb(&rgb);
                let max_dim = 1600u32;
                let work = if rgb.width() > max_dim || rgb.height() > max_dim {
                    let scale = max_dim as f32 / rgb.width().max(rgb.height()) as f32;
                    let nw = (rgb.width() as f32 * scale).round() as u32;
                    let nh = (rgb.height() as f32 * scale).round() as u32;
                    image::DynamicImage::ImageRgb8(rgb)
                        .resize(nw, nh, image::imageops::FilterType::Triangle)
                        .to_rgba8()
                } else {
                    image::DynamicImage::ImageRgb8(rgb).to_rgba8()
                };
                let preview = rgba_image_to_render_image(work.clone());
                let _ = tx.send(BgEvent::FullPhotoReady {
                    photo_idx,
                    rgba: Arc::new(work),
                    preview_bgra: preview,
                    seed_rgb,
                    elapsed_ms: t0.elapsed().as_millis(),
                    from_remote,
                });
            }
        });
    }

    pub fn schedule_darkroom_render(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };
        let recipe = self.photos[photo_idx].recipe.clone();
        self.darkroom_generation = self.darkroom_generation.wrapping_add(1);
        let generation = self.darkroom_generation;
        let show_tint = if self.show_mask_overlay && recipe.active_mask.is_some() {
            Some(self.theme.scheme.primary)
        } else {
            None
        };
        let overlay_path = recipe.double_exp.overlay_path.clone();
        let tx = self.tx.clone();

        std::thread::spawn(move || {
            let overlay = overlay_path
                .and_then(|p| image::open(p).ok())
                .map(|i| i.to_rgba8());
            let edited = render_edited(&src, &recipe, overlay.as_ref(), show_tint);
            let preview = rgba_image_to_render_image(edited);
            let _ = tx.send(BgEvent::EditedPreviewReady {
                photo_idx,
                generation,
                preview_bgra: preview,
            });
        });
        cx.notify();
    }

    pub fn cull_active_photo_idx(&self) -> Option<usize> {
        let stack = self.stacks.get(self.active_stack_idx)?;
        stack
            .photo_indices
            .get(self.active_frame_pos)
            .copied()
            .or(Some(stack.best_idx))
    }

    pub fn cull_compare_photo_idx(&self, stack: &PhotoStack) -> usize {
        if stack.photo_indices.len() <= 1 {
            return stack.best_idx;
        }
        let active = stack
            .photo_indices
            .get(self.active_frame_pos)
            .copied()
            .unwrap_or(stack.best_idx);
        if active != stack.best_idx {
            active
        } else {
            *stack.photo_indices.last().unwrap_or(&stack.best_idx)
        }
    }

    pub fn refresh_cull_loupes(&mut self, _cx: &mut Context<Self>) {
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return;
        };
        let best_idx = stack.best_idx;
        let comp_idx = self.cull_compare_photo_idx(stack);
        let active_idx = self.cull_active_photo_idx().unwrap_or(best_idx);
        let is_solo = stack.len() <= 1;
        let prefetch_photo = if stack.len() > 2 {
            let next_pos = (self.active_frame_pos + 1) % stack.len();
            stack.photo_indices.get(next_pos).and_then(|&i| self.photos.get(i).cloned())
        } else {
            None
        };

        let best_photo = self.photos[best_idx].clone();
        let comp_photo = self.photos[comp_idx].clone();
        let active_photo = self.photos[active_idx].clone();
        let gp_client = self.gphotos_client.clone();
        let album_dir = self.current_folder.clone();
        let (fx, fy) = self.loupe_focus;
        let zoom = self.loupe_zoom;
        let tx = self.tx.clone();

        std::thread::spawn(move || {
            let t0 = Instant::now();
            let resolve = |photo: &PhotoItem| -> PathBuf {
                if let (Some(client), Some(dir)) = (&gp_client, &album_dir) {
                    client.ensure_full_res(dir, photo, 1800)
                } else {
                    photo.path.clone()
                }
            };
            let best_path = resolve(&best_photo);
            let comp_path = if comp_idx == best_idx {
                best_path.clone()
            } else {
                resolve(&comp_photo)
            };
            let active_path = if active_idx == best_idx {
                best_path.clone()
            } else if active_idx == comp_idx {
                comp_path.clone()
            } else {
                resolve(&active_photo)
            };
            let load_rgba = |p: &PathBuf| -> Option<RgbaImage> {
                image::open(p).ok().map(|img| img.to_rgba8())
            };
            let Some(best_img) = load_rgba(&best_path) else {
                return;
            };
            let comp_img = if comp_path == best_path {
                best_img.clone()
            } else {
                load_rgba(&comp_path).unwrap_or_else(|| best_img.clone())
            };
            let active_img = if active_path == best_path {
                best_img.clone()
            } else if active_path == comp_path {
                comp_img.clone()
            } else {
                load_rgba(&active_path).unwrap_or_else(|| best_img.clone())
            };

            let (loupe_w, loupe_h) = if is_solo { (480, 680) } else { (480, 360) };
            let best_crop = extract_loupe_crop(&best_img, fx, fy, zoom, loupe_w, loupe_h);
            let comp_crop = extract_loupe_crop(&comp_img, fx, fy, zoom, loupe_w, loupe_h);

            let hero_resized = if active_img.width() > 1400 || active_img.height() > 1400 {
                let s = 1400.0 / active_img.width().max(active_img.height()) as f32;
                image::imageops::resize(
                    &active_img,
                    (active_img.width() as f32 * s) as u32,
                    (active_img.height() as f32 * s) as u32,
                    image::imageops::FilterType::Triangle,
                )
            } else {
                active_img
            };

            let _ = tx.send(BgEvent::LoupesReady {
                best_idx,
                comp_idx,
                best_crop: rgba_image_to_render_image(best_crop),
                comp_crop: rgba_image_to_render_image(comp_crop),
                hero_img: rgba_image_to_render_image(hero_resized),
                elapsed_ms: t0.elapsed().as_millis(),
            });

            // Quietly warm next frame in the burst so stepping frames is instant
            if let (Some(next_p), Some(client), Some(dir)) = (prefetch_photo, gp_client, album_dir) {
                let _ = client.ensure_full_res(&dir, &next_p, 1800);
            }
        });
    }

    pub fn set_decision(&mut self, photo_idx: usize, decision: PhotoDecision, cx: &mut Context<Self>) {
        let Some(photo) = self.photos.get_mut(photo_idx) else {
            return;
        };
        let prev = photo.decision;
        if prev == decision {
            photo.decision = PhotoDecision::Undecided;
        } else {
            photo.decision = decision;
        }
        self.undo_stack.push(UndoAction::Decision { photo_idx, prev });
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        cx.notify();
    }

    pub fn step_cull_frame(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return;
        };
        if stack.photo_indices.is_empty() {
            return;
        }
        let len = stack.photo_indices.len() as isize;
        let next = (self.active_frame_pos as isize + delta).rem_euclid(len) as usize;
        self.active_frame_pos = next;
        self.refresh_cull_loupes(cx);
        cx.notify();
    }

    pub fn step_cull_stack(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.stacks.is_empty() {
            return;
        }
        let len = self.stacks.len() as isize;
        let next = (self.active_stack_idx as isize + delta).rem_euclid(len) as usize;
        self.open_cull_at_stack(next, cx);
    }

    pub fn cycle_loupe_zoom(&mut self, cx: &mut Context<Self>) {
        self.loupe_zoom = if self.loupe_zoom < 1.5 {
            2.0
        } else if self.loupe_zoom < 3.0 {
            4.0
        } else {
            1.2
        };
        self.refresh_cull_loupes(cx);
        cx.notify();
    }

    pub fn set_loupe_focus(&mut self, fx: f32, fy: f32, cx: &mut Context<Self>) {
        self.loupe_focus = (fx.clamp(0.08, 0.92), fy.clamp(0.08, 0.92));
        self.refresh_cull_loupes(cx);
        cx.notify();
    }

    pub fn apply_cull_moves(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.current_folder.clone() else {
            return;
        };
        match apply_cull_to_trash(&folder, &self.photos) {
            Ok(0) => self.set_toast("No dropped photos to move", cx),
            Ok(n) => {
                self.set_toast(format!("Moved {n} dropped photos to .atelje-trash"), cx);
                self.load_folder(folder, self.source_kind, cx);
            }
            Err(e) => self.set_toast(format!("Apply cull failed: {e}"), cx),
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.undo_stack.pop() else {
            return;
        };
        match action {
            UndoAction::Decision { photo_idx, prev } => {
                if let Some(p) = self.photos.get_mut(photo_idx) {
                    p.decision = prev;
                }
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
            }
            UndoAction::Recipe { photo_idx, prev } => {
                if let Some(p) = self.photos.get_mut(photo_idx) {
                    p.recipe = prev;
                }
                self.rebuild_mask_silhouette();
                self.schedule_darkroom_render(cx);
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
            }
        }
        cx.notify();
    }

    fn push_recipe_undo(&mut self, photo_idx: usize) {
        if let Some(p) = self.photos.get(photo_idx) {
            self.undo_stack.push(UndoAction::Recipe {
                photo_idx,
                prev: p.recipe.clone(),
            });
        }
    }

    pub fn set_fader_normalized(&mut self, kind: FaderKind, norm: f32, record_undo: bool, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        if record_undo {
            self.push_recipe_undo(idx);
        }
        let t = norm.clamp(0.0, 1.0);
        let recipe = &mut self.photos[idx].recipe;
        match kind {
            FaderKind::Shadows => recipe.tone.shadows = ((t * 200.0) - 100.0).round(),
            FaderKind::Highlights => recipe.tone.highlights = ((t * 200.0) - 100.0).round(),
            FaderKind::Dehaze => recipe.tone.dehaze = (t * 100.0).round(),
            FaderKind::Denoise => recipe.tone.denoise = (t * 100.0).round(),
            FaderKind::Detail => recipe.tone.detail = (t * 100.0).round(),
            FaderKind::Vibrance => recipe.tone.vibrance = ((t * 200.0) - 100.0).round(),
            FaderKind::ColorRadius => recipe.color_pick.sample_radius = (4.0 + t * 36.0).round() as u32,
            FaderKind::ColorTolerance => recipe.color_pick.tolerance = ((0.03 + t * 0.19) * 1000.0).round() / 1000.0,
            FaderKind::DoubleOpacity => recipe.double_exp.opacity = (t * 100.0).round() / 100.0,
            FaderKind::Rotation => recipe.crop_doc.rotation_deg = (((t * 30.0) - 15.0) * 10.0).round() / 10.0,
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        if kind == FaderKind::ColorRadius {
            cx.notify();
        } else {
            self.schedule_darkroom_render(cx);
        }
    }

    pub fn reset_fader(&mut self, kind: FaderKind, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        let recipe = &mut self.photos[idx].recipe;
        match kind {
            FaderKind::Shadows => recipe.tone.shadows = 0.0,
            FaderKind::Highlights => recipe.tone.highlights = 0.0,
            FaderKind::Dehaze => recipe.tone.dehaze = 0.0,
            FaderKind::Denoise => recipe.tone.denoise = 0.0,
            FaderKind::Detail => recipe.tone.detail = 0.0,
            FaderKind::Vibrance => recipe.tone.vibrance = 0.0,
            FaderKind::ColorRadius => recipe.color_pick.sample_radius = 14,
            FaderKind::ColorTolerance => recipe.color_pick.tolerance = 0.09,
            FaderKind::DoubleOpacity => recipe.double_exp.opacity = 0.55,
            FaderKind::Rotation => recipe.crop_doc.rotation_deg = 0.0,
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn rotate_darkroom_90(&mut self, delta: i8, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        let cur = self.photos[idx].recipe.crop_doc.quarter_turns as i8;
        self.photos[idx].recipe.crop_doc.quarter_turns = (cur + delta).rem_euclid(4) as u8;
        self.darkroom_pan = (0.0, 0.0);
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn adjust_darkroom_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let next = (self.darkroom_zoom * factor).clamp(1.0, 6.0);
        self.darkroom_zoom = if next < 1.03 { 1.0 } else { (next * 20.0).round() / 20.0 };
        if self.darkroom_zoom <= 1.01 {
            self.darkroom_pan = (0.0, 0.0);
        }
        cx.notify();
    }

    pub fn reset_darkroom_view(&mut self, cx: &mut Context<Self>) {
        self.darkroom_zoom = 1.0;
        self.darkroom_pan = (0.0, 0.0);
        cx.notify();
    }

    pub fn pan_darkroom_by(&mut self, dx: f32, dy: f32, max_x: f32, max_y: f32, cx: &mut Context<Self>) {
        if self.darkroom_zoom <= 1.01 {
            self.darkroom_pan = (0.0, 0.0);
            return;
        }
        self.darkroom_pan = (
            (self.darkroom_pan.0 + dx).clamp(-max_x.max(0.0), max_x.max(0.0)),
            (self.darkroom_pan.1 + dy).clamp(-max_y.max(0.0), max_y.max(0.0)),
        );
        cx.notify();
    }

    pub fn apply_issue_fix(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(issue) = self.photos[photo_idx].issues.get(issue_idx).cloned() else {
            return;
        };
        self.push_recipe_undo(photo_idx);
        let recipe = &mut self.photos[photo_idx].recipe;
        match issue.kind {
            IssueKind::Straighten { angle_deg } => recipe.crop_doc.rotation_deg = angle_deg,
            IssueKind::LiftShadows { strength } => recipe.tone.shadows = strength,
            IssueKind::RecoverHighlights { strength } => recipe.tone.highlights = -strength,
            IssueKind::Dehaze { strength } => recipe.tone.dehaze = strength,
            IssueKind::Denoise { strength } => recipe.tone.denoise = strength,
            IssueKind::DocumentScan => recipe.crop_doc.doc_scan = DocScanMode::Color,
            IssueKind::SoftFocus => recipe.tone.detail = 32.0,
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn handle_stage_click(&mut self, u: f32, v: f32, cx: &mut Context<Self>) {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return;
        }
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };

        let turns = self.photos[photo_idx].recipe.crop_doc.quarter_turns % 4;
        let oriented = || match turns {
            1 => image::imageops::rotate90(&*src),
            2 => image::imageops::rotate180(&*src),
            3 => image::imageops::rotate270(&*src),
            _ => (*src).clone(),
        };

        match self.darkroom_tab {
            DarkroomTab::ColorPick => {
                self.push_recipe_undo(photo_idx);
                let radius = self.photos[photo_idx].recipe.color_pick.sample_radius;
                let sample_src = oriented();
                let picked = sample_average_color(&sample_src, u, v, radius);
                let cp = &mut self.photos[photo_idx].recipe.color_pick;
                let already = cp.picked_colors.iter().any(|c| {
                    let dr = c.r as i32 - picked.r as i32;
                    let dg = c.g as i32 - picked.g as i32;
                    let db = c.b as i32 - picked.b as i32;
                    dr * dr + dg * dg + db * db < 140
                });
                if !already {
                    cp.picked_colors.push(picked);
                }
                self.color_pick_cursor = Some((u, v));
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
                self.schedule_darkroom_render(cx);
            }
            DarkroomTab::Tone => {
                if !self.mask_tool_active && self.photos[photo_idx].recipe.active_mask.is_none() {
                    return;
                }
                self.push_recipe_undo(photo_idx);
                let seg_src = oriented();
                match self.mask_brush_mode {
                    MaskBrushMode::ClickSegment => {
                        let mask = segment_at_point(&seg_src, u, v);
                        self.photos[photo_idx].recipe.active_mask = Some(mask);
                        self.show_mask_overlay = true;
                    }
                    MaskBrushMode::PaintAdd | MaskBrushMode::PaintSubtract => {
                        let add = self.mask_brush_mode == MaskBrushMode::PaintAdd;
                        let mask = self.photos[photo_idx]
                            .recipe
                            .active_mask
                            .get_or_insert_with(|| MaskData {
                                width: 256,
                                height: 256,
                                alpha: vec![0; 256 * 256],
                                inverted: false,
                            });
                        mask.paint_circle(u, v, 0.045, add);
                        self.show_mask_overlay = true;
                    }
                }
                self.rebuild_mask_silhouette();
                self.schedule_darkroom_render(cx);
            }
            DarkroomTab::DoubleExposure | DarkroomTab::CropDoc => {}
        }
    }

    pub fn invert_active_mask(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        if let Some(mask) = self.photos[photo_idx].recipe.active_mask.as_mut() {
            mask.inverted = !mask.inverted;
            self.rebuild_mask_silhouette();
            self.schedule_darkroom_render(cx);
        }
    }

    pub fn clear_active_mask(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(photo_idx);
        self.photos[photo_idx].recipe.active_mask = None;
        self.mask_silhouette = None;
        self.mask_tool_active = false;
        self.mask_brush_mode = MaskBrushMode::ClickSegment;
        self.schedule_darkroom_render(cx);
    }

    pub fn rebuild_mask_silhouette(&mut self) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            self.mask_silhouette = None;
            return;
        };
        let Some(mask) = self.photos.get(photo_idx).and_then(|p| p.recipe.active_mask.as_ref()) else {
            self.mask_silhouette = None;
            return;
        };
        let bgra = mask.silhouette_bgra(22, self.theme.scheme.on_primary_container, self.theme.scheme.surface_dim);
        self.mask_silhouette = Some(bgra_image_to_render_image(bgra));
    }

    pub fn run_erase_object(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(mask) = self.photos[photo_idx].recipe.active_mask.clone() else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };
        self.erase_busy = true;
        self.erase_menu_open = false;
        let path = self.photos[photo_idx].path.clone();
        let toolchain = self.config.ai.clone();
        let out_dir = Config::data_dir().join("edits");
        let tx = self.tx.clone();

        if toolchain.has_flux_erase() {
            self.set_toast("Erasing with FLUX.1-Fill Vulkan…", cx);
        } else {
            self.set_toast("Erasing selected region…", cx);
        }

        std::thread::spawn(move || {
            let res = erase_masked_object(&path, &src, &mask, &toolchain, &out_dir)
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::EraseFinished {
                photo_idx,
                result: res,
            });
        });
        cx.notify();
    }

    pub fn run_local_unblur(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        self.erase_menu_open = false;
        self.push_recipe_undo(photo_idx);
        self.photos[photo_idx].recipe.tone.detail = 68.0;
        self.show_mask_overlay = false;
        self.schedule_darkroom_render(cx);
        self.set_toast("Applied masked detail unblur", cx);
    }

    pub fn export_darkroom_photo(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let photo = self.photos[photo_idx].clone();
        let tx = self.tx.clone();
        self.set_toast("Exporting full-resolution photo…", cx);

        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<PathBuf> {
                let src_path = photo
                    .recipe
                    .erased_override
                    .clone()
                    .unwrap_or_else(|| photo.path.clone());
                let full = image::open(&src_path)?.to_rgba8();
                let overlay = photo
                    .recipe
                    .double_exp
                    .overlay_path
                    .as_ref()
                    .and_then(|p| image::open(p).ok())
                    .map(|i| i.to_rgba8());
                let rendered = render_edited(&full, &photo.recipe, overlay.as_ref(), None);
                let parent = photo
                    .path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(Config::data_dir);
                let stem = photo
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("photo");
                let out_path = parent.join(format!("{stem}_atelje.jpg"));
                image::DynamicImage::ImageRgba8(rendered)
                    .to_rgb8()
                    .save(&out_path)?;
                Ok(out_path)
            })()
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ExportFinished(result));
        });
    }

    pub fn set_vram_profile(&mut self, profile: VramProfile, cx: &mut Context<Self>) {
        self.config.vram_profile = profile;
        let _ = self.config.save(&self.config_path);
        cx.notify();
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.config.theme_mode = mode;
        self.recompute_theme();
        self.rebuild_mask_silhouette();
        let _ = self.config.save(&self.config_path);
        cx.notify();
    }

    pub fn set_hotkey_preset(&mut self, preset: HotkeyPreset, cx: &mut Context<Self>) {
        self.config.hotkeys = HotkeyMap::from_preset(preset);
        let _ = self.config.save(&self.config_path);
        cx.notify();
    }

    pub fn set_window_controls(&mut self, mode: WindowControlsMode, cx: &mut Context<Self>) {
        self.config.window_controls = mode;
        let _ = self.config.save(&self.config_path);
        cx.notify();
    }

    pub fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;

        if ctrl && key == "," {
            self.settings_open = !self.settings_open;
            self.source_menu_open = false;
            cx.notify();
            return;
        }
        if key == "escape" {
            if self.settings_open {
                self.settings_open = false;
            } else if self.source_menu_open {
                self.source_menu_open = false;
            } else if self.split_compare {
                self.split_compare = false;
            } else if matches!(self.view, ViewMode::Darkroom | ViewMode::Cull) {
                self.view = ViewMode::Gallery;
            }
            cx.notify();
            return;
        }

        if self.settings_open {
            return;
        }

        match self.view {
            ViewMode::Gallery => {
                if key == "enter" && !self.stacks.is_empty() {
                    let target = self
                        .hovered_stack
                        .unwrap_or_else(|| self.first_burst_stack_idx());
                    self.open_cull_at_stack(target, cx);
                }
            }
            ViewMode::Cull => {
                let hk = self.config.hotkeys.clone();
                if key == hk.prev_frame || key == "left" {
                    self.step_cull_frame(-1, cx);
                } else if key == hk.next_frame || key == "right" {
                    self.step_cull_frame(1, cx);
                } else if key == hk.keep || key == "up" {
                    if let Some(idx) = self.cull_active_photo_idx() {
                        self.set_decision(idx, PhotoDecision::Kept, cx);
                    }
                } else if key == hk.drop || key == "down" || key == "delete" {
                    if let Some(idx) = self.cull_active_photo_idx() {
                        self.set_decision(idx, PhotoDecision::Dropped, cx);
                    }
                } else if key == hk.edit || key == "enter" {
                    if let Some(idx) = self.cull_active_photo_idx() {
                        self.open_darkroom(idx, cx);
                    }
                } else if key == hk.next_stack || key == "space" {
                    self.step_cull_stack(1, cx);
                } else if key == hk.undo || (ctrl && key == "z") {
                    self.undo(cx);
                } else if key == "c" {
                    self.cycle_loupe_zoom(cx);
                }
            }
            ViewMode::Darkroom => {
                if key == "space" {
                    if !self.split_compare {
                        self.split_compare = true;
                        cx.notify();
                    }
                } else if key == "tab" {
                    self.panel_hidden = !self.panel_hidden;
                    cx.notify();
                } else if key == "z" && ctrl {
                    self.undo(cx);
                } else if key == "=" || key == "+" {
                    self.adjust_darkroom_zoom(1.25, cx);
                } else if key == "-" {
                    self.adjust_darkroom_zoom(0.8, cx);
                } else if key == "0" {
                    self.reset_darkroom_view(cx);
                } else if key == "[" {
                    self.rotate_darkroom_90(-1, cx);
                } else if key == "]" {
                    self.rotate_darkroom_90(1, cx);
                } else if key == "m" && self.darkroom_tab == DarkroomTab::Tone {
                    self.mask_tool_active = !self.mask_tool_active;
                    cx.notify();
                }
            }
        }
    }

    pub fn handle_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.view == ViewMode::Darkroom && event.keystroke.key.as_str() == "space" && self.split_compare {
            self.split_compare = false;
            cx.notify();
        }
    }
}

fn default_pictures_dir() -> Option<PathBuf> {
    if let Some(p) = dirs::picture_dir()
        && p.is_dir()
    {
        return Some(p);
    }
    None
}

struct AnalyzedLibrary {
    photos: Vec<PhotoItem>,
    stacks: Vec<PhotoStack>,
    thumbs: Vec<(usize, Arc<RenderImage>)>,
    seed_rgb: u32,
    decode_analyze_ms: u128,
    stack_ms: u128,
}

fn analyze_and_stack(mut photos: Vec<PhotoItem>, similarity_threshold: f32) -> AnalyzedLibrary {
    struct AnalyzedPhoto {
        idx: usize,
        thumb_rgb: image::RgbImage,
        analysis: atelje_core::PhotoAnalysis,
        issues: Vec<atelje_core::PhotoIssue>,
        seed: u32,
    }

    let t_analyze = Instant::now();
    use rayon::prelude::*;
    let analyzed: Vec<AnalyzedPhoto> = photos
        .par_iter()
        .enumerate()
        .filter_map(|(idx, photo)| {
            let img = image::open(&photo.path).ok()?;
            let thumb_rgb = img.thumbnail(260, 260).to_rgb8();
            let analysis = analyze_thumbnail(&thumb_rgb);
            let issues = inspect_thumbnail(&thumb_rgb, analysis.sharpness);
            let seed = extract_seed_rgb(&thumb_rgb);
            Some(AnalyzedPhoto {
                idx,
                thumb_rgb,
                analysis,
                issues,
                seed,
            })
        })
        .collect();
    let decode_analyze_ms = t_analyze.elapsed().as_millis();

    let mut descriptors = vec![[0.0f32; atelje_core::DESCRIPTOR_DIM]; photos.len()];
    let mut thumb_map: HashMap<usize, image::RgbImage> = HashMap::with_capacity(analyzed.len());
    let mut seed_rgb = 0xF2C682u32;
    let mut got_seed = false;

    for item in analyzed {
        descriptors[item.idx] = item.analysis.descriptor;
        photos[item.idx].sharpness = item.analysis.sharpness;
        photos[item.idx].quality_score = item.analysis.quality_score;
        photos[item.idx].focus_point = item.analysis.focus_point;
        photos[item.idx].issues = item.issues;
        if !got_seed {
            seed_rgb = item.seed;
            got_seed = true;
        }
        thumb_map.insert(item.idx, item.thumb_rgb);
    }

    let t_stack = Instant::now();
    let stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
    let stack_ms = t_stack.elapsed().as_millis();

    // Only decode the first 48 cover RenderImages eagerly; remaining covers decode lazily as scrolled into view
    let cover_indices: Vec<usize> = stacks.iter().take(48).map(|s| s.best_idx).collect();
    let thumbs: Vec<(usize, Arc<RenderImage>)> = cover_indices
        .into_iter()
        .filter_map(|idx| {
            let rgb = thumb_map.remove(&idx)?;
            let rgba = image::DynamicImage::ImageRgb8(rgb).to_rgba8();
            Some((idx, rgba_image_to_render_image(rgba)))
        })
        .collect();

    AnalyzedLibrary {
        photos,
        stacks,
        thumbs,
        seed_rgb,
        decode_analyze_ms,
        stack_ms,
    }
}

fn decode_subfolder_covers(folders: &[SubfolderEntry]) -> Vec<(PathBuf, Arc<RenderImage>)> {
    use rayon::prelude::*;
    folders
        .par_iter()
        .filter_map(|f| {
            let cover = f.cover_path.as_ref()?;
            let img = image::open(cover).ok()?;
            let thumb = img.thumbnail(320, 220).to_rgba8();
            Some((f.path.clone(), rgba_image_to_render_image(thumb)))
        })
        .collect()
}

fn spawn_folder_load(
    folder: PathBuf,
    source_kind: SourceKind,
    similarity_threshold: f32,
    tx: Sender<BgEvent>,
) {
    let t_total = Instant::now();
    let subfolders = if source_kind == SourceKind::LocalFolder {
        scan_subfolders(&folder)
    } else {
        Vec::new()
    };
    let subfolder_covers = decode_subfolder_covers(&subfolders);
    let Ok(photos) = scan_folder(&folder) else {
        let _ = tx.send(BgEvent::Toast("Could not scan folder".into()));
        return;
    };
    let display_name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Album")
        .to_string();

    let AnalyzedLibrary {
        photos,
        stacks,
        thumbs,
        seed_rgb,
        decode_analyze_ms,
        stack_ms,
    } = analyze_and_stack(photos, similarity_threshold);
    let total_ms = t_total.elapsed().as_millis();
    let burst_stacks = stacks.iter().filter(|s| s.is_burst()).count();
    let issue_photos = photos.iter().filter(|p| !p.issues.is_empty()).count();
    let issue_stacks = stacks
        .iter()
        .filter(|s| s.photo_indices.iter().any(|&i| !photos[i].issues.is_empty()))
        .count();

    let bench = LoadBenchMetrics {
        account: String::new(),
        album_title: display_name.clone(),
        source: format!("{source_kind:?}"),
        total_items: photos.len(),
        photo_count: photos.len(),
        video_skipped: 0,
        stack_count: stacks.len(),
        burst_stacks,
        issue_photos,
        issue_stacks,
        connect_ms: 0,
        list_items_ms: 0,
        first_screen_ms: total_ms,
        download_ms: 0,
        decode_analyze_ms,
        stack_ms,
        total_ms,
        warm_manifest_hit: false,
        bytes_downloaded: 0,
        cached_hits: photos.len(),
        failed_downloads: 0,
        cache_disk_bytes: dir_size_bytes(&folder),
        rss_mb: 0.0,
        hwm_mb: 0.0,
        vram_mb: 0.0,
        cpu_user_ms: 0,
        cpu_sys_ms: 0,
    };

    let _ = tx.send(BgEvent::FolderLoaded {
        folder,
        display_name,
        source_kind,
        photos,
        stacks,
        subfolders,
        subfolder_covers,
        seed_rgb,
        thumbs,
        bench: Some(Box::new(bench)),
    });
}

fn spawn_gphotos_load(
    client: Arc<GPhotosClient>,
    album: GPhotosAlbum,
    similarity_threshold: f32,
    connect_ms: u128,
    tx: Sender<BgEvent>,
) {
    let t_total = Instant::now();
    let cache_root = Config::data_dir().join("cache");
    let album_dir = cache_root.join("gphotos").join(&album.media_key);
    let _ = std::fs::create_dir_all(album_dir.join("thumbs"));

    // Fast Warm Path: load persisted manifest + analysis cache immediately (zero network wait!)
    if let Some(cached) = load_album_cache(&album_dir)
        && !cached.items.is_empty()
    {
        let mut photos = GPhotosClient::build_photos_from_items(&album_dir, &cached.items);
        let all_thumbs_exist = photos.iter().all(|p| p.path.exists());
        let all_analyzed = photos
            .iter()
            .all(|p| cached.analysis.contains_key(&p.file_name));

        if all_thumbs_exist && all_analyzed {
            let t_warm = Instant::now();
            let mut descriptors = vec![[0.0f32; DESCRIPTOR_DIM]; photos.len()];
            let mut seed_rgb = 0xF2C682u32;
            let mut got_seed = false;
            for (idx, p) in photos.iter_mut().enumerate() {
                if let Some(meta) = cached.analysis.get(&p.file_name) {
                    if meta.descriptor.len() == DESCRIPTOR_DIM {
                        descriptors[idx].copy_from_slice(&meta.descriptor);
                    }
                    p.sharpness = meta.sharpness;
                    p.quality_score = meta.quality_score;
                    p.focus_point = meta.focus_point;
                    p.issues = meta.issues.clone();
                    if !got_seed {
                        seed_rgb = meta.seed_rgb;
                        got_seed = true;
                    }
                }
            }
            let t_stack = Instant::now();
            let stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
            let stack_ms = t_stack.elapsed().as_millis();

            // Decode only initial visible ~40 covers so first frame appears in <50ms
            use rayon::prelude::*;
            let t_dec = Instant::now();
            let initial_covers: Vec<(usize, PathBuf)> = stacks
                .iter()
                .take(40)
                .map(|s| (s.best_idx, photos[s.best_idx].path.clone()))
                .collect();
            let thumbs: Vec<(usize, Arc<RenderImage>)> = initial_covers
                .par_iter()
                .filter_map(|(idx, path)| {
                    let img = image::open(path).ok()?;
                    let thumb = img.thumbnail(260, 260).to_rgba8();
                    Some((*idx, rgba_image_to_render_image(thumb)))
                })
                .collect();
            let decode_ms = t_dec.elapsed().as_millis();
            let warm_total = t_warm.elapsed().as_millis();
            let burst_stacks = stacks.iter().filter(|s| s.is_burst()).count();
            let issue_photos = photos.iter().filter(|p| !p.issues.is_empty()).count();
            let issue_stacks = stacks
                .iter()
                .filter(|s| s.photo_indices.iter().any(|&i| !photos[i].issues.is_empty()))
                .count();
            let total_items = cached.items.len();
            let video_skipped = total_items.saturating_sub(photos.len());

            let bench = LoadBenchMetrics {
                account: client.account().to_string(),
                album_title: album.title.clone(),
                source: "GooglePhotos".into(),
                total_items,
                photo_count: photos.len(),
                video_skipped,
                stack_count: stacks.len(),
                burst_stacks,
                issue_photos,
                issue_stacks,
                connect_ms,
                list_items_ms: 0,
                first_screen_ms: warm_total,
                download_ms: 0,
                decode_analyze_ms: decode_ms,
                stack_ms,
                total_ms: warm_total,
                warm_manifest_hit: true,
                bytes_downloaded: 0,
                cached_hits: photos.len(),
                failed_downloads: 0,
                cache_disk_bytes: dir_size_bytes(&album_dir),
                rss_mb: 0.0,
                hwm_mb: 0.0,
                vram_mb: 0.0,
                cpu_user_ms: 0,
                cpu_sys_ms: 0,
            };

            let _ = tx.send(BgEvent::FolderLoaded {
                folder: album_dir,
                display_name: album.title,
                source_kind: SourceKind::GooglePhotos,
                photos,
                stacks,
                subfolders: Vec::new(),
                subfolder_covers: Vec::new(),
                seed_rgb,
                thumbs,
                bench: Some(Box::new(bench)),
            });
            return;
        }
    }

    // Cold / Progressive Streaming Path
    let t_list = Instant::now();
    let all_items = match client.list_album_items(&album.media_key) {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(BgEvent::Toast(format!("Google Photos error: {e}")));
            return;
        }
    };
    let list_items_ms = t_list.elapsed().as_millis();
    let total_items = all_items.len();
    let mut photos = GPhotosClient::build_photos_from_items(&album_dir, &all_items);
    let video_skipped = total_items.saturating_sub(photos.len());

    // Immediately show aspect-exact M3E skeletons so the gallery layout is visible before downloads start!
    let skeleton_stacks: Vec<PhotoStack> = (0..photos.len())
        .map(|i| PhotoStack {
            id: i,
            photo_indices: vec![i],
            best_idx: i,
        })
        .collect();
    let _ = tx.send(BgEvent::AlbumSkeletonReady {
        folder: album_dir.clone(),
        display_name: album.title.clone(),
        source_kind: SourceKind::GooglePhotos,
        photos: photos.clone(),
        stacks: skeleton_stacks,
    });

    // Stream in priority waves: wave 1 = first 36 photos (instant first screen!), then waves of 96
    let mut descriptors = vec![[0.0f32; DESCRIPTOR_DIM]; photos.len()];
    let mut analysis_map: HashMap<String, CachedPhotoMeta> = HashMap::with_capacity(photos.len());
    let mut seed_rgb = 0xF2C682u32;
    let mut got_seed = false;
    let mut total_bytes = 0u64;
    let mut total_cached = 0usize;
    let mut total_failed = 0usize;
    let mut download_ms = 0u128;
    let mut decode_analyze_ms = 0u128;
    let mut first_screen_ms = 0u128;

    let mut pos = 0usize;
    let mut wave = 0usize;
    while pos < photos.len() {
        let wave_size = if wave == 0 { 36 } else { 96 };
        let end = (pos + wave_size).min(photos.len());
        let indices: Vec<usize> = (pos..end).collect();
        pos = end;

        let t_dl = Instant::now();
        let (ready_idxs, bytes, cached_n, failed_n) =
            client.download_photo_batch(&photos, &indices, 320);
        download_ms += t_dl.elapsed().as_millis();
        total_bytes += bytes;
        total_cached += cached_n;
        total_failed += failed_n;

        let t_an = Instant::now();
        use rayon::prelude::*;
        let need_render = wave <= 1;
        let analyzed: Vec<(usize, Option<Arc<RenderImage>>, CachedPhotoMeta)> = ready_idxs
            .par_iter()
            .filter_map(|&idx| {
                let img = image::open(&photos[idx].path).ok()?;
                let thumb_rgb = img.thumbnail(260, 260).to_rgb8();
                let analysis = analyze_thumbnail(&thumb_rgb);
                let issues = inspect_thumbnail(&thumb_rgb, analysis.sharpness);
                let seed = extract_seed_rgb(&thumb_rgb);
                let render = if need_render {
                    let rgba = image::DynamicImage::ImageRgb8(thumb_rgb).to_rgba8();
                    Some(rgba_image_to_render_image(rgba))
                } else {
                    None
                };
                let meta = CachedPhotoMeta {
                    descriptor: analysis.descriptor.to_vec(),
                    sharpness: analysis.sharpness,
                    quality_score: analysis.quality_score,
                    focus_point: analysis.focus_point,
                    issues,
                    seed_rgb: seed,
                };
                Some((idx, render, meta))
            })
            .collect();
        decode_analyze_ms += t_an.elapsed().as_millis();

        let mut batch_renders = Vec::new();
        for (idx, render, meta) in analyzed {
            if meta.descriptor.len() == DESCRIPTOR_DIM {
                descriptors[idx].copy_from_slice(&meta.descriptor);
            }
            photos[idx].sharpness = meta.sharpness;
            photos[idx].quality_score = meta.quality_score;
            photos[idx].focus_point = meta.focus_point;
            photos[idx].issues = meta.issues.clone();
            if !got_seed {
                seed_rgb = meta.seed_rgb;
                got_seed = true;
            }
            analysis_map.insert(photos[idx].file_name.clone(), meta);
            if let Some(r) = render {
                batch_renders.push((idx, r));
            }
        }
        if wave == 0 {
            first_screen_ms = connect_ms + t_total.elapsed().as_millis();
        }
        let _ = tx.send(BgEvent::ThumbsBatchReady {
            thumbs: batch_renders,
            loaded: end,
            total: photos.len(),
        });
        wave += 1;
    }

    let t_stack = Instant::now();
    let stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
    let stack_ms = t_stack.elapsed().as_millis();

    // Persist manifest + analysis cache so future opens take <100 ms!
    let disk_cache = AlbumDiskCache {
        album_title: album.title.clone(),
        items: all_items,
        analysis: analysis_map,
    };
    save_album_cache(&album_dir, &disk_cache);

    // Decode first 40 stack covers for immediate gallery view
    use rayon::prelude::*;
    let cover_thumbs: Vec<(usize, Arc<RenderImage>)> = stacks
        .iter()
        .take(40)
        .collect::<Vec<_>>()
        .par_iter()
        .filter_map(|s| {
            let idx = s.best_idx;
            let img = image::open(&photos[idx].path).ok()?;
            let thumb = img.thumbnail(260, 260).to_rgba8();
            Some((idx, rgba_image_to_render_image(thumb)))
        })
        .collect();

    let total_ms = connect_ms + t_total.elapsed().as_millis();
    let burst_stacks = stacks.iter().filter(|s| s.is_burst()).count();
    let issue_photos = photos.iter().filter(|p| !p.issues.is_empty()).count();
    let issue_stacks = stacks
        .iter()
        .filter(|s| s.photo_indices.iter().any(|&i| !photos[i].issues.is_empty()))
        .count();

    let bench = LoadBenchMetrics {
        account: client.account().to_string(),
        album_title: album.title.clone(),
        source: "GooglePhotos".into(),
        total_items,
        photo_count: photos.len(),
        video_skipped,
        stack_count: stacks.len(),
        burst_stacks,
        issue_photos,
        issue_stacks,
        connect_ms,
        list_items_ms,
        first_screen_ms,
        download_ms,
        decode_analyze_ms,
        stack_ms,
        total_ms,
        warm_manifest_hit: false,
        bytes_downloaded: total_bytes,
        cached_hits: total_cached,
        failed_downloads: total_failed,
        cache_disk_bytes: dir_size_bytes(&album_dir),
        rss_mb: 0.0,
        hwm_mb: 0.0,
        vram_mb: 0.0,
        cpu_user_ms: 0,
        cpu_sys_ms: 0,
    };

    let _ = tx.send(BgEvent::FolderLoaded {
        folder: album_dir,
        display_name: album.title,
        source_kind: SourceKind::GooglePhotos,
        photos,
        stacks,
        subfolders: Vec::new(),
        subfolder_covers: Vec::new(),
        seed_rgb,
        thumbs: cover_thumbs,
        bench: Some(Box::new(bench)),
    });
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            sum += dir_size_bytes(&p);
        } else if let Ok(m) = entry.metadata() {
            sum += m.len();
        }
    }
    sum
}

fn sample_proc_memory_mb() -> (f64, f64) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (0.0, 0.0);
    };
    let mut rss_kb = 0.0;
    let mut hwm_kb = 0.0;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        }
    }
    (rss_kb / 1024.0, hwm_kb / 1024.0)
}

fn sample_proc_cpu_ms() -> (u64, u64) {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return (0, 0);
    };
    let Some(after_comm) = stat.rsplit_once(')').map(|(_, r)| r) else {
        return (0, 0);
    };
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    let utime = fields.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let stime = fields.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (utime * 10, stime * 10)
}

fn sample_gpu_vram_mb() -> f64 {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return 0.0;
    };
    for entry in entries.flatten() {
        let p = entry.path().join("device/mem_info_vram_used");
        if let Ok(s) = std::fs::read_to_string(p)
            && let Ok(bytes) = s.trim().parse::<u64>()
        {
            return bytes as f64 / (1024.0 * 1024.0);
        }
    }
    0.0
}
