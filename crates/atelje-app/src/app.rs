use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use atelje_core::{
    AdbDevice, AiCancelToken, AiEditKind, AiEditLayer, AiEditRequest, AiModelChoice, AiProgress,
    AiRunOutcome, AlbumDiskCache, CachedPhotoMeta, ComputeBackend, Config, DESCRIPTOR_DIM,
    DocScanMode, EditRecipe, EraseRequest, GPhotosAlbum, GPhotosClient, GpuInfo, HotkeyMap,
    HotkeyPreset, IssueKind, M3Scheme, MaskData, PhotoDecision, PhotoItem, PhotoStack, SourceKind,
    SubfolderEntry, ThemeMode, VramProfile, WindowControlsMode, ai_cache_path, analyze_thumbnail,
    apply_cull_to_trash, apply_unstacked_splits, build_stacks, detect_adb_devices,
    erase_masked_object, extract_seed_rgb, inspect_thumbnail, load_album_cache, make_frosted_base,
    mark_photos_unstacked, render_edited, render_gemini_shimmer_bgra, render_live_stroke_bgra,
    render_selection_overlay_bgra, rgba_to_bgra, run_flux2_ai_edit, sample_average_color,
    save_album_cache, save_album_state, save_jpeg_preserving_metadata, scan_folder,
    scan_subfolders, segment_at_point, shutdown_ai_server, sync_adb_album,
};
use gpui::{
    Context, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, RenderImage, ScrollDelta,
    ScrollEvent, ScrollHandle, Window, point, px,
};
use image::{Frame, RgbaImage};
use serde::Serialize;
use smallvec::smallvec;

use crate::smooth_scroll::SmoothWheel;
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
    AiLayerStrength(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Add,
    Subtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CullMode {
    SideBySide,
    Overlay,
}

#[derive(Debug, Clone)]
pub struct CullOverlaySnapshot {
    pub champ: usize,
    pub challenger: Option<usize>,
    pub queue: VecDeque<usize>,
    pub losers: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct CullOverlayState {
    pub champ: usize,
    pub challenger: Option<usize>,
    pub queue: VecDeque<usize>,
    pub losers: Vec<usize>,
    pub show_challenger: bool,
    pub history: Vec<CullOverlaySnapshot>,
}

impl CullOverlayState {
    pub fn from_indices(indices: &[usize]) -> Option<Self> {
        let &first = indices.first()?;
        let challenger = indices.get(1).copied();
        let queue = indices.iter().skip(2).copied().collect();
        Some(Self {
            champ: first,
            challenger,
            queue,
            losers: Vec::new(),
            show_challenger: false,
            history: Vec::new(),
        })
    }

    pub fn is_done(&self) -> bool {
        self.challenger.is_none()
    }

    pub fn visible_photo(&self) -> usize {
        if self.show_challenger
            && let Some(b) = self.challenger
        {
            return b;
        }
        self.champ
    }

    pub fn total_rounds(&self) -> usize {
        self.losers.len() + self.queue.len() + usize::from(self.challenger.is_some())
    }

    pub fn current_round(&self) -> usize {
        (self.losers.len() + 1).min(self.total_rounds().max(1))
    }

    pub fn pick(&mut self, pick_challenger: bool) -> bool {
        let Some(chall) = self.challenger else {
            return false;
        };
        self.history.push(CullOverlaySnapshot {
            champ: self.champ,
            challenger: self.challenger,
            queue: self.queue.clone(),
            losers: self.losers.clone(),
        });
        if pick_challenger {
            self.losers.push(self.champ);
            self.champ = chall;
        } else {
            self.losers.push(chall);
        }
        self.challenger = self.queue.pop_front();
        self.show_challenger = false;
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.history.pop() else {
            return false;
        };
        self.champ = snap.champ;
        self.challenger = snap.challenger;
        self.queue = snap.queue;
        self.losers = snap.losers;
        self.show_challenger = false;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Left,
    Right,
    Top,
    Bottom,
    Move,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub created_at: Instant,
}

pub enum BgEvent {
    StreamStacksUpdated {
        folder: PathBuf,
        display_name: String,
        source_kind: SourceKind,
        photos: Vec<PhotoItem>,
        stacks: Vec<PhotoStack>,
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
    SquareThumbsReady(Vec<(usize, Arc<RenderImage>)>),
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
    CullFrameReady {
        stack_id: usize,
        photo_idx: usize,
        img: Arc<RenderImage>,
        elapsed_ms: u128,
    },
    AiProgress {
        job_id: u64,
        progress: AiProgress,
    },
    EraseFinished {
        job_id: u64,
        photo_idx: usize,
        result: Result<AiRunOutcome, String>,
    },
    AiEditFinished {
        job_id: u64,
        photo_idx: usize,
        kind: AiEditKind,
        label: String,
        strength: f32,
        result: Result<(AiRunOutcome, Option<Arc<RgbaImage>>), String>,
    },
    SaveFinished {
        photo_idx: usize,
        saved_recipe: EditRecipe,
        result: Result<String, String>,
    },
    AdbDevicesReady(Vec<AdbDevice>),
    Toast(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionOverlayKey {
    pub photo_idx: usize,
    pub mask_version: u64,
    pub uv_q: [i32; 4],
    pub phys_w: u32,
    pub phys_h: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct ViewportCrop {
    pub left: f32,
    pub top: f32,
    pub w: f32,
    pub h: f32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub dpr: f32,
}

impl Default for ViewportCrop {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            w: 1.0,
            h: 1.0,
            u0: 0.0,
            v0: 0.0,
            u1: 1.0,
            v1: 1.0,
            dpr: 1.0,
        }
    }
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
    pub gallery_wheel: SmoothWheel,
    gallery_wheel_needs_sync: bool,
    gallery_frame_pending: bool,
    pub gallery_max_scroll: f64,
    pub loading_library: bool,
    pub loading_status: String,
    pub stream_loaded: usize,
    pub stream_total: usize,

    // Google Photos state
    pub gphotos_client: Option<Arc<GPhotosClient>>,
    pub gphotos_albums: Vec<GPhotosAlbum>,
    pub gphotos_covers: HashMap<String, Arc<RenderImage>>,
    pub current_gphotos_album_key: Option<String>,
    pub gphotos_connect_ms: u128,
    pub gphotos_connecting: bool,
    pub gphotos_error: Option<String>,
    pending_gphotos_auto: Option<StartupAction>,
    bench_out: Option<PathBuf>,

    // Gallery burst skimming (stack_id -> active frame index inside stack, ONLY via horizontal / Shift+scroll!)
    pub hovered_stack: Option<usize>,
    pub skim_frame: HashMap<usize, usize>,

    // Equal-size synchronized Burst Compare state
    pub active_stack_idx: usize,
    pub cull_mode: CullMode,
    pub cull_overlay: Option<CullOverlayState>,
    pub cull_pane_count: usize,
    pub cull_slots: Vec<usize>,
    pub cull_focused_slot: usize,
    pub cull_zoom: f32,
    pub cull_pan: (f32, f32),
    pub dragging_cull_pan: bool,
    pub cull_pan_last: (f32, f32),
    pub cull_full_imgs: HashMap<usize, Arc<RenderImage>>,
    cull_loading_ids: HashSet<usize>,
    pub full_cache: HashMap<usize, Arc<RgbaImage>>,
    full_cache_order: VecDeque<usize>,

    // Darkroom state
    pub darkroom_photo_idx: Option<usize>,
    pub darkroom_return_view: ViewMode,
    pub darkroom_tab: DarkroomTab,
    pub darkroom_hold_original: bool,
    pub darkroom_thumb_fallback: Option<Arc<RenderImage>>,
    pub darkroom_original: Option<Arc<RenderImage>>,
    pub darkroom_edited: Option<Arc<RenderImage>>,
    pub darkroom_fast_src: Option<Arc<RgbaImage>>,
    pub darkroom_stage_rect: (f32, f32, f32, f32),
    pub darkroom_hires_loaded: bool,
    pub darkroom_fade_start: Option<Instant>,
    pub darkroom_fade_alpha: f32,
    darkroom_fade_pending: bool,
    pub darkroom_generation: u64,
    darkroom_last_interactive: Option<Instant>,
    pub mask_silhouette: Option<Arc<RenderImage>>,
    pub mask_tool_active: bool,
    pub selection_mode: SelectionMode,
    pub selection_dragging: bool,
    pub selection_stroke: Vec<(f32, f32)>,
    pub selection_stroke_overlay: Option<Arc<RenderImage>>,
    pub selection_mask_version: u64,
    pub selection_mask_overlay: Option<Arc<RenderImage>>,
    pub selection_mask_overlay_key: Option<SelectionOverlayKey>,
    pub darkroom_viewport_crop: ViewportCrop,
    pub de_square_thumbs: HashMap<usize, Arc<RenderImage>>,
    pending_de_square: HashSet<usize>,
    pub show_mask_overlay: bool,
    pub color_pick_cursor: Option<(f32, f32)>,
    pub darkroom_zoom: f32,
    pub darkroom_pan: (f32, f32),
    pub dragging_pan: bool,
    pub pan_last_pos: (f32, f32),
    pub dragging_crop: Option<CropHandle>,
    pub crop_drag_start: (f32, f32),
    pub crop_drag_orig: [f32; 4],
    pub erase_menu_open: bool,
    pub erase_busy: bool,
    pub ai_busy: Option<AiEditKind>,
    pub ai_job_id: u64,
    pub ai_cancel: Option<AiCancelToken>,
    pub ai_progress: Option<AiProgress>,
    pub ai_active_label: String,
    pub ai_started_at: Option<Instant>,
    pub ai_anim_phase: f32,
    ai_anim_pending: bool,
    ai_frosted_base: Option<RgbaImage>,
    pub ai_shimmer_frame: Option<Arc<RenderImage>>,
    ai_shimmer_last_tick: Option<Instant>,
    pub ai_prompt_text: String,
    pub ai_prompt_focused: bool,
    pub ai_layer_cache: HashMap<PathBuf, Arc<RgbaImage>>,
    pub ai_layer_fast_cache: HashMap<PathBuf, Arc<RgbaImage>>,
    pub save_menu_open: bool,
    pub save_busy: bool,
    pub saved_recipes: HashMap<usize, EditRecipe>,
    pub split_compare: bool,
    pub split_pos: f32,
    pub dragging_split: bool,
    pub dragging_fader: Option<FaderKind>,
    pub panel_hidden: bool,

    // Popovers / Modals
    pub source_menu_open: bool,
    pub settings_open: bool,
    pub adb_devices: Vec<AdbDevice>,

    pub photo_undo: HashMap<usize, Vec<EditRecipe>>,
    pub photo_redo: HashMap<usize, Vec<EditRecipe>>,
    pub cull_undo: HashMap<usize, Vec<Vec<(usize, PhotoDecision)>>>,
    pub cull_redo: HashMap<usize, Vec<Vec<(usize, PhotoDecision)>>>,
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
            StartupAction::Default => (default_pictures_dir(), None),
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
            gallery_wheel: SmoothWheel::default(),
            gallery_wheel_needs_sync: true,
            gallery_frame_pending: false,
            gallery_max_scroll: 0.0,
            loading_library: false,
            loading_status: "Grouping bursts & inspecting photos…".into(),
            stream_loaded: 0,
            stream_total: 0,
            gphotos_client: None,
            gphotos_albums: Vec::new(),
            gphotos_covers: HashMap::new(),
            current_gphotos_album_key: None,
            gphotos_connect_ms: 0,
            gphotos_connecting: false,
            gphotos_error: None,
            pending_gphotos_auto,
            bench_out,
            hovered_stack: None,
            skim_frame: HashMap::new(),
            active_stack_idx: 0,
            cull_mode: CullMode::SideBySide,
            cull_overlay: None,
            cull_pane_count: 2,
            cull_slots: Vec::new(),
            cull_focused_slot: 0,
            cull_zoom: 1.0,
            cull_pan: (0.0, 0.0),
            dragging_cull_pan: false,
            cull_pan_last: (0.0, 0.0),
            cull_full_imgs: HashMap::new(),
            cull_loading_ids: HashSet::new(),
            full_cache: HashMap::new(),
            full_cache_order: VecDeque::new(),
            darkroom_photo_idx: None,
            darkroom_return_view: ViewMode::Gallery,
            darkroom_tab: DarkroomTab::Tone,
            darkroom_hold_original: false,
            darkroom_thumb_fallback: None,
            darkroom_original: None,
            darkroom_edited: None,
            darkroom_fast_src: None,
            darkroom_stage_rect: (360.0, 66.0, 900.0, 700.0),
            darkroom_hires_loaded: false,
            darkroom_fade_start: None,
            darkroom_fade_alpha: 1.0,
            darkroom_fade_pending: false,
            darkroom_generation: 0,
            darkroom_last_interactive: None,
            mask_silhouette: None,
            mask_tool_active: false,
            selection_mode: SelectionMode::Add,
            selection_dragging: false,
            selection_stroke: Vec::new(),
            selection_stroke_overlay: None,
            selection_mask_version: 0,
            selection_mask_overlay: None,
            selection_mask_overlay_key: None,
            darkroom_viewport_crop: ViewportCrop::default(),
            de_square_thumbs: HashMap::new(),
            pending_de_square: HashSet::new(),
            show_mask_overlay: true,
            color_pick_cursor: None,
            darkroom_zoom: 1.0,
            darkroom_pan: (0.0, 0.0),
            dragging_pan: false,
            pan_last_pos: (0.0, 0.0),
            dragging_crop: None,
            crop_drag_start: (0.0, 0.0),
            crop_drag_orig: [0.0, 0.0, 1.0, 1.0],
            erase_menu_open: false,
            erase_busy: false,
            ai_busy: None,
            ai_job_id: 0,
            ai_cancel: None,
            ai_progress: None,
            ai_active_label: String::new(),
            ai_started_at: None,
            ai_anim_phase: 0.0,
            ai_anim_pending: false,
            ai_frosted_base: None,
            ai_shimmer_frame: None,
            ai_shimmer_last_tick: None,
            ai_prompt_text: String::new(),
            ai_prompt_focused: false,
            ai_layer_cache: HashMap::new(),
            ai_layer_fast_cache: HashMap::new(),
            save_menu_open: false,
            save_busy: false,
            saved_recipes: HashMap::new(),
            split_compare: false,
            split_pos: 0.5,
            dragging_split: false,
            dragging_fader: None,
            panel_hidden: false,
            source_menu_open: false,
            settings_open: false,
            adb_devices: Vec::new(),
            photo_undo: HashMap::new(),
            photo_redo: HashMap::new(),
            cull_undo: HashMap::new(),
            cull_redo: HashMap::new(),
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
        self.current_gphotos_album_key = Some(album.media_key.clone());
        self.album_name = album.title.clone();
        self.view = ViewMode::Gallery;
        self.gallery_wheel.reset(0.0);
        self.gallery_scroll.set_offset(point(px(0.), px(0.)));
        let tx = self.tx.clone();
        let sim_thresh = self.config.similarity_threshold;
        let connect_ms = self.gphotos_connect_ms;
        std::thread::spawn(move || {
            spawn_gphotos_load(client, album, sim_thresh, connect_ms, tx);
        });
        cx.notify();
    }

    pub fn handle_gallery_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open || self.source_menu_open || self.save_menu_open {
            return;
        }
        let position = -f32::from(self.gallery_scroll.offset().y) as f64;
        let ScrollDelta::Lines(lines) = event.delta else {
            self.gallery_wheel.reset(position);
            self.gallery_wheel_needs_sync = true;
            return;
        };
        if lines.y == 0.0 || event.modifiers.control || event.modifiers.shift {
            return;
        }
        cx.stop_propagation();
        if self.gallery_wheel_needs_sync {
            self.gallery_wheel.reset(position);
            self.gallery_wheel_needs_sync = false;
        }
        self.gallery_wheel.push(
            -lines.y as f64 * 115.0,
            Instant::now(),
            self.gallery_max_scroll,
        );
        self.schedule_gallery_scroll(window, cx);
    }

    fn schedule_gallery_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gallery_wheel.active() || self.gallery_frame_pending {
            return;
        }
        self.gallery_frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.gallery_frame_pending = false;
            if !this.gallery_wheel.active() {
                return;
            }
            let pos = this.gallery_wheel.sample(Instant::now());
            let snapped = -window.pixel_snap(px(pos as f32));
            this.gallery_scroll.set_offset(point(px(0.), snapped));
            cx.notify();
            this.schedule_gallery_scroll(window, cx);
        });
    }

    pub fn skim_stack_by(&mut self, stack_idx: usize, delta: isize, cx: &mut Context<Self>) {
        let len = self.active_stack_photos(stack_idx).len();
        if len <= 1 {
            return;
        }
        self.ensure_stack_thumbs_loaded(stack_idx);
        let cur = self.skim_frame.get(&stack_idx).copied().unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.skim_frame.insert(stack_idx, next);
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
        self.current_gphotos_album_key = None;
        self.gallery_wheel.reset(0.0);
        self.gallery_scroll.set_offset(point(px(0.), px(0.)));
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
                BgEvent::StreamStacksUpdated {
                    folder,
                    display_name,
                    source_kind,
                    mut photos,
                    stacks,
                    thumbs,
                    loaded,
                    total,
                } => {
                    // Preserve any in-flight user Keep/Drop decisions and recipe edits by stable path
                    let prev_state: HashMap<PathBuf, (PhotoDecision, EditRecipe)> = self
                        .photos
                        .iter()
                        .map(|p| (p.path.clone(), (p.decision, p.recipe.clone())))
                        .collect();
                    for p in &mut photos {
                        if let Some((dec, rec)) = prev_state.get(&p.path) {
                            if *dec != PhotoDecision::Undecided {
                                p.decision = *dec;
                            }
                            if !rec.is_identity() {
                                p.recipe = rec.clone();
                            }
                        }
                    }
                    self.current_folder = Some(folder);
                    self.source_kind = source_kind;
                    self.album_name = display_name;
                    self.photos = photos;
                    self.stacks = stacks;
                    for (idx, img) in thumbs {
                        self.insert_thumb_bounded(idx, img);
                    }
                    self.stream_loaded = loaded;
                    self.stream_total = total;
                    self.loading_library = false;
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
                    self.saved_recipes.clear();
                    for (idx, p) in photos.iter().enumerate() {
                        self.saved_recipes.insert(idx, p.recipe.clone());
                    }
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
                    self.de_square_thumbs.clear();
                    self.pending_de_square.clear();
                    self.photo_undo.clear();
                    self.photo_redo.clear();
                    self.cull_undo.clear();
                    self.cull_redo.clear();
                    for (idx, img) in thumbs {
                        self.insert_thumb_bounded(idx, img);
                    }
                    self.full_cache.clear();
                    self.full_cache_order.clear();
                    self.cull_full_imgs.clear();
                    self.cull_loading_ids.clear();
                    self.skim_frame.clear();
                    self.active_stack_idx = 0;
                    self.loading_library = false;
                    self.stream_loaded = 0;
                    self.stream_total = 0;
                    self.album_seed_rgb = seed_rgb;
                    self.recompute_theme();

                    if self.view == ViewMode::Cull && !self.stacks.is_empty() {
                        self.open_cull_at_stack(0, cx);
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
                BgEvent::SquareThumbsReady(items) => {
                    for (idx, img) in items {
                        self.pending_de_square.remove(&idx);
                        self.de_square_thumbs.insert(idx, img);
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
                    self.full_cache.insert(photo_idx, rgba.clone());
                    if let Some(photo) = self.photos.get_mut(photo_idx)
                        && photo.issues.is_empty()
                    {
                        let rgb_thumb = image::DynamicImage::ImageRgba8((*rgba).clone())
                            .thumbnail(260, 260)
                            .to_rgb8();
                        let an = analyze_thumbnail(&rgb_thumb);
                        photo.sharpness = an.sharpness;
                        photo.issues = inspect_thumbnail(&rgb_thumb, an.sharpness);
                    }
                    if self.darkroom_photo_idx == Some(photo_idx) {
                        self.darkroom_fast_src = Some(make_fast_preview_src(&rgba));
                        self.darkroom_original = Some(preview_bgra.clone());
                        if !self.darkroom_hires_loaded {
                            self.darkroom_hires_loaded = true;
                            self.darkroom_fade_start = Some(Instant::now());
                            self.darkroom_fade_alpha = 0.0;
                        }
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
                BgEvent::CullFrameReady {
                    stack_id,
                    photo_idx,
                    img,
                    elapsed_ms,
                } => {
                    self.cull_loading_ids.remove(&photo_idx);
                    tracing::info!(stack_id, photo_idx, elapsed_ms, "Compare frame ready");
                    if self
                        .stacks
                        .get(self.active_stack_idx)
                        .is_some_and(|s| s.id == stack_id)
                    {
                        self.cull_full_imgs.insert(photo_idx, img);
                    }
                }
                BgEvent::AiProgress { job_id, progress } => {
                    if job_id == self.ai_job_id {
                        self.ai_progress = Some(progress);
                    }
                }
                BgEvent::EraseFinished {
                    job_id,
                    photo_idx,
                    result,
                } => {
                    if job_id != self.ai_job_id {
                        continue;
                    }
                    self.erase_busy = false;
                    self.ai_cancel = None;
                    self.ai_progress = None;
                    self.ai_started_at = None;
                    self.ai_frosted_base = None;
                    self.ai_shimmer_frame = None;
                    self.ai_shimmer_last_tick = None;
                    match result {
                        Ok(AiRunOutcome::Cancelled) => {
                            self.set_toast("Erase cancelled", cx);
                        }
                        Ok(AiRunOutcome::Completed {
                            path: erased_path,
                            from_cache,
                        }) => {
                            if let Some(photo) = self.photos.get_mut(photo_idx) {
                                photo.recipe.erased_override = Some(erased_path.clone());
                                photo.recipe.active_mask = None;
                            }
                            if let Some(folder) = &self.current_folder {
                                let _ = save_album_state(folder, &self.photos);
                            }
                            self.mask_silhouette = None;
                            self.selection_mask_version = self.selection_mask_version.wrapping_add(1);
                            self.selection_mask_overlay = None;
                            self.selection_mask_overlay_key = None;
                            self.mask_tool_active = false;
                            self.full_cache.remove(&photo_idx);
                            self.load_full_photo(photo_idx);
                            self.set_toast(
                                if from_cache {
                                    "Object erased (cached)"
                                } else {
                                    "Object erased"
                                },
                                cx,
                            );
                        }
                        Err(e) => {
                            self.set_toast(format!("Erase failed: {e}"), cx);
                        }
                    }
                }
                BgEvent::AiEditFinished {
                    job_id,
                    photo_idx,
                    kind,
                    label,
                    strength,
                    result,
                } => {
                    if job_id != self.ai_job_id {
                        continue;
                    }
                    self.ai_busy = None;
                    self.ai_cancel = None;
                    self.ai_progress = None;
                    self.ai_started_at = None;
                    self.ai_frosted_base = None;
                    self.ai_shimmer_frame = None;
                    self.ai_shimmer_last_tick = None;
                    match result {
                        Ok((AiRunOutcome::Cancelled, _)) => {
                            self.set_toast(format!("{label} cancelled"), cx);
                        }
                        Ok((
                            AiRunOutcome::Completed {
                                path: result_path,
                                from_cache,
                            },
                            Some(rgba),
                        )) => {
                            self.ai_layer_fast_cache
                                .insert(result_path.clone(), make_fast_preview_src(&rgba));
                            self.ai_layer_cache.insert(result_path.clone(), rgba);
                            if photo_idx < self.photos.len() {
                                self.push_recipe_undo(photo_idx);
                                self.photos[photo_idx].recipe.normalize_ai_layers();
                                let layer = AiEditLayer {
                                    kind,
                                    label: label.clone(),
                                    result_path,
                                    strength,
                                };
                                let layers = &mut self.photos[photo_idx].recipe.ai_layers;
                                if kind != AiEditKind::CustomPrompt
                                    && let Some(slot) = layers.iter_mut().find(|l| l.kind == kind)
                                {
                                    *slot = layer;
                                } else {
                                    layers.push(layer);
                                }
                                if let Some(folder) = &self.current_folder {
                                    let _ = save_album_state(folder, &self.photos);
                                }
                            }
                            self.show_mask_overlay = false;
                            if self.darkroom_photo_idx == Some(photo_idx) {
                                self.schedule_darkroom_render(cx);
                            }
                            self.set_toast(
                                if from_cache {
                                    format!("{label} (cached)")
                                } else {
                                    format!("{label} applied")
                                },
                                cx,
                            );
                        }
                        Ok((AiRunOutcome::Completed { .. }, None)) => {
                            self.set_toast(format!("{label} failed to decode result"), cx);
                        }
                        Err(e) => {
                            self.set_toast(format!("AI edit failed: {e}"), cx);
                        }
                    }
                }
                BgEvent::SaveFinished {
                    photo_idx,
                    saved_recipe,
                    result,
                } => {
                    self.save_busy = false;
                    match result {
                        Ok(msg) => {
                            self.saved_recipes.insert(photo_idx, saved_recipe);
                            self.set_toast(msg, cx);
                        }
                        Err(e) => self.set_toast(format!("Save failed: {e}"), cx),
                    }
                }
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

    pub fn active_stack_photos(&self, stack_idx: usize) -> Vec<usize> {
        self.stacks
            .get(stack_idx)
            .map(|s| {
                s.photo_indices
                    .iter()
                    .copied()
                    .filter(|&i| self.photos[i].decision != PhotoDecision::Dropped)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn is_active_burst(&self, stack_idx: usize) -> bool {
        self.active_stack_photos(stack_idx).len() > 1
    }

    pub fn filtered_stack_indices(&self) -> Vec<usize> {
        (0..self.stacks.len())
            .filter(|&s_idx| {
                let active = self.active_stack_photos(s_idx);
                if active.is_empty() {
                    return false;
                }
                match self.filter {
                    GalleryFilter::All => true,
                    GalleryFilter::Stacks => active.len() > 1,
                    GalleryFilter::Issues => active.iter().any(|&i| !self.photos[i].issues.is_empty()),
                    GalleryFilter::Kept => active
                        .iter()
                        .any(|&i| self.photos[i].decision == PhotoDecision::Kept),
                }
            })
            .collect()
    }

    pub fn count_issues(&self) -> usize {
        (0..self.stacks.len())
            .filter(|&s_idx| {
                self.active_stack_photos(s_idx)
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
        let active = self.active_stack_photos(stack_idx);
        let missing: Vec<(usize, PathBuf)> = active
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
        (0..self.stacks.len())
            .find(|&i| self.is_active_burst(i))
            .unwrap_or(0)
    }

    pub fn open_cull_at_stack(&mut self, stack_idx: usize, cx: &mut Context<Self>) {
        if self.stacks.is_empty() {
            return;
        }
        let s_idx = stack_idx.min(self.stacks.len() - 1);
        let active = self.active_stack_photos(s_idx);
        if active.is_empty() {
            self.view = ViewMode::Gallery;
            cx.notify();
            return;
        }
        if active.len() == 1 {
            self.open_darkroom_with_return(active[0], ViewMode::Gallery, cx);
            return;
        }

        self.active_stack_idx = s_idx;
        self.ensure_stack_thumbs_loaded(s_idx);
        self.cull_full_imgs.clear();
        self.cull_loading_ids.clear();
        self.cull_zoom = 1.0;
        self.cull_pan = (0.0, 0.0);
        self.dragging_cull_pan = false;
        self.cull_pane_count = if active.len() >= 3 { 3 } else { 2 };
        self.cull_slots = active.iter().take(self.cull_pane_count).copied().collect();
        self.cull_focused_slot = 0;
        self.cull_overlay = CullOverlayState::from_indices(&active);
        self.view = ViewMode::Cull;
        self.ensure_cull_slots_hires();
        cx.notify();
    }

    pub fn set_cull_pane_count(&mut self, count: usize, cx: &mut Context<Self>) {
        let active = self.active_stack_photos(self.active_stack_idx);
        if active.len() <= 1 {
            self.sync_cull_after_decision(cx);
            return;
        }
        self.cull_mode = CullMode::SideBySide;
        let max_panes = active.len().clamp(2, 3);
        let target = count.clamp(2, max_panes);
        self.cull_pane_count = target;
        self.cull_slots.retain(|id| active.contains(id));
        while self.cull_slots.len() > target {
            self.cull_slots.pop();
        }
        for &pid in &active {
            if self.cull_slots.len() >= target {
                break;
            }
            if !self.cull_slots.contains(&pid) {
                self.cull_slots.push(pid);
            }
        }
        self.cull_focused_slot = self.cull_focused_slot.min(self.cull_slots.len().saturating_sub(1));
        self.ensure_cull_slots_hires();
        cx.notify();
    }

    pub fn set_cull_overlay_mode(&mut self, cx: &mut Context<Self>) {
        let active = self.active_stack_photos(self.active_stack_idx);
        if active.len() <= 1 {
            self.sync_cull_after_decision(cx);
            return;
        }
        self.cull_mode = CullMode::Overlay;
        let needs_reset = self.cull_overlay.as_ref().is_none_or(|o| {
            !active.contains(&o.champ)
                || o.challenger.is_some_and(|c| !active.contains(&c))
        });
        if needs_reset {
            self.cull_overlay = CullOverlayState::from_indices(&active);
        }
        self.ensure_cull_slots_hires();
        cx.notify();
    }

    pub fn overlay_pick(&mut self, pick_challenger: bool, cx: &mut Context<Self>) {
        let Some(ov) = self.cull_overlay.as_mut() else {
            return;
        };
        if ov.pick(pick_challenger) {
            self.ensure_cull_slots_hires();
            cx.notify();
        }
    }

    pub fn overlay_restart(&mut self, cx: &mut Context<Self>) {
        let active = self.active_stack_photos(self.active_stack_idx);
        if active.len() > 1 {
            self.cull_overlay = CullOverlayState::from_indices(&active);
            self.ensure_cull_slots_hires();
            cx.notify();
        }
    }

    pub fn ensure_de_square_thumbs(&mut self, indices: &[usize]) {
        let missing: Vec<(usize, PathBuf)> = indices
            .iter()
            .copied()
            .filter(|i| !self.de_square_thumbs.contains_key(i) && !self.pending_de_square.contains(i))
            .filter_map(|i| self.photos.get(i).map(|p| (i, p.path.clone())))
            .collect();
        if missing.is_empty() {
            return;
        }
        for &(i, _) in &missing {
            self.pending_de_square.insert(i);
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use rayon::prelude::*;
            let loaded: Vec<(usize, Arc<RenderImage>)> = missing
                .par_iter()
                .filter_map(|(idx, path)| {
                    let img = image::open(path).ok()?;
                    let sq = img
                        .resize_to_fill(188, 188, image::imageops::FilterType::Triangle)
                        .to_rgba8();
                    Some((*idx, rgba_image_to_render_image(sq)))
                })
                .collect();
            if !loaded.is_empty() {
                let _ = tx.send(BgEvent::SquareThumbsReady(loaded));
            }
        });
    }

    pub fn overlay_keep_winner_only(&mut self, cx: &mut Context<Self>) {
        let Some(winner) = self.cull_overlay.as_ref().map(|o| o.champ) else {
            return;
        };
        let active = self.active_stack_photos(self.active_stack_idx);
        let mut changes = Vec::new();
        for &pid in &active {
            if let Some(p) = self.photos.get_mut(pid) {
                let prev = p.decision;
                let target = if pid == winner {
                    PhotoDecision::Kept
                } else {
                    PhotoDecision::Undecided
                };
                if prev != target {
                    p.decision = target;
                    changes.push((pid, prev));
                }
            }
        }
        self.push_cull_undo(self.active_stack_idx, changes);
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.open_darkroom(winner, cx);
        self.set_toast("Marked winner as best", cx);
    }

    pub fn overlay_drop_losers(&mut self, cx: &mut Context<Self>) {
        let Some(winner) = self.cull_overlay.as_ref().map(|o| o.champ) else {
            return;
        };
        let active = self.active_stack_photos(self.active_stack_idx);
        let mut dropped = 0usize;
        let mut changes = Vec::new();
        for &pid in &active {
            if let Some(p) = self.photos.get_mut(pid) {
                let prev = p.decision;
                let target = if pid == winner {
                    PhotoDecision::Kept
                } else {
                    dropped += 1;
                    PhotoDecision::Dropped
                };
                if prev != target {
                    p.decision = target;
                    changes.push((pid, prev));
                }
            }
        }
        self.push_cull_undo(self.active_stack_idx, changes);
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.open_darkroom_with_return(winner, ViewMode::Gallery, cx);
        self.set_toast(format!("Kept winner, dropped {dropped} duplicates"), cx);
    }

    /// Splits a burst into separate standalone photos (either all active frames or only Kept frames).
    pub fn unstack_current_burst(&mut self, keep_only_marked: bool, cx: &mut Context<Self>) {
        let s_idx = self.active_stack_idx;
        let active = self.active_stack_photos(s_idx);
        if active.len() <= 1 {
            return;
        }
        let kept: Vec<usize> = active
            .iter()
            .copied()
            .filter(|&id| self.photos[id].decision == PhotoDecision::Kept)
            .collect();
        let to_keep = if keep_only_marked && kept.len() >= 2 {
            kept
        } else {
            active.clone()
        };
        let mut changes = Vec::new();
        for &pid in &active {
            let target = if to_keep.contains(&pid) {
                PhotoDecision::Kept
            } else {
                PhotoDecision::Dropped
            };
            if let Some(p) = self.photos.get_mut(pid)
                && p.decision != target
            {
                let prev = p.decision;
                p.decision = target;
                changes.push((pid, prev));
            }
        }
        self.push_cull_undo(s_idx, changes);

        if let Some(folder) = &self.current_folder {
            let _ = mark_photos_unstacked(folder, &self.photos, &to_keep);
            let _ = save_album_state(folder, &self.photos);
        }

        if s_idx < self.stacks.len() {
            let kept_count = to_keep.len();
            let mut replacement: Vec<PhotoStack> = to_keep
                .iter()
                .map(|&pid| PhotoStack {
                    id: 0,
                    photo_indices: vec![pid],
                    best_idx: pid,
                })
                .collect();
            let tail = self.stacks.split_off(s_idx + 1);
            self.stacks.pop();
            self.stacks.append(&mut replacement);
            self.stacks.extend(tail);
            for (new_id, st) in self.stacks.iter_mut().enumerate() {
                st.id = new_id;
                for &pid in &st.photo_indices {
                    if let Some(ph) = self.photos.get_mut(pid) {
                        ph.stack_id = new_id;
                    }
                }
            }
            self.skim_frame.clear();
            self.cull_undo.clear();
            self.cull_redo.clear();
            self.view = ViewMode::Gallery;
            self.set_toast(format!("Kept {kept_count} separate photos"), cx);
            cx.notify();
        }
    }

    pub fn overlay_keep_both(&mut self, cx: &mut Context<Self>) {
        let Some(ov) = self.cull_overlay.as_mut() else {
            return;
        };
        let a = ov.champ;
        let Some(b) = ov.challenger else {
            return;
        };
        if let Some(p) = self.photos.get_mut(a) {
            p.decision = PhotoDecision::Kept;
        }
        if let Some(p) = self.photos.get_mut(b) {
            p.decision = PhotoDecision::Kept;
        }
        if let Some(folder) = &self.current_folder {
            let _ = mark_photos_unstacked(folder, &self.photos, &[a, b]);
            let _ = save_album_state(folder, &self.photos);
        }
        if ov.queue.is_empty() {
            self.unstack_current_burst(true, cx);
        } else {
            ov.challenger = ov.queue.pop_front();
            ov.show_challenger = false;
            self.ensure_cull_slots_hires();
            self.set_toast("Marked both to keep", cx);
            cx.notify();
        }
    }

    pub fn select_cull_filmstrip_photo(&mut self, photo_idx: usize, cx: &mut Context<Self>) {
        if self.cull_mode == CullMode::Overlay {
            if let Some(ov) = self.cull_overlay.as_mut()
                && photo_idx != ov.champ
            {
                if let Some(cur_b) = ov.challenger
                    && cur_b != photo_idx
                {
                    ov.queue.push_front(cur_b);
                }
                ov.queue.retain(|&id| id != photo_idx);
                ov.losers.retain(|&id| id != photo_idx);
                ov.challenger = Some(photo_idx);
                ov.show_challenger = true;
                self.ensure_cull_slots_hires();
            }
            cx.notify();
            return;
        }
        if let Some(pos) = self.cull_slots.iter().position(|&id| id == photo_idx) {
            self.cull_focused_slot = pos;
        } else if !self.cull_slots.is_empty() {
            let slot = self.cull_focused_slot.min(self.cull_slots.len() - 1);
            self.cull_slots[slot] = photo_idx;
            self.ensure_cull_slots_hires();
        }
        cx.notify();
    }

    pub fn adjust_cull_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let next = (self.cull_zoom * factor).clamp(1.0, 6.0);
        self.cull_zoom = if next < 1.03 { 1.0 } else { (next * 20.0).round() / 20.0 };
        if self.cull_zoom <= 1.01 {
            self.cull_pan = (0.0, 0.0);
        }
        cx.notify();
    }

    pub fn reset_cull_view(&mut self, cx: &mut Context<Self>) {
        self.cull_zoom = 1.0;
        self.cull_pan = (0.0, 0.0);
        cx.notify();
    }

    pub fn pan_cull_by(&mut self, dx: f32, dy: f32, max_x: f32, max_y: f32, cx: &mut Context<Self>) {
        if self.cull_zoom <= 1.01 {
            self.cull_pan = (0.0, 0.0);
            return;
        }
        self.cull_pan = (
            (self.cull_pan.0 + dx).clamp(-max_x.max(0.0), max_x.max(0.0)),
            (self.cull_pan.1 + dy).clamp(-max_y.max(0.0), max_y.max(0.0)),
        );
        cx.notify();
    }

    /// Computes the dynamic top-right Cull quick action label & target keep set based on active frames.
    /// Returns `None` when every active frame in the burst already has a decision.
    pub fn cull_quick_action(&self) -> Option<(String, Vec<usize>)> {
        let stack = self.stacks.get(self.active_stack_idx)?;
        let active = self.active_stack_photos(self.active_stack_idx);
        if active.len() <= 1 {
            return None;
        }
        let kept: Vec<usize> = active
            .iter()
            .copied()
            .filter(|&id| self.photos[id].decision == PhotoDecision::Kept)
            .collect();
        let undecided_n = active
            .iter()
            .filter(|&&id| self.photos[id].decision == PhotoDecision::Undecided)
            .count();
        if undecided_n == 0 {
            return None;
        }
        if !kept.is_empty() {
            let label = if kept.len() == 1 {
                let id = kept[0];
                let rank = active
                    .iter()
                    .position(|&p| p == id)
                    .map(|p| p + 1)
                    .unwrap_or(1);
                let star = if id == stack.best_idx { "★ " } else { "" };
                format!("Keep {star}{rank} only")
            } else {
                format!("Drop {undecided_n} others")
            };
            return Some((label, kept));
        }

        let target = self
            .cull_focused_photo_idx()
            .filter(|id| active.contains(id))
            .or_else(|| active.first().copied())?;
        let rank = active
            .iter()
            .position(|&p| p == target)
            .map(|p| p + 1)
            .unwrap_or(1);
        let star = if target == stack.best_idx { "★ " } else { "" };
        Some((format!("Keep {star}{rank} only"), vec![target]))
    }

    pub fn run_cull_quick_action(&mut self, cx: &mut Context<Self>) {
        let Some((label, keep_ids)) = self.cull_quick_action() else {
            return;
        };
        let active = self.active_stack_photos(self.active_stack_idx);
        let mut changes = Vec::new();
        for &pid in &active {
            if let Some(p) = self.photos.get_mut(pid) {
                let prev = p.decision;
                let target = if keep_ids.contains(&pid) {
                    PhotoDecision::Kept
                } else {
                    PhotoDecision::Dropped
                };
                if prev != target {
                    p.decision = target;
                    changes.push((pid, prev));
                }
            }
        }
        self.push_cull_undo(self.active_stack_idx, changes);
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.sync_cull_after_decision(cx);
        self.set_toast(label, cx);
    }

    /// Keeps Cull slots free of dropped photos and immediately switches to single-photo Darkroom
    /// when dropping leaves only one surviving photo in the burst.
    fn sync_cull_after_decision(&mut self, cx: &mut Context<Self>) {
        if self.view != ViewMode::Cull {
            return;
        }
        let active = self.active_stack_photos(self.active_stack_idx);
        if active.is_empty() {
            let next_burst = (0..self.stacks.len()).find(|&i| self.is_active_burst(i));
            if let Some(next_idx) = next_burst {
                self.open_cull_at_stack(next_idx, cx);
            } else {
                self.view = ViewMode::Gallery;
                cx.notify();
            }
            return;
        }
        if active.len() == 1 {
            let survivor = active[0];
            if self.photos[survivor].decision == PhotoDecision::Undecided {
                self.photos[survivor].decision = PhotoDecision::Kept;
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
            }
            self.open_darkroom_with_return(survivor, ViewMode::Gallery, cx);
            return;
        }
        let target = self.cull_pane_count.clamp(2, 3).min(active.len());
        self.cull_pane_count = target;
        self.cull_slots.retain(|id| active.contains(id));
        while self.cull_slots.len() > target {
            self.cull_slots.pop();
        }
        for &pid in &active {
            if self.cull_slots.len() >= target {
                break;
            }
            if !self.cull_slots.contains(&pid) {
                self.cull_slots.push(pid);
            }
        }
        self.cull_focused_slot = self
            .cull_focused_slot
            .min(self.cull_slots.len().saturating_sub(1));
        if self.cull_overlay.as_ref().is_some_and(|o| {
            !active.contains(&o.champ) || o.challenger.is_some_and(|c| !active.contains(&c))
        }) {
            self.cull_overlay = CullOverlayState::from_indices(&active);
        }
        self.ensure_cull_slots_hires();
        cx.notify();
    }

    fn ensure_cull_slots_hires(&mut self) {
        let Some(stack) = self.stacks.get(self.active_stack_idx) else {
            return;
        };
        let stack_id = stack.id;
        let mut wanted: Vec<usize> = self.cull_slots.clone();
        if let Some(ov) = &self.cull_overlay {
            if !wanted.contains(&ov.champ) {
                wanted.push(ov.champ);
            }
            if let Some(b) = ov.challenger
                && !wanted.contains(&b)
            {
                wanted.push(b);
            }
            if let Some(&next) = ov.queue.front()
                && !wanted.contains(&next)
            {
                wanted.push(next);
            }
        }
        let to_load: Vec<(usize, PhotoItem)> = wanted
            .into_iter()
            .filter(|id| !self.cull_full_imgs.contains_key(id) && !self.cull_loading_ids.contains(id))
            .filter_map(|id| self.photos.get(id).cloned().map(|p| (id, p)))
            .collect();
        if to_load.is_empty() {
            return;
        }
        for &(id, _) in &to_load {
            self.cull_loading_ids.insert(id);
        }
        let gp_client = self.gphotos_client.clone();
        let album_dir = self.current_folder.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use rayon::prelude::*;
            to_load.par_iter().for_each(|(photo_idx, photo)| {
                let t0 = Instant::now();
                let path = if let (Some(client), Some(dir)) = (&gp_client, &album_dir) {
                    client.ensure_full_res(dir, photo, 1800)
                } else {
                    photo.path.clone()
                };
                if let Ok(dyn_img) = image::open(&path) {
                    let rgba = dyn_img.to_rgba8();
                    let resized = if rgba.width() > 1600 || rgba.height() > 1600 {
                        let s = 1600.0 / rgba.width().max(rgba.height()) as f32;
                        image::imageops::resize(
                            &rgba,
                            (rgba.width() as f32 * s) as u32,
                            (rgba.height() as f32 * s) as u32,
                            image::imageops::FilterType::Triangle,
                        )
                    } else {
                        rgba
                    };
                    let _ = tx.send(BgEvent::CullFrameReady {
                        stack_id,
                        photo_idx: *photo_idx,
                        img: rgba_image_to_render_image(resized),
                        elapsed_ms: t0.elapsed().as_millis(),
                    });
                }
            });
        });
    }

    pub fn is_ai_busy(&self) -> bool {
        self.ai_busy.is_some() || self.erase_busy
    }

    pub fn open_darkroom(&mut self, photo_idx: usize, cx: &mut Context<Self>) {
        let return_view = if self.view == ViewMode::Cull {
            ViewMode::Cull
        } else {
            ViewMode::Gallery
        };
        self.open_darkroom_with_return(photo_idx, return_view, cx);
    }

    pub fn open_darkroom_with_return(
        &mut self,
        photo_idx: usize,
        return_view: ViewMode,
        cx: &mut Context<Self>,
    ) {
        if photo_idx >= self.photos.len() {
            return;
        }
        self.darkroom_return_view = return_view;
        if self.is_ai_busy() {
            self.cancel_active_ai(cx);
        }
        self.photos[photo_idx].recipe.normalize_ai_layers();
        let valid_layers: Vec<AiEditLayer> = self.photos[photo_idx]
            .recipe
            .ai_layers
            .iter()
            .filter(|layer| layer.result_path.is_file())
            .cloned()
            .collect();
        for layer in &valid_layers {
            if !self.ai_layer_cache.contains_key(&layer.result_path)
                && let Ok(img) = image::open(&layer.result_path)
            {
                let rgba = Arc::new(img.to_rgba8());
                self.ai_layer_fast_cache
                    .insert(layer.result_path.clone(), make_fast_preview_src(&rgba));
                self.ai_layer_cache.insert(layer.result_path.clone(), rgba);
            } else if let Some(cached) = self.ai_layer_cache.get(&layer.result_path) {
                self.ai_layer_fast_cache
                    .entry(layer.result_path.clone())
                    .or_insert_with(|| make_fast_preview_src(cached));
            }
        }
        self.photos[photo_idx].recipe.ai_layers = valid_layers;
        self.darkroom_photo_idx = Some(photo_idx);
        self.view = ViewMode::Darkroom;
        self.split_compare = false;
        self.darkroom_hold_original = false;
        self.erase_menu_open = false;
        self.save_menu_open = false;
        self.darkroom_zoom = 1.0;
        self.darkroom_pan = (0.0, 0.0);
        self.dragging_pan = false;
        self.mask_tool_active = false;
        self.selection_mode = SelectionMode::Add;
        self.selection_dragging = false;
        self.selection_stroke.clear();
        self.color_pick_cursor = None;
        let thumb = self.thumbs.get(&photo_idx).cloned();
        self.darkroom_thumb_fallback = thumb.clone();
        self.darkroom_original = thumb.clone();
        self.darkroom_edited = thumb;
        self.darkroom_hires_loaded = self.full_cache.contains_key(&photo_idx);
        self.darkroom_fade_start = None;
        self.darkroom_fade_alpha = if self.darkroom_hires_loaded { 1.0 } else { 0.0 };
        self.rebuild_mask_silhouette();
        if let Some(cached_rgba) = self.full_cache.get(&photo_idx).cloned() {
            self.darkroom_fast_src = Some(make_fast_preview_src(&cached_rgba));
            let preview = rgba_image_to_render_image((*cached_rgba).clone());
            self.darkroom_original = Some(preview);
            self.schedule_darkroom_render(cx);
        } else {
            self.darkroom_fast_src = None;
            self.load_full_photo(photo_idx);
        }
        cx.notify();
    }

    pub fn tick_darkroom_fade(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            let start = *self.ai_started_at.get_or_insert_with(Instant::now);
            let now = Instant::now();
            self.ai_anim_phase = start.elapsed().as_secs_f32();
            let should_render = self
                .ai_shimmer_last_tick
                .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(30));
            if should_render && let Some(base) = &self.ai_frosted_base {
                let bgra = render_gemini_shimmer_bgra(base, self.ai_anim_phase);
                self.ai_shimmer_frame = Some(bgra_image_to_render_image(bgra));
                self.ai_shimmer_last_tick = Some(now);
            }
            if !self.ai_anim_pending {
                self.ai_anim_pending = true;
                cx.on_next_frame(window, |this, _, cx| {
                    this.ai_anim_pending = false;
                    if this.is_ai_busy() {
                        cx.notify();
                    }
                });
            }
        }
        let Some(start) = self.darkroom_fade_start else {
            return;
        };
        let t = (start.elapsed().as_secs_f32() / 0.16).clamp(0.0, 1.0);
        // Smooth cubic ease-out
        self.darkroom_fade_alpha = 1.0 - (1.0 - t).powi(3);
        if t >= 1.0 {
            self.darkroom_fade_start = None;
            self.darkroom_fade_alpha = 1.0;
            return;
        }
        if !self.darkroom_fade_pending {
            self.darkroom_fade_pending = true;
            cx.on_next_frame(window, |this, _, cx| {
                this.darkroom_fade_pending = false;
                cx.notify();
            });
        }
    }

    pub fn has_unsaved_changes(&self, photo_idx: usize) -> bool {
        let Some(photo) = self.photos.get(photo_idx) else {
            return false;
        };
        match self.saved_recipes.get(&photo_idx) {
            Some(saved) => saved != &photo.recipe,
            None => !photo.recipe.is_identity(),
        }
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

    pub fn set_darkroom_tab(&mut self, tab: DarkroomTab, cx: &mut Context<Self>) {
        let prev = self.darkroom_tab;
        self.darkroom_tab = tab;
        self.color_pick_cursor = None;
        self.dragging_crop = None;
        if (prev == DarkroomTab::CropDoc) != (tab == DarkroomTab::CropDoc) {
            self.schedule_darkroom_render(cx);
        } else {
            cx.notify();
        }
    }

    pub fn render_darkroom_interactive_now(&mut self, cx: &mut Context<Self>) {
        // Coalesce high-frequency mouse_move events (~45 FPS cap) so dragging sliders never stalls the UI thread
        let now = Instant::now();
        if let Some(last) = self.darkroom_last_interactive
            && now.duration_since(last) < Duration::from_millis(22)
        {
            cx.notify();
            return;
        }
        self.darkroom_last_interactive = Some(now);
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let mut recipe = self.photos[photo_idx].recipe.clone();
        recipe.normalize_ai_layers();
        if self.darkroom_tab == DarkroomTab::CropDoc {
            recipe.crop_doc.crop_rect = [0.0, 0.0, 1.0, 1.0];
        }
        if recipe.double_exp.overlay_path.is_some() {
            self.schedule_darkroom_render(cx);
            return;
        }
        let heavy_pass = recipe.tone.denoise > 0.5
            || recipe.crop_doc.doc_scan != DocScanMode::Off
            || recipe.crop_doc.rotation_deg.abs() >= 0.05;
        let Some(src) = (if heavy_pass {
            self.darkroom_fast_src
                .as_ref()
                .or_else(|| self.full_cache.get(&photo_idx))
                .cloned()
        } else {
            self.full_cache
                .get(&photo_idx)
                .or(self.darkroom_fast_src.as_ref())
                .cloned()
        }) else {
            return;
        };
        let mut ai_imgs = HashMap::new();
        for layer in recipe.active_ai_layers() {
            let chosen = if heavy_pass {
                self.ai_layer_fast_cache
                    .get(&layer.result_path)
                    .or_else(|| self.ai_layer_cache.get(&layer.result_path))
            } else {
                self.ai_layer_cache
                    .get(&layer.result_path)
                    .or_else(|| self.ai_layer_fast_cache.get(&layer.result_path))
            };
            if let Some(im) = chosen {
                ai_imgs.insert(layer.result_path.clone(), im.clone());
            }
        }
        self.darkroom_generation = self.darkroom_generation.wrapping_add(1);
        let edited = render_edited(&src, &recipe, None, &ai_imgs, None);
        self.darkroom_edited = Some(rgba_image_to_render_image(edited));
        cx.notify();
    }

    pub fn schedule_darkroom_render(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };
        let mut recipe = self.photos[photo_idx].recipe.clone();
        recipe.normalize_ai_layers();
        if self.darkroom_tab == DarkroomTab::CropDoc {
            recipe.crop_doc.crop_rect = [0.0, 0.0, 1.0, 1.0];
        }
        let mut ai_cached = HashMap::new();
        let mut missing_paths = Vec::new();
        for layer in recipe.active_ai_layers() {
            if let Some(img) = self.ai_layer_cache.get(&layer.result_path) {
                ai_cached.insert(layer.result_path.clone(), img.clone());
            } else {
                missing_paths.push(layer.result_path.clone());
            }
        }
        self.darkroom_generation = self.darkroom_generation.wrapping_add(1);
        let generation = self.darkroom_generation;
        let overlay_path = recipe.double_exp.overlay_path.clone();
        let tx = self.tx.clone();

        std::thread::spawn(move || {
            let overlay = overlay_path
                .and_then(|p| image::open(p).ok())
                .map(|i| i.to_rgba8());
            for p in missing_paths {
                if let Ok(img) = image::open(&p) {
                    ai_cached.insert(p, Arc::new(img.to_rgba8()));
                }
            }
            let edited = render_edited(&src, &recipe, overlay.as_ref(), &ai_cached, None);
            let preview = rgba_image_to_render_image(edited);
            let _ = tx.send(BgEvent::EditedPreviewReady {
                photo_idx,
                generation,
                preview_bgra: preview,
            });
        });
        cx.notify();
    }

    pub fn cull_focused_photo_idx(&self) -> Option<usize> {
        self.cull_slots
            .get(self.cull_focused_slot)
            .or_else(|| self.cull_slots.first())
            .copied()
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
        let stack_idx = self
            .stacks
            .iter()
            .position(|s| s.photo_indices.contains(&photo_idx))
            .unwrap_or(self.active_stack_idx);
        self.push_cull_undo(stack_idx, vec![(photo_idx, prev)]);
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        if self.view == ViewMode::Cull && self.photos[photo_idx].decision == PhotoDecision::Dropped {
            self.sync_cull_after_decision(cx);
            return;
        }
        cx.notify();
    }

    pub fn step_cull_stack(&mut self, delta: isize, cx: &mut Context<Self>) {
        let burst_indices: Vec<usize> = (0..self.stacks.len())
            .filter(|&i| self.is_active_burst(i))
            .collect();
        if burst_indices.is_empty() {
            self.view = ViewMode::Gallery;
            cx.notify();
            return;
        }
        let cur_pos = burst_indices
            .iter()
            .position(|&i| i == self.active_stack_idx)
            .unwrap_or(0) as isize;
        let next_pos = (cur_pos + delta).rem_euclid(burst_indices.len() as isize) as usize;
        self.open_cull_at_stack(burst_indices[next_pos], cx);
    }

    pub fn apply_cull_moves(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.current_folder.clone() else {
            return;
        };
        let dropped_count = self.count_dropped();
        if dropped_count == 0 {
            self.set_toast("No dropped photos to move", cx);
            return;
        }
        if self.source_kind == SourceKind::GooglePhotos {
            let dropped_keys: HashSet<String> = self
                .photos
                .iter()
                .filter(|p| p.decision == PhotoDecision::Dropped)
                .filter_map(|p| {
                    p.path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(ToString::to_string)
                })
                .collect();
            for p in self.photos.iter().filter(|p| p.decision == PhotoDecision::Dropped) {
                let _ = std::fs::remove_file(&p.path);
                if let Some(key) = p.path.file_stem().and_then(|s| s.to_str()) {
                    let _ = std::fs::remove_file(folder.join("full").join(format!("{key}.jpg")));
                    let _ = std::fs::remove_file(folder.join("orig").join(format!("{key}.jpg")));
                }
            }
            if let Some(mut cache) = atelje_core::load_album_cache(&folder) {
                cache.items.retain(|it| !dropped_keys.contains(&it.media_key));
                atelje_core::save_album_cache(&folder, &cache);
            }
            let _ = save_album_state(&folder, &self.photos);
            self.prune_dropped_photos_in_memory(cx);
            self.set_toast(format!("Removed {dropped_count} dropped photos from album"), cx);
            return;
        }
        match apply_cull_to_trash(&folder, &self.photos) {
            Ok(0) => self.set_toast("No dropped photos to move", cx),
            Ok(n) => {
                self.prune_dropped_photos_in_memory(cx);
                let _ = save_album_state(&folder, &self.photos);
                self.set_toast(format!("Moved {n} dropped photos to .atelje-trash"), cx);
            }
            Err(e) => self.set_toast(format!("Apply cull failed: {e}"), cx),
        }
    }

    fn prune_dropped_photos_in_memory(&mut self, cx: &mut Context<Self>) {
        let mut old_to_new: Vec<Option<usize>> = vec![None; self.photos.len()];
        let mut new_photos = Vec::with_capacity(self.photos.len());
        for (old_idx, mut photo) in self.photos.drain(..).enumerate() {
            if photo.decision == PhotoDecision::Dropped {
                continue;
            }
            let new_idx = new_photos.len();
            photo.id = new_idx;
            old_to_new[old_idx] = Some(new_idx);
            new_photos.push(photo);
        }
        self.photos = new_photos;

        let mut stack_old_to_new: Vec<Option<usize>> = vec![None; self.stacks.len()];
        let mut new_stacks = Vec::with_capacity(self.stacks.len());
        for (old_s, stack) in self.stacks.drain(..).enumerate() {
            let mapped: Vec<usize> = stack
                .photo_indices
                .into_iter()
                .filter_map(|i| old_to_new.get(i).copied().flatten())
                .collect();
            if mapped.is_empty() {
                continue;
            }
            let best_idx = old_to_new
                .get(stack.best_idx)
                .copied()
                .flatten()
                .unwrap_or(mapped[0]);
            let new_s = new_stacks.len();
            stack_old_to_new[old_s] = Some(new_s);
            new_stacks.push(PhotoStack {
                id: new_s,
                photo_indices: mapped,
                best_idx,
            });
        }
        self.stacks = new_stacks;

        let old_thumbs = std::mem::take(&mut self.thumbs);
        for (old_i, im) in old_thumbs {
            if let Some(new_i) = old_to_new.get(old_i).copied().flatten() {
                self.thumbs.insert(new_i, im);
            }
        }
        let old_order = std::mem::take(&mut self.thumbs_order);
        for old_i in old_order {
            if let Some(new_i) = old_to_new.get(old_i).copied().flatten() {
                self.thumbs_order.push_back(new_i);
            }
        }
        self.pending_thumb_decodes = self
            .pending_thumb_decodes
            .iter()
            .filter_map(|&i| old_to_new.get(i).copied().flatten())
            .collect();
        let old_full = std::mem::take(&mut self.full_cache);
        for (old_i, im) in old_full {
            if let Some(new_i) = old_to_new.get(old_i).copied().flatten() {
                self.full_cache.insert(new_i, im);
            }
        }
        let old_cull_imgs = std::mem::take(&mut self.cull_full_imgs);
        for (old_i, im) in old_cull_imgs {
            if let Some(new_i) = old_to_new.get(old_i).copied().flatten() {
                self.cull_full_imgs.insert(new_i, im);
            }
        }
        self.cull_loading_ids = self
            .cull_loading_ids
            .iter()
            .filter_map(|&i| old_to_new.get(i).copied().flatten())
            .collect();
        self.cull_slots = self
            .cull_slots
            .iter()
            .filter_map(|&i| old_to_new.get(i).copied().flatten())
            .collect();
        self.skim_frame.clear();
        self.hovered_stack = None;
        self.de_square_thumbs.clear();
        self.pending_de_square.clear();
        self.photo_undo.clear();
        self.photo_redo.clear();
        self.cull_undo.clear();
        self.cull_redo.clear();

        self.active_stack_idx = stack_old_to_new
            .get(self.active_stack_idx)
            .copied()
            .flatten()
            .unwrap_or(0);
        self.darkroom_photo_idx = self
            .darkroom_photo_idx
            .and_then(|i| old_to_new.get(i).copied().flatten());
        self.cull_overlay = self
            .stacks
            .get(self.active_stack_idx)
            .and_then(|s| CullOverlayState::from_indices(&s.photo_indices));

        if self.view == ViewMode::Cull {
            self.sync_cull_after_decision(cx);
        } else if self.view == ViewMode::Darkroom && self.darkroom_photo_idx.is_none() {
            self.view = ViewMode::Gallery;
            cx.notify();
        } else {
            cx.notify();
        }
    }

    fn push_cull_undo(&mut self, stack_idx: usize, changes: Vec<(usize, PhotoDecision)>) {
        if changes.is_empty() {
            return;
        }
        self.cull_undo.entry(stack_idx).or_default().push(changes);
        self.cull_redo.remove(&stack_idx);
    }

    pub fn can_undo_current(&self) -> bool {
        match self.view {
            ViewMode::Darkroom => self
                .darkroom_photo_idx
                .is_some_and(|i| self.photo_undo.get(&i).is_some_and(|v| !v.is_empty())),
            ViewMode::Cull => {
                if self.cull_mode == CullMode::Overlay
                    && self
                        .cull_overlay
                        .as_ref()
                        .is_some_and(|o| !o.history.is_empty())
                {
                    return true;
                }
                self.cull_undo
                    .get(&self.active_stack_idx)
                    .is_some_and(|v| !v.is_empty())
            }
            ViewMode::Gallery => false,
        }
    }

    pub fn can_redo_current(&self) -> bool {
        match self.view {
            ViewMode::Darkroom => self
                .darkroom_photo_idx
                .is_some_and(|i| self.photo_redo.get(&i).is_some_and(|v| !v.is_empty())),
            ViewMode::Cull => self
                .cull_redo
                .get(&self.active_stack_idx)
                .is_some_and(|v| !v.is_empty()),
            ViewMode::Gallery => false,
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        match self.view {
            ViewMode::Darkroom => {
                let Some(photo_idx) = self.darkroom_photo_idx else {
                    return;
                };
                if let Some(prev) = self.photo_undo.get_mut(&photo_idx).and_then(Vec::pop) {
                    if let Some(p) = self.photos.get_mut(photo_idx) {
                        let cur = p.recipe.clone();
                        p.recipe = prev;
                        self.photo_redo.entry(photo_idx).or_default().push(cur);
                    }
                    self.rebuild_mask_silhouette();
                    self.schedule_darkroom_render(cx);
                    if let Some(folder) = &self.current_folder {
                        let _ = save_album_state(folder, &self.photos);
                    }
                    cx.notify();
                }
            }
            ViewMode::Cull => {
                let s_idx = self.active_stack_idx;
                let Some(items) = self.cull_undo.get_mut(&s_idx).and_then(Vec::pop) else {
                    return;
                };
                let mut redo_items = Vec::with_capacity(items.len());
                for (photo_idx, prev) in items {
                    if let Some(p) = self.photos.get_mut(photo_idx) {
                        let cur = p.decision;
                        p.decision = prev;
                        redo_items.push((photo_idx, cur));
                    }
                }
                if !redo_items.is_empty() {
                    self.cull_redo.entry(s_idx).or_default().push(redo_items);
                }
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
                self.sync_cull_after_decision(cx);
            }
            ViewMode::Gallery => {}
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        match self.view {
            ViewMode::Darkroom => {
                let Some(photo_idx) = self.darkroom_photo_idx else {
                    return;
                };
                if let Some(next) = self.photo_redo.get_mut(&photo_idx).and_then(Vec::pop) {
                    if let Some(p) = self.photos.get_mut(photo_idx) {
                        let cur = p.recipe.clone();
                        p.recipe = next;
                        self.photo_undo.entry(photo_idx).or_default().push(cur);
                    }
                    self.rebuild_mask_silhouette();
                    self.schedule_darkroom_render(cx);
                    if let Some(folder) = &self.current_folder {
                        let _ = save_album_state(folder, &self.photos);
                    }
                    cx.notify();
                }
            }
            ViewMode::Cull => {
                let s_idx = self.active_stack_idx;
                let Some(items) = self.cull_redo.get_mut(&s_idx).and_then(Vec::pop) else {
                    return;
                };
                let mut undo_items = Vec::with_capacity(items.len());
                for (photo_idx, prev) in items {
                    if let Some(p) = self.photos.get_mut(photo_idx) {
                        let cur = p.decision;
                        p.decision = prev;
                        undo_items.push((photo_idx, cur));
                    }
                }
                if !undo_items.is_empty() {
                    self.cull_undo.entry(s_idx).or_default().push(undo_items);
                }
                if let Some(folder) = &self.current_folder {
                    let _ = save_album_state(folder, &self.photos);
                }
                self.sync_cull_after_decision(cx);
            }
            ViewMode::Gallery => {}
        }
    }

    fn push_recipe_undo(&mut self, photo_idx: usize) {
        if let Some(p) = self.photos.get(photo_idx) {
            self.photo_undo
                .entry(photo_idx)
                .or_default()
                .push(p.recipe.clone());
            self.photo_redo.remove(&photo_idx);
        }
    }

    pub fn reset_all_edits(&mut self, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        if self.photos[idx].recipe.is_identity() && self.photos[idx].recipe.active_mask.is_none() {
            return;
        }
        self.push_recipe_undo(idx);
        self.photos[idx].recipe = EditRecipe::default();
        self.mask_silhouette = None;
        self.mask_tool_active = false;
        self.selection_dragging = false;
        self.selection_stroke.clear();
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn set_fader_normalized(&mut self, kind: FaderKind, norm: f32, record_undo: bool, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        if record_undo {
            self.push_recipe_undo(idx);
        }
        let t = norm.clamp(0.0, 1.0);
        let recipe = &mut self.photos[idx].recipe;
        recipe.normalize_ai_layers();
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
            FaderKind::AiLayerStrength(layer_idx) => {
                if let Some(ai) = recipe.ai_layers.get_mut(layer_idx) {
                    ai.strength = (t * 100.0).round() / 100.0;
                }
            }
        }
        if kind == FaderKind::ColorRadius {
            cx.notify();
        } else if self.dragging_fader.is_some() {
            self.render_darkroom_interactive_now(cx);
        } else {
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            self.schedule_darkroom_render(cx);
        }
    }

    pub fn finish_fader_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging_fader.take().is_some() {
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            self.schedule_darkroom_render(cx);
        }
    }

    pub fn begin_crop_drag(&mut self, handle: CropHandle, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        self.dragging_crop = Some(handle);
        self.crop_drag_start = (x, y);
        self.crop_drag_orig = self.photos[idx].recipe.crop_doc.crop_rect;
        cx.notify();
    }

    pub fn update_crop_drag(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(handle) = self.dragging_crop else {
            return;
        };
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        let (_, _, disp_w, disp_h) = self.darkroom_stage_rect;
        let du = (x - self.crop_drag_start.0) / disp_w.max(1.0);
        let dv = (y - self.crop_drag_start.1) / disp_h.max(1.0);
        let [ox0, oy0, ox1, oy1] = self.crop_drag_orig;
        let min_span = 0.08f32;
        let next = match handle {
            CropHandle::TopLeft => [
                (ox0 + du).clamp(0.0, ox1 - min_span),
                (oy0 + dv).clamp(0.0, oy1 - min_span),
                ox1,
                oy1,
            ],
            CropHandle::TopRight => [
                ox0,
                (oy0 + dv).clamp(0.0, oy1 - min_span),
                (ox1 + du).clamp(ox0 + min_span, 1.0),
                oy1,
            ],
            CropHandle::BottomLeft => [
                (ox0 + du).clamp(0.0, ox1 - min_span),
                oy0,
                ox1,
                (oy1 + dv).clamp(oy0 + min_span, 1.0),
            ],
            CropHandle::BottomRight => [
                ox0,
                oy0,
                (ox1 + du).clamp(ox0 + min_span, 1.0),
                (oy1 + dv).clamp(oy0 + min_span, 1.0),
            ],
            CropHandle::Left => [(ox0 + du).clamp(0.0, ox1 - min_span), oy0, ox1, oy1],
            CropHandle::Right => [ox0, oy0, (ox1 + du).clamp(ox0 + min_span, 1.0), oy1],
            CropHandle::Top => [ox0, (oy0 + dv).clamp(0.0, oy1 - min_span), ox1, oy1],
            CropHandle::Bottom => [ox0, oy0, ox1, (oy1 + dv).clamp(oy0 + min_span, 1.0)],
            CropHandle::Move => {
                let cw = ox1 - ox0;
                let ch = oy1 - oy0;
                let nx0 = (ox0 + du).clamp(0.0, 1.0 - cw);
                let ny0 = (oy0 + dv).clamp(0.0, 1.0 - ch);
                [nx0, ny0, nx0 + cw, ny0 + ch]
            }
        };
        self.photos[idx].recipe.crop_doc.crop_rect = next;
        cx.notify();
    }

    pub fn set_crop_aspect(&mut self, ratio: Option<f32>, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        let Some(target) = ratio else {
            self.photos[idx].recipe.crop_doc.crop_rect = [0.0, 0.0, 1.0, 1.0];
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            cx.notify();
            return;
        };
        let turns = self.photos[idx].recipe.crop_doc.quarter_turns % 4;
        let photo = &self.photos[idx];
        let img_aspect = if turns % 2 == 1 {
            (photo.height.max(1) as f32 / photo.width.max(1) as f32).clamp(0.25, 4.0)
        } else {
            (photo.width.max(1) as f32 / photo.height.max(1) as f32).clamp(0.25, 4.0)
        };
        let (cw, ch) = if target > img_aspect {
            (1.0, (img_aspect / target).clamp(0.1, 1.0))
        } else {
            ((target / img_aspect).clamp(0.1, 1.0), 1.0)
        };
        let x0 = (1.0 - cw) * 0.5;
        let y0 = (1.0 - ch) * 0.5;
        self.photos[idx].recipe.crop_doc.crop_rect = [x0, y0, x0 + cw, y0 + ch];
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        cx.notify();
    }

    pub fn toggle_doc_scan(&mut self, mode: DocScanMode, cx: &mut Context<Self>) {
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        let cur = self.photos[idx].recipe.crop_doc.doc_scan;
        self.photos[idx].recipe.crop_doc.doc_scan = if cur == mode { DocScanMode::Off } else { mode };
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn reset_fader(&mut self, kind: FaderKind, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
        let Some(idx) = self.darkroom_photo_idx else {
            return;
        };
        self.push_recipe_undo(idx);
        let recipe = &mut self.photos[idx].recipe;
        recipe.normalize_ai_layers();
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
            FaderKind::AiLayerStrength(layer_idx) => {
                if layer_idx < recipe.ai_layers.len() {
                    recipe.ai_layers.remove(layer_idx);
                }
            }
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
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

    pub fn is_issue_applied(&self, photo_idx: usize, issue_idx: usize) -> bool {
        let Some(photo) = self.photos.get(photo_idx) else {
            return false;
        };
        let Some(issue) = photo.issues.get(issue_idx) else {
            return false;
        };
        let r = &photo.recipe;
        match issue.kind {
            IssueKind::Straighten { angle_deg } => (r.crop_doc.rotation_deg - angle_deg).abs() < 0.2,
            IssueKind::LiftShadows { .. } => r.tone.shadows > 5.0,
            IssueKind::RecoverHighlights { .. } => r.tone.highlights < -5.0,
            IssueKind::Dehaze { .. } => r.tone.dehaze > 5.0,
            IssueKind::Denoise { .. } => r.tone.denoise > 5.0,
            IssueKind::DocumentScan => r.crop_doc.doc_scan != DocScanMode::Off,
            IssueKind::SoftFocus => r.tone.detail > 5.0,
            IssueKind::Glare => r.active_ai_layers().iter().any(|l| l.kind == AiEditKind::DeGlare),
            IssueKind::HarshShadows => {
                r.active_ai_layers().iter().any(|l| l.kind == AiEditKind::DeShadow)
            }
            IssueKind::Underexposed => {
                r.active_ai_layers().iter().any(|l| l.kind == AiEditKind::AiLight)
            }
        }
    }

    pub fn apply_issue_fix(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(issue) = self.photos[photo_idx].issues.get(issue_idx).cloned() else {
            return;
        };
        match issue.kind {
            IssueKind::Glare => {
                self.toggle_ai_studio_tool(AiEditKind::DeGlare, cx);
                return;
            }
            IssueKind::HarshShadows => {
                self.toggle_ai_studio_tool(AiEditKind::DeShadow, cx);
                return;
            }
            IssueKind::Underexposed => {
                self.toggle_ai_studio_tool(AiEditKind::AiLight, cx);
                return;
            }
            _ => {}
        }
        let already = self.is_issue_applied(photo_idx, issue_idx);
        self.push_recipe_undo(photo_idx);
        let recipe = &mut self.photos[photo_idx].recipe;
        match issue.kind {
            IssueKind::Straighten { angle_deg } => {
                recipe.crop_doc.rotation_deg = if already { 0.0 } else { angle_deg };
            }
            IssueKind::LiftShadows { strength } => {
                recipe.tone.shadows = if already { 0.0 } else { strength };
            }
            IssueKind::RecoverHighlights { strength } => {
                recipe.tone.highlights = if already { 0.0 } else { -strength };
            }
            IssueKind::Dehaze { strength } => {
                recipe.tone.dehaze = if already { 0.0 } else { strength };
            }
            IssueKind::Denoise { strength } => {
                recipe.tone.denoise = if already { 0.0 } else { strength };
            }
            IssueKind::DocumentScan => {
                recipe.crop_doc.doc_scan = if already {
                    DocScanMode::Off
                } else {
                    DocScanMode::Color
                };
            }
            IssueKind::SoftFocus => {
                recipe.tone.detail = if already { 0.0 } else { 32.0 };
            }
            IssueKind::Glare | IssueKind::HarshShadows | IssueKind::Underexposed => {}
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    pub fn is_auto_fix_applied(&self, photo_idx: usize) -> bool {
        let Some(photo) = self.photos.get(photo_idx) else {
            return false;
        };
        let det_indices: Vec<usize> = photo
            .issues
            .iter()
            .enumerate()
            .filter(|(_, iss)| {
                !matches!(
                    iss.kind,
                    IssueKind::Glare | IssueKind::HarshShadows | IssueKind::Underexposed
                )
            })
            .map(|(i, _)| i)
            .collect();
        if !det_indices.is_empty() {
            det_indices.into_iter().all(|i| self.is_issue_applied(photo_idx, i))
        } else {
            let t = &photo.recipe.tone;
            t.shadows >= 10.0 && t.highlights <= -8.0 && t.vibrance >= 6.0
        }
    }

    pub fn toggle_auto_fix(&mut self, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let already = self.is_auto_fix_applied(photo_idx);
        let det_issues: Vec<_> = self.photos[photo_idx]
            .issues
            .iter()
            .filter(|iss| {
                !matches!(
                    iss.kind,
                    IssueKind::Glare | IssueKind::HarshShadows | IssueKind::Underexposed
                )
            })
            .cloned()
            .collect();
        self.push_recipe_undo(photo_idx);
        let recipe = &mut self.photos[photo_idx].recipe;
        if !det_issues.is_empty() {
            for issue in &det_issues {
                match issue.kind {
                    IssueKind::Straighten { angle_deg } => {
                        recipe.crop_doc.rotation_deg = if already { 0.0 } else { angle_deg };
                    }
                    IssueKind::LiftShadows { strength } => {
                        recipe.tone.shadows = if already { 0.0 } else { strength };
                    }
                    IssueKind::RecoverHighlights { strength } => {
                        recipe.tone.highlights = if already { 0.0 } else { -strength };
                    }
                    IssueKind::Dehaze { strength } => {
                        recipe.tone.dehaze = if already { 0.0 } else { strength };
                    }
                    IssueKind::Denoise { strength } => {
                        recipe.tone.denoise = if already { 0.0 } else { strength };
                    }
                    IssueKind::DocumentScan => {
                        recipe.crop_doc.doc_scan = if already {
                            DocScanMode::Off
                        } else {
                            DocScanMode::Color
                        };
                    }
                    IssueKind::SoftFocus => {
                        recipe.tone.detail = if already { 0.0 } else { 28.0 };
                    }
                    IssueKind::Glare | IssueKind::HarshShadows | IssueKind::Underexposed => {}
                }
            }
        } else if already {
            recipe.tone.shadows = 0.0;
            recipe.tone.highlights = 0.0;
            recipe.tone.vibrance = 0.0;
            recipe.tone.detail = 0.0;
        } else {
            recipe.tone.shadows = 14.0;
            recipe.tone.highlights = -12.0;
            recipe.tone.vibrance = 10.0;
            recipe.tone.detail = 10.0;
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
    }

    fn rebuild_live_stroke_overlay(&mut self) {
        if !self.selection_dragging || self.selection_stroke.is_empty() {
            self.selection_stroke_overlay = None;
            return;
        }
        let vc = self.darkroom_viewport_crop;
        let max_side = 1920.0f32;
        let phys_w_f = vc.w * vc.dpr;
        let phys_h_f = vc.h * vc.dpr;
        let scale = (max_side / phys_w_f.max(phys_h_f).max(1.0)).min(1.0);
        let w = (phys_w_f * scale).round().clamp(64.0, max_side) as u32;
        let h = (phys_h_f * scale).round().clamp(64.0, max_side) as u32;
        let eff_dpr = (vc.dpr * scale).max(1.0);
        let bgra = render_live_stroke_bgra(
            w,
            h,
            [vc.u0, vc.v0, vc.u1, vc.v1],
            eff_dpr,
            &self.selection_stroke,
            self.selection_mode == SelectionMode::Add,
        );
        self.selection_stroke_overlay = Some(bgra_image_to_render_image(bgra));
    }

    pub fn ensure_selection_mask_overlay(&mut self, photo_idx: usize) -> Option<Arc<RenderImage>> {
        if !self.show_mask_overlay || self.darkroom_hold_original {
            return None;
        }
        let mask = self.photos.get(photo_idx)?.recipe.active_mask.as_ref()?;
        let vc = self.darkroom_viewport_crop;
        let max_side = 1920.0f32;
        let phys_w_f = vc.w * vc.dpr;
        let phys_h_f = vc.h * vc.dpr;
        let scale = (max_side / phys_w_f.max(phys_h_f).max(1.0)).min(1.0);
        let phys_w = (phys_w_f * scale).round().clamp(64.0, max_side) as u32;
        let phys_h = (phys_h_f * scale).round().clamp(64.0, max_side) as u32;
        let key = SelectionOverlayKey {
            photo_idx,
            mask_version: self.selection_mask_version,
            uv_q: [
                (vc.u0 * 10_000.0).round() as i32,
                (vc.v0 * 10_000.0).round() as i32,
                (vc.u1 * 10_000.0).round() as i32,
                (vc.v1 * 10_000.0).round() as i32,
            ],
            phys_w,
            phys_h,
        };
        if self.selection_mask_overlay_key == Some(key)
            && let Some(cached) = &self.selection_mask_overlay
        {
            return Some(cached.clone());
        }
        let eff_dpr = (vc.dpr * scale).max(1.0);
        let bgra = render_selection_overlay_bgra(
            mask,
            [vc.u0, vc.v0, vc.u1, vc.v1],
            phys_w,
            phys_h,
            eff_dpr,
        );
        let rendered = bgra_image_to_render_image(bgra);
        self.selection_mask_overlay_key = Some(key);
        self.selection_mask_overlay = Some(rendered.clone());
        Some(rendered)
    }

    pub fn begin_selection_stroke(&mut self, u: f32, v: f32, add: bool, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return;
        }
        self.selection_mode = if add {
            SelectionMode::Add
        } else {
            SelectionMode::Subtract
        };
        self.selection_dragging = true;
        self.selection_stroke.clear();
        self.selection_stroke.push((u, v));
        self.rebuild_live_stroke_overlay();
        cx.notify();
    }

    pub fn extend_selection_stroke(&mut self, u: f32, v: f32, cx: &mut Context<Self>) {
        if !self.selection_dragging {
            return;
        }
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        if let Some(&(lu, lv)) = self.selection_stroke.last() {
            let dist = ((u - lu).powi(2) + (v - lv).powi(2)).sqrt();
            if dist < 0.0025 {
                return;
            }
        }
        self.selection_stroke.push((u, v));
        self.rebuild_live_stroke_overlay();
        cx.notify();
    }

    pub fn finish_selection_stroke(&mut self, cx: &mut Context<Self>) {
        if !self.selection_dragging {
            return;
        }
        self.selection_dragging = false;
        self.selection_stroke_overlay = None;
        let stroke = std::mem::take(&mut self.selection_stroke);
        if stroke.is_empty() {
            cx.notify();
            return;
        }
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };
        let turns = self.photos[photo_idx].recipe.crop_doc.quarter_turns % 4;
        let seg_src = match turns {
            1 => image::imageops::rotate90(&*src),
            2 => image::imageops::rotate180(&*src),
            3 => image::imageops::rotate270(&*src),
            _ => (*src).clone(),
        };

        let mut max_span = 0.0f32;
        let (u0, v0) = stroke[0];
        for &(u, v) in &stroke {
            max_span = max_span.max(((u - u0).powi(2) + (v - v0).powi(2)).sqrt());
        }

        let add = self.selection_mode == SelectionMode::Add;
        self.push_recipe_undo(photo_idx);

        if max_span < 0.015 {
            let tapped = segment_at_point(&seg_src, u0, v0);
            if let Some(existing) = self.photos[photo_idx].recipe.active_mask.as_mut() {
                existing.union_with(&tapped, add);
            } else if add {
                let mut hi = MaskData::new_for_image(seg_src.width(), seg_src.height());
                hi.union_with(&tapped, true);
                self.photos[photo_idx].recipe.active_mask = Some(hi);
            }
        } else {
            let mask = self.photos[photo_idx]
                .recipe
                .active_mask
                .get_or_insert_with(|| MaskData::new_for_image(seg_src.width(), seg_src.height()));
            mask.apply_selection_stroke(&stroke, 0.026, add);
        }

        if self.photos[photo_idx]
            .recipe
            .active_mask
            .as_ref()
            .is_some_and(MaskData::is_empty)
        {
            self.photos[photo_idx].recipe.active_mask = None;
        } else {
            self.show_mask_overlay = true;
        }
        self.rebuild_mask_silhouette();
        self.schedule_darkroom_render(cx);
    }

    pub fn handle_stage_click(&mut self, u: f32, v: f32, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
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
            DarkroomTab::Tone | DarkroomTab::DoubleExposure | DarkroomTab::CropDoc => {}
        }
    }

    pub fn invert_active_mask(&mut self, cx: &mut Context<Self>) {
        if self.is_ai_busy() {
            return;
        }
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
        if self.photos[photo_idx].recipe.active_mask.is_some() {
            self.push_recipe_undo(photo_idx);
            self.photos[photo_idx].recipe.active_mask = None;
        }
        self.mask_silhouette = None;
        self.selection_stroke_overlay = None;
        self.selection_mask_version = self.selection_mask_version.wrapping_add(1);
        self.selection_mask_overlay = None;
        self.selection_mask_overlay_key = None;
        self.mask_tool_active = false;
        self.selection_mode = SelectionMode::Add;
        self.selection_dragging = false;
        self.selection_stroke.clear();
        self.schedule_darkroom_render(cx);
    }

    pub fn rebuild_mask_silhouette(&mut self) {
        self.selection_mask_version = self.selection_mask_version.wrapping_add(1);
        self.selection_mask_overlay = None;
        self.selection_mask_overlay_key = None;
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

    pub fn cancel_active_ai(&mut self, cx: &mut Context<Self>) {
        let was_busy = self.is_ai_busy();
        if let Some(token) = self.ai_cancel.take() {
            token.cancel();
        }
        self.ai_job_id = self.ai_job_id.wrapping_add(1);
        self.ai_busy = None;
        self.erase_busy = false;
        self.ai_progress = None;
        self.ai_started_at = None;
        self.ai_frosted_base = None;
        self.ai_shimmer_frame = None;
        self.ai_shimmer_last_tick = None;
        if was_busy {
            self.set_toast("Cancelled", cx);
        } else {
            cx.notify();
        }
    }

    pub fn toggle_ai_studio_tool(&mut self, kind: AiEditKind, cx: &mut Context<Self>) {
        if kind == AiEditKind::AutoFix {
            self.toggle_auto_fix(cx);
            return;
        }
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        if self.ai_busy == Some(kind) {
            self.cancel_active_ai(cx);
            return;
        }
        if self.is_ai_busy() {
            return;
        }
        self.photos[photo_idx].recipe.normalize_ai_layers();
        if let Some(pos) = self.photos[photo_idx]
            .recipe
            .ai_layers
            .iter()
            .position(|a| a.kind == kind && a.strength > 0.005)
        {
            self.push_recipe_undo(photo_idx);
            self.photos[photo_idx].recipe.ai_layers.remove(pos);
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            self.schedule_darkroom_render(cx);
            return;
        }
        self.run_ai_edit(kind, None, cx);
    }

    pub fn submit_ai_prompt(&mut self, cx: &mut Context<Self>) {
        let prompt = self.ai_prompt_text.trim().to_string();
        if prompt.is_empty() || self.is_ai_busy() {
            return;
        }
        self.ai_prompt_focused = false;
        self.run_ai_edit(AiEditKind::CustomPrompt, Some(prompt), cx);
    }

    pub fn run_ai_edit(
        &mut self,
        kind: AiEditKind,
        custom_prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        if self.is_ai_busy() {
            return;
        }
        let Some(base_src) = self.full_cache.get(&photo_idx).cloned() else {
            self.set_toast("Waiting for full-resolution photo…", cx);
            return;
        };

        self.photos[photo_idx].recipe.normalize_ai_layers();
        // Chain onto active stacked AI layers (excluding an existing layer of the same kind if re-running)
        let prev_layers: Vec<AiEditLayer> = self.photos[photo_idx]
            .recipe
            .ai_layers
            .iter()
            .filter(|l| (kind == AiEditKind::CustomPrompt || l.kind != kind) && l.strength > 0.005)
            .cloned()
            .collect();
        let input_img = if !prev_layers.is_empty() {
            let blend_only = EditRecipe {
                ai_layers: prev_layers,
                ..Default::default()
            };
            Arc::new(render_edited(
                &base_src,
                &blend_only,
                None,
                &self.ai_layer_cache,
                None,
            ))
        } else {
            base_src
        };

        let mask = self.photos[photo_idx].recipe.active_mask.clone();
        let path = self.photos[photo_idx].path.clone();
        let out_dir = Config::data_dir().join("edits");
        let tag_base = match kind {
            AiEditKind::AutoFix => "autofix",
            AiEditKind::DeGlare => "deglare",
            AiEditKind::DeShadow => "deshadow",
            AiEditKind::AiLight => "ailight",
            AiEditKind::AiRefine => "refine",
            AiEditKind::AiDenoise => "aidenoise",
            AiEditKind::CustomPrompt => "prompt",
        };
        let is_fibo2 = (self.config.ai_model == AiModelChoice::Fibo2EditTurbo
            || !self.config.ai.has_model(self.config.ai_model))
            && self.config.ai.has_model(AiModelChoice::Fibo2EditTurbo);
        let is_qwen21 = !is_fibo2
            && self.config.ai_model == AiModelChoice::QwenImage21Turbo
            && self.config.ai.has_model(AiModelChoice::QwenImage21Turbo);
        let tag = if is_fibo2 {
            format!("fibo2_{tag_base}")
        } else if is_qwen21 {
            format!("q21_{tag_base}")
        } else {
            tag_base.to_string()
        };
        let resolved_prompt = match custom_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => p,
            None => kind.default_prompt(),
        };
        let label = match (&kind, &custom_prompt) {
            (AiEditKind::CustomPrompt, Some(p)) => {
                let trimmed = p.trim();
                let short: String = trimmed.chars().take(24).collect();
                if trimmed.chars().count() > 24 {
                    format!("{short}…")
                } else {
                    short
                }
            }
            _ => kind.default_label().to_string(),
        };
        let strength = kind.default_strength();
        self.erase_menu_open = false;

        // Fast-path RAM cache hit -> 0 ms instant apply!
        let expected_cache =
            ai_cache_path(&out_dir, &path, &input_img, &tag, resolved_prompt, mask.as_ref());
        if let Some(rgba) = self.ai_layer_cache.get(&expected_cache).cloned() {
            self.ai_layer_fast_cache
                .insert(expected_cache.clone(), make_fast_preview_src(&rgba));
            self.push_recipe_undo(photo_idx);
            let layer = AiEditLayer {
                kind,
                label: label.clone(),
                result_path: expected_cache,
                strength,
            };
            let layers = &mut self.photos[photo_idx].recipe.ai_layers;
            if kind != AiEditKind::CustomPrompt
                && let Some(slot) = layers.iter_mut().find(|l| l.kind == kind)
            {
                *slot = layer;
            } else {
                layers.push(layer);
            }
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            self.show_mask_overlay = false;
            self.schedule_darkroom_render(cx);
            self.set_toast(format!("{label} (cached)"), cx);
            return;
        }

        // Fast-path disk cache hit (works even without touching GPU!)
        if expected_cache.is_file()
            && let Ok(img) = image::open(&expected_cache)
        {
            let rgba = Arc::new(img.to_rgba8());
            self.ai_layer_fast_cache
                .insert(expected_cache.clone(), make_fast_preview_src(&rgba));
            self.ai_layer_cache.insert(expected_cache.clone(), rgba);
            self.push_recipe_undo(photo_idx);
            let layer = AiEditLayer {
                kind,
                label: label.clone(),
                result_path: expected_cache,
                strength,
            };
            let layers = &mut self.photos[photo_idx].recipe.ai_layers;
            if kind != AiEditKind::CustomPrompt
                && let Some(slot) = layers.iter_mut().find(|l| l.kind == kind)
            {
                *slot = layer;
            } else {
                layers.push(layer);
            }
            if let Some(folder) = &self.current_folder {
                let _ = save_album_state(folder, &self.photos);
            }
            self.show_mask_overlay = false;
            self.schedule_darkroom_render(cx);
            self.set_toast(format!("{label} (cached)"), cx);
            return;
        }

        if !self.config.ai.has_flux2_edit() {
            self.set_toast("Fibo 2.0 / FLUX.2 weights or sd-cli not found", cx);
            return;
        }

        let toolchain = self.config.ai.clone();
        let vram_profile = self.config.vram_profile;
        let backend = self.config.compute_backend;
        let ai_model = self.config.ai_model;
        let warm_ai_server = self.config.warm_ai_server;
        let tx = self.tx.clone();
        self.ai_job_id = self.ai_job_id.wrapping_add(1);
        let job_id = self.ai_job_id;
        let cancel = AiCancelToken::new();
        self.ai_cancel = Some(cancel.clone());
        self.ai_busy = Some(kind);
        self.ai_active_label = label.clone();
        self.ai_started_at = Some(Instant::now());
        self.ai_anim_phase = 0.0;
        let frosted = make_frosted_base(&input_img);
        self.ai_shimmer_frame = Some(bgra_image_to_render_image(render_gemini_shimmer_bgra(
            &frosted, 0.0,
        )));
        self.ai_frosted_base = Some(frosted);
        self.ai_shimmer_last_tick = Some(Instant::now());
        self.ai_progress = Some(AiProgress {
            stage: kind.busy_label().into(),
            fraction: 0.04,
        });

        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let on_progress = move |progress: AiProgress| {
                let _ = tx_prog.send(BgEvent::AiProgress { job_id, progress });
            };
            let res = run_flux2_ai_edit(AiEditRequest {
                src_path: &path,
                src_img: &input_img,
                kind,
                custom_prompt: custom_prompt.as_deref(),
                mask: mask.as_ref(),
                toolchain: &toolchain,
                vram_profile,
                backend,
                ai_model,
                warm_ai_server,
                out_dir: &out_dir,
                cancel: &cancel,
                on_progress: &on_progress,
            })
            .and_then(|outcome| match outcome {
                AiRunOutcome::Cancelled => Ok((AiRunOutcome::Cancelled, None)),
                AiRunOutcome::Completed { path: out_path, from_cache } => {
                    let loaded = image::open(&out_path)?.to_rgba8();
                    Ok((
                        AiRunOutcome::Completed {
                            path: out_path,
                            from_cache,
                        },
                        Some(Arc::new(loaded)),
                    ))
                }
            })
            .map_err(|e| e.to_string());

            let _ = tx.send(BgEvent::AiEditFinished {
                job_id,
                photo_idx,
                kind,
                label,
                strength,
                result: res,
            });
        });
        cx.notify();
    }

    pub fn run_erase_object(&mut self, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        if self.erase_busy {
            self.cancel_active_ai(cx);
            return;
        }
        if self.ai_busy.is_some() {
            return;
        }
        let Some(mask) = self.photos[photo_idx].recipe.active_mask.clone() else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };
        self.ai_job_id = self.ai_job_id.wrapping_add(1);
        let job_id = self.ai_job_id;
        let cancel = AiCancelToken::new();
        self.ai_cancel = Some(cancel.clone());
        self.erase_busy = true;
        self.erase_menu_open = false;
        self.ai_active_label = "Erase".into();
        self.ai_started_at = Some(Instant::now());
        self.ai_anim_phase = 0.0;
        let frosted = make_frosted_base(&src);
        self.ai_shimmer_frame = Some(bgra_image_to_render_image(render_gemini_shimmer_bgra(
            &frosted, 0.0,
        )));
        self.ai_frosted_base = Some(frosted);
        self.ai_shimmer_last_tick = Some(Instant::now());
        self.ai_progress = Some(AiProgress {
            stage: "Erasing selection…".into(),
            fraction: 0.04,
        });
        let path = self.photos[photo_idx].path.clone();
        let toolchain = self.config.ai.clone();
        let backend = self.config.compute_backend;
        let ai_model = self.config.ai_model;
        let warm_ai_server = self.config.warm_ai_server;
        let vram_profile = self.config.vram_profile;
        let out_dir = Config::data_dir().join("edits");
        let tx = self.tx.clone();

        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let on_progress = move |progress: AiProgress| {
                let _ = tx_prog.send(BgEvent::AiProgress { job_id, progress });
            };
            let res = erase_masked_object(EraseRequest {
                src_path: &path,
                src_img: &src,
                mask: &mask,
                toolchain: &toolchain,
                backend,
                ai_model,
                warm_ai_server,
                vram_profile,
                out_dir: &out_dir,
                cancel: &cancel,
                on_progress: &on_progress,
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::EraseFinished {
                job_id,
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

    pub fn save_darkroom_photo(&mut self, save_copy: bool, cx: &mut Context<Self>) {
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        if self.save_busy {
            return;
        }
        self.save_menu_open = false;
        self.save_busy = true;
        let photo = self.photos[photo_idx].clone();
        let saved_recipe = photo.recipe.clone();
        let is_cloud = self.source_kind == SourceKind::GooglePhotos;
        let gp_client = self.gphotos_client.clone();
        let album_dir = self.current_folder.clone();
        let album_key = self.current_gphotos_album_key.clone();
        let tx = self.tx.clone();
        self.set_toast(
            if is_cloud {
                if save_copy {
                    "Saving copy to Google Photos…"
                } else {
                    "Updating photo in Google Photos…"
                }
            } else if save_copy {
                "Saving copy with metadata…"
            } else {
                "Saving photo with metadata…"
            },
            cx,
        );

        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<String> {
                let orig_path = if let Some(override_p) = photo.recipe.erased_override.clone() {
                    override_p
                } else if is_cloud
                    && let (Some(client), Some(dir)) = (&gp_client, &album_dir)
                {
                    client.ensure_original_res(dir, &photo)
                } else {
                    photo.path.clone()
                };

                let full = image::open(&orig_path)?.to_rgba8();
                let overlay = photo
                    .recipe
                    .double_exp
                    .overlay_path
                    .as_ref()
                    .and_then(|p| image::open(p).ok())
                    .map(|i| i.to_rgba8());
                let mut ai_imgs = HashMap::new();
                for layer in photo.recipe.active_ai_layers() {
                    if let Ok(img) = image::open(&layer.result_path) {
                        ai_imgs.insert(layer.result_path.clone(), Arc::new(img.to_rgba8()));
                    }
                }
                let rendered =
                    render_edited(&full, &photo.recipe, overlay.as_ref(), &ai_imgs, None);

                let stem = photo
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("photo");

                if is_cloud {
                    let tmp_path = std::env::temp_dir().join(format!(
                        "{stem}{}.jpg",
                        if save_copy { "_copy" } else { "" }
                    ));
                    save_jpeg_preserving_metadata(&rendered, &orig_path, &tmp_path, 94)?;
                    if let Some(client) = &gp_client {
                        let replace_key = if save_copy { None } else { Some(stem) };
                        match client.upload_photo_to_album(
                            &tmp_path,
                            album_key.as_deref(),
                            replace_key,
                        ) {
                            Ok(_) => {
                                let _ = std::fs::remove_file(&tmp_path);
                                return Ok(if save_copy {
                                    "Saved copy to Google Photos".into()
                                } else {
                                    "Replaced in Google Photos (EXIF kept)".into()
                                });
                            }
                            Err(_) => {
                                // Safe fallback: never lose user's edited file
                                let fallback_dir = dirs::picture_dir()
                                    .unwrap_or_else(Config::data_dir)
                                    .join("Atelje Exports");
                                let _ = std::fs::create_dir_all(&fallback_dir);
                                let dst = fallback_dir.join(format!("{stem}_edited.jpg"));
                                save_jpeg_preserving_metadata(&rendered, &orig_path, &dst, 94)?;
                                let _ = std::fs::remove_file(&tmp_path);
                                return Ok(format!(
                                    "Saved to Atelje Exports/{stem}_edited.jpg (EXIF kept)"
                                ));
                            }
                        }
                    }
                    let _ = std::fs::remove_file(&tmp_path);
                    anyhow::bail!("Not connected to Google Photos");
                } else {
                    let parent = photo
                        .path
                        .parent()
                        .map(PathBuf::from)
                        .unwrap_or_else(Config::data_dir);
                    let out_path = if save_copy {
                        parent.join(format!("{stem}_copy.jpg"))
                    } else {
                        photo.path.clone()
                    };
                    save_jpeg_preserving_metadata(&rendered, &orig_path, &out_path, 94)?;
                    let name = out_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("photo.jpg");
                    Ok(format!("Saved {name} (EXIF & timestamp kept)"))
                }
            })()
            .map_err(|e| e.to_string());

            let _ = tx.send(BgEvent::SaveFinished {
                photo_idx,
                saved_recipe,
                result,
            });
        });
    }

    pub fn set_vram_profile(&mut self, profile: VramProfile, cx: &mut Context<Self>) {
        if self.config.vram_profile != profile {
            self.config.vram_profile = profile;
            shutdown_ai_server();
            let _ = self.config.save(&self.config_path);
            cx.notify();
        }
    }

    pub fn set_compute_backend(&mut self, backend: ComputeBackend, cx: &mut Context<Self>) {
        if self.config.compute_backend != backend {
            self.config.compute_backend = backend;
            shutdown_ai_server();
            let _ = self.config.save(&self.config_path);
            cx.notify();
        }
    }

    pub fn set_ai_model(&mut self, model: AiModelChoice, cx: &mut Context<Self>) {
        if !self.config.ai.has_model(model) {
            self.set_toast(
                format!("{} GGUF weights not installed in HF cache yet", model.label()),
                cx,
            );
            return;
        }
        if self.config.ai_model != model {
            self.config.ai_model = model;
            shutdown_ai_server();
            let _ = self.config.save(&self.config_path);
            cx.notify();
        }
    }

    pub fn toggle_warm_ai_server(&mut self, cx: &mut Context<Self>) {
        self.config.warm_ai_server = !self.config.warm_ai_server;
        if !self.config.warm_ai_server {
            shutdown_ai_server();
        }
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
        let shift = event.keystroke.modifiers.shift;

        if ctrl && key == "," {
            self.settings_open = !self.settings_open;
            self.source_menu_open = false;
            self.save_menu_open = false;
            cx.notify();
            return;
        }
        if key == "escape" {
            if self.ai_prompt_focused {
                self.ai_prompt_focused = false;
            } else if self.is_ai_busy() {
                self.cancel_active_ai(cx);
                return;
            } else if self.settings_open {
                self.settings_open = false;
            } else if self.source_menu_open {
                self.source_menu_open = false;
            } else if self.save_menu_open {
                self.save_menu_open = false;
            } else if self.erase_menu_open {
                self.erase_menu_open = false;
            } else if self.selection_dragging {
                self.selection_dragging = false;
                self.selection_stroke.clear();
            } else if self.dragging_crop.is_some() {
                if let Some(idx) = self.darkroom_photo_idx {
                    self.photos[idx].recipe.crop_doc.crop_rect = self.crop_drag_orig;
                }
                self.dragging_crop = None;
            } else if self.view == ViewMode::Darkroom
                && (self.mask_tool_active
                    || self
                        .darkroom_photo_idx
                        .and_then(|i| self.photos.get(i))
                        .is_some_and(|p| p.recipe.active_mask.is_some()))
            {
                self.clear_active_mask(cx);
                return;
            } else if self.split_compare {
                self.split_compare = false;
            } else if self.view == ViewMode::Darkroom && self.darkroom_tab != DarkroomTab::Tone {
                self.set_darkroom_tab(DarkroomTab::Tone, cx);
                return;
            } else if self.view == ViewMode::Darkroom {
                self.view = self.darkroom_return_view;
            } else if self.view == ViewMode::Cull {
                self.view = ViewMode::Gallery;
            }
            cx.notify();
            return;
        }

        if self.settings_open || self.source_menu_open {
            return;
        }

        if self.view == ViewMode::Darkroom && self.ai_prompt_focused {
            if key == "enter" {
                self.submit_ai_prompt(cx);
                return;
            }
            if key == "backspace" {
                if ctrl {
                    self.ai_prompt_text.clear();
                } else {
                    self.ai_prompt_text.pop();
                }
                cx.notify();
                return;
            }
            if ctrl && key == "v" {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    let clean = text.replace(['\r', '\n'], " ");
                    self.ai_prompt_text.push_str(&clean);
                    cx.notify();
                }
                return;
            }
            if ctrl && key == "u" {
                self.ai_prompt_text.clear();
                cx.notify();
                return;
            }
            if !ctrl
                && !event.keystroke.modifiers.alt
                && !event.keystroke.modifiers.platform
                && let Some(ch) = &event.keystroke.key_char
                && !ch.chars().any(|c| c.is_control())
            {
                self.ai_prompt_text.push_str(ch);
                cx.notify();
            }
            return;
        }

        if ctrl && key == "z" {
            if self.view == ViewMode::Cull
                && self.cull_mode == CullMode::Overlay
                && !shift
                && let Some(ov) = self.cull_overlay.as_mut()
                && ov.undo()
            {
                self.ensure_cull_slots_hires();
                cx.notify();
                return;
            }
            if !self.is_ai_busy() {
                if shift {
                    self.redo(cx);
                } else {
                    self.undo(cx);
                }
            }
            return;
        }
        if ctrl && key == "y" && !self.is_ai_busy() {
            self.redo(cx);
            return;
        }
        if ctrl && key == "s" && self.view == ViewMode::Darkroom && !self.is_ai_busy() {
            self.save_darkroom_photo(shift, cx);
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
                if key == "tab" {
                    self.step_cull_stack(if shift { -1 } else { 1 }, cx);
                    return;
                }
                if self.cull_mode == CullMode::Overlay {
                    if key == "space" {
                        if event.is_held {
                            return;
                        }
                        if let Some(ov) = self.cull_overlay.as_mut()
                            && !ov.show_challenger
                            && ov.challenger.is_some()
                        {
                            ov.show_challenger = true;
                            cx.notify();
                        }
                    } else if key == "enter" {
                        if let Some(ov) = &self.cull_overlay {
                            if ov.is_done() {
                                self.overlay_drop_losers(cx);
                            } else {
                                let pick_b = ov.show_challenger;
                                self.overlay_pick(pick_b, cx);
                            }
                        }
                    } else if key == "1" || key == "left" || key == hk.prev_frame {
                        self.overlay_pick(false, cx);
                    } else if key == "2" || key == "right" || key == hk.next_frame {
                        self.overlay_pick(true, cx);
                    } else if key == hk.edit {
                        if let Some(ov) = &self.cull_overlay {
                            self.open_darkroom(ov.visible_photo(), cx);
                        }
                    } else if key == hk.undo {
                        if let Some(ov) = self.cull_overlay.as_mut()
                            && ov.undo()
                        {
                            self.ensure_cull_slots_hires();
                            cx.notify();
                        }
                    } else if key == "=" || key == "+" {
                        self.adjust_cull_zoom(1.25, cx);
                    } else if key == "-" {
                        self.adjust_cull_zoom(0.8, cx);
                    } else if key == "0" {
                        self.reset_cull_view(cx);
                    }
                    return;
                }
                if key == "1" {
                    self.cull_focused_slot = 0;
                    cx.notify();
                } else if key == "2" && self.cull_slots.len() > 1 {
                    self.cull_focused_slot = 1;
                    cx.notify();
                } else if key == "3" && self.cull_slots.len() > 2 {
                    self.cull_focused_slot = 2;
                    cx.notify();
                } else if key == hk.prev_frame || key == "left" {
                    if !self.cull_slots.is_empty() {
                        self.cull_focused_slot =
                            (self.cull_focused_slot + self.cull_slots.len() - 1) % self.cull_slots.len();
                        cx.notify();
                    }
                } else if key == hk.next_frame || key == "right" {
                    if !self.cull_slots.is_empty() {
                        self.cull_focused_slot = (self.cull_focused_slot + 1) % self.cull_slots.len();
                        cx.notify();
                    }
                } else if key == hk.keep || key == "up" {
                    if let Some(idx) = self.cull_focused_photo_idx() {
                        self.set_decision(idx, PhotoDecision::Kept, cx);
                    }
                } else if key == hk.drop || key == "down" || key == "delete" {
                    if let Some(idx) = self.cull_focused_photo_idx() {
                        self.set_decision(idx, PhotoDecision::Dropped, cx);
                    }
                } else if key == hk.edit || key == "enter" {
                    if let Some(idx) = self.cull_focused_photo_idx() {
                        self.open_darkroom(idx, cx);
                    }
                } else if key == hk.next_stack {
                    self.step_cull_stack(if shift { -1 } else { 1 }, cx);
                } else if key == hk.undo {
                    self.undo(cx);
                } else if key == "=" || key == "+" {
                    self.adjust_cull_zoom(1.25, cx);
                } else if key == "-" {
                    self.adjust_cull_zoom(0.8, cx);
                } else if key == "0" {
                    self.reset_cull_view(cx);
                }
            }
            ViewMode::Darkroom => {
                if key == "space" {
                    if event.is_held {
                        return;
                    }
                    if !self.darkroom_hold_original {
                        self.darkroom_hold_original = true;
                        cx.notify();
                    }
                } else if key == "tab" {
                    if shift {
                        let prev = match self.darkroom_tab {
                            DarkroomTab::Tone => DarkroomTab::CropDoc,
                            DarkroomTab::ColorPick => DarkroomTab::Tone,
                            DarkroomTab::DoubleExposure => DarkroomTab::ColorPick,
                            DarkroomTab::CropDoc => DarkroomTab::DoubleExposure,
                        };
                        self.set_darkroom_tab(prev, cx);
                    } else {
                        self.panel_hidden = !self.panel_hidden;
                        cx.notify();
                    }
                } else if key == "=" || key == "+" {
                    self.adjust_darkroom_zoom(1.25, cx);
                } else if key == "-" {
                    self.adjust_darkroom_zoom(0.8, cx);
                } else if key == "0" {
                    self.reset_darkroom_view(cx);
                } else if key == "[" && !self.is_ai_busy() {
                    self.rotate_darkroom_90(-1, cx);
                } else if key == "]" && !self.is_ai_busy() {
                    self.rotate_darkroom_90(1, cx);
                } else if key == "m" && self.darkroom_tab == DarkroomTab::Tone && !self.is_ai_busy() {
                    self.mask_tool_active = !self.mask_tool_active;
                    cx.notify();
                }
            }
        }
    }

    pub fn handle_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key.as_str() == "space" {
            if self.view == ViewMode::Darkroom && self.darkroom_hold_original {
                self.darkroom_hold_original = false;
                cx.notify();
            } else if self.view == ViewMode::Cull
                && self.cull_mode == CullMode::Overlay
                && let Some(ov) = self.cull_overlay.as_mut()
                && ov.show_challenger
            {
                ov.show_challenger = false;
                cx.notify();
            }
        }
    }
}

fn make_fast_preview_src(rgba: &RgbaImage) -> Arc<RgbaImage> {
    let max_dim = 1440u32;
    if rgba.width() <= max_dim && rgba.height() <= max_dim {
        return Arc::new(rgba.clone());
    }
    let scale = max_dim as f32 / rgba.width().max(rgba.height()) as f32;
    let nw = (rgba.width() as f32 * scale).round().max(1.0) as u32;
    let nh = (rgba.height() as f32 * scale).round().max(1.0) as u32;
    Arc::new(image::imageops::resize(
        rgba,
        nw,
        nh,
        image::imageops::FilterType::Triangle,
    ))
}

fn default_pictures_dir() -> Option<PathBuf> {
    if let Some(p) = dirs::picture_dir()
        && p.is_dir()
    {
        return Some(p);
    }
    if let Some(h) = dirs::home_dir() {
        let pic = h.join("Pictures");
        if pic.is_dir() {
            return Some(pic);
        }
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
    let raw_stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
    let stacks = if let Some(dir) = photos.first().and_then(|p| p.path.parent()).map(Path::to_path_buf) {
        apply_unstacked_splits(&dir, &mut photos, raw_stacks)
    } else {
        raw_stacks
    };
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
            let raw_stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
            let stacks = apply_unstacked_splits(&album_dir, &mut photos, raw_stacks);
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

    // Cold / Incremental Chronological Burst Streaming Path:
    // Photos are sorted chronologically, so clustering each wave's downloaded prefix immediately
    // produces stable burst stacks from Wave 1 with ZERO jarring end-of-load collapse!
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
        let wave_size = if wave == 0 { 48 } else { 96 };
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
        // Incrementally cluster the downloaded chronological prefix so duplicates are grouped live!
        if end < photos.len() {
            let mut prefix_photos = photos[..end].to_vec();
            let raw_prefix =
                build_stacks(&mut prefix_photos, &descriptors[..end], similarity_threshold);
            let prefix_stacks = apply_unstacked_splits(&album_dir, &mut prefix_photos, raw_prefix);
            let _ = tx.send(BgEvent::StreamStacksUpdated {
                folder: album_dir.clone(),
                display_name: album.title.clone(),
                source_kind: SourceKind::GooglePhotos,
                photos: prefix_photos,
                stacks: prefix_stacks,
                thumbs: batch_renders,
                loaded: end,
                total: photos.len(),
            });
        }
        wave += 1;
    }

    let t_stack = Instant::now();
    let raw_stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);
    let stacks = apply_unstacked_splits(&album_dir, &mut photos, raw_stacks);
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
