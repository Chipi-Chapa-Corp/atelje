use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use atelje_core::{
    AdbDevice, Config, DocScanMode, EditRecipe, GpuInfo, HotkeyMap, HotkeyPreset, IssueKind,
    M3Scheme, MaskData, PhotoDecision, PhotoItem, PhotoStack, SourceKind, ThemeMode, VramProfile,
    WindowControlsMode, analyze_thumbnail, apply_cull_to_trash, build_stacks, detect_adb_devices,
    erase_masked_object, extract_loupe_crop, extract_seed_rgb, inspect_thumbnail, render_edited,
    rgba_to_bgra, rgb_to_hsl, save_album_state, scan_folder, segment_at_point, sync_adb_album,
};
use gpui::{
    Context, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, RenderImage, Window,
};
use image::{Frame, RgbaImage};
use smallvec::smallvec;

use crate::theme::Theme;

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
    FolderLoaded {
        folder: PathBuf,
        source_kind: SourceKind,
        photos: Vec<PhotoItem>,
        stacks: Vec<PhotoStack>,
        seed_rgb: u32,
        thumbs: Vec<(usize, Arc<RenderImage>)>,
    },
    FullPhotoReady {
        photo_idx: usize,
        rgba: Arc<RgbaImage>,
        preview_bgra: Arc<RenderImage>,
        seed_rgb: u32,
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
    pub thumbs: HashMap<usize, Arc<RenderImage>>,
    pub loading_library: bool,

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

    // Darkroom state
    pub darkroom_photo_idx: Option<usize>,
    pub darkroom_tab: DarkroomTab,
    pub darkroom_original: Option<Arc<RenderImage>>,
    pub darkroom_edited: Option<Arc<RenderImage>>,
    pub darkroom_generation: u64,
    pub mask_silhouette: Option<Arc<RenderImage>>,
    pub mask_brush_mode: MaskBrushMode,
    pub show_mask_overlay: bool,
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
    pub fn new(initial_dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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

        let startup_folder = initial_dir
            .filter(|p| p.is_dir())
            .or_else(|| config.last_folder.clone().filter(|p| p.is_dir()))
            .or_else(default_pictures_dir);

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
            thumbs: HashMap::new(),
            loading_library: false,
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
            darkroom_photo_idx: None,
            darkroom_tab: DarkroomTab::Tone,
            darkroom_original: None,
            darkroom_edited: None,
            darkroom_generation: 0,
            mask_silhouette: None,
            mask_brush_mode: MaskBrushMode::ClickSegment,
            show_mask_overlay: true,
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
        if let Some(dir) = startup_folder {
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
                BgEvent::FolderLoaded {
                    folder,
                    source_kind,
                    photos,
                    stacks,
                    seed_rgb,
                    thumbs,
                } => {
                    self.current_folder = Some(folder.clone());
                    self.source_kind = source_kind;
                    self.album_name = folder
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Album")
                        .to_string();
                    self.photos = photos;
                    self.stacks = stacks;
                    self.thumbs.clear();
                    for (idx, img) in thumbs {
                        self.thumbs.insert(idx, img);
                    }
                    self.full_cache.clear();
                    self.skim_frame.clear();
                    self.active_stack_idx = 0;
                    self.active_frame_pos = 0;
                    self.loading_library = false;
                    self.album_seed_rgb = seed_rgb;
                    self.recompute_theme();

                    if self.view == ViewMode::Cull && !self.stacks.is_empty() {
                        self.refresh_cull_loupes(cx);
                    }
                }
                BgEvent::FullPhotoReady {
                    photo_idx,
                    rgba,
                    preview_bgra,
                    seed_rgb,
                } => {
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
                } => {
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

    pub fn open_cull_at_stack(&mut self, stack_idx: usize, cx: &mut Context<Self>) {
        if self.stacks.is_empty() {
            return;
        }
        self.active_stack_idx = stack_idx.min(self.stacks.len() - 1);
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
        self.darkroom_original = self.thumbs.get(&photo_idx).cloned();
        self.darkroom_edited = self.thumbs.get(&photo_idx).cloned();
        self.rebuild_mask_silhouette();
        self.load_full_photo(photo_idx);
        cx.notify();
    }

    fn load_full_photo(&self, photo_idx: usize) {
        let Some(photo) = self.photos.get(photo_idx) else {
            return;
        };
        let path = photo
            .recipe
            .erased_override
            .clone()
            .unwrap_or_else(|| photo.path.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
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

        let best_path = self.photos[best_idx].path.clone();
        let comp_path = self.photos[comp_idx].path.clone();
        let active_path = self.photos[active_idx].path.clone();
        let (fx, fy) = self.loupe_focus;
        let zoom = self.loupe_zoom;
        let tx = self.tx.clone();

        std::thread::spawn(move || {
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

            let best_crop = extract_loupe_crop(&best_img, fx, fy, zoom, 440, 260);
            let comp_crop = extract_loupe_crop(&comp_img, fx, fy, zoom, 440, 260);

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
            });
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
            FaderKind::ColorTolerance => recipe.color_pick.tolerance_deg = (6.0 + t * 64.0).round(),
            FaderKind::DoubleOpacity => recipe.double_exp.opacity = (t * 100.0).round() / 100.0,
            FaderKind::Rotation => recipe.crop_doc.rotation_deg = (((t * 30.0) - 15.0) * 10.0).round() / 10.0,
        }
        if let Some(folder) = &self.current_folder {
            let _ = save_album_state(folder, &self.photos);
        }
        self.schedule_darkroom_render(cx);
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
            FaderKind::ColorTolerance => recipe.color_pick.tolerance_deg = 28.0,
            FaderKind::DoubleOpacity => recipe.double_exp.opacity = 0.55,
            FaderKind::Rotation => recipe.crop_doc.rotation_deg = 0.0,
        }
        self.schedule_darkroom_render(cx);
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
        let Some(photo_idx) = self.darkroom_photo_idx else {
            return;
        };
        let Some(src) = self.full_cache.get(&photo_idx).cloned() else {
            return;
        };

        if self.darkroom_tab == DarkroomTab::ColorPick {
            self.push_recipe_undo(photo_idx);
            let px = ((u.clamp(0.0, 1.0)) * (src.width() - 1) as f32).round() as u32;
            let py = ((v.clamp(0.0, 1.0)) * (src.height() - 1) as f32).round() as u32;
            let p = src.get_pixel(px, py);
            let (hue, _, _) = rgb_to_hsl(p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
            let cp = &mut self.photos[photo_idx].recipe.color_pick;
            cp.enabled = true;
            cp.picked_hues.push(hue.round());
            self.schedule_darkroom_render(cx);
            return;
        }

        self.push_recipe_undo(photo_idx);
        match self.mask_brush_mode {
            MaskBrushMode::ClickSegment => {
                let mask = segment_at_point(&src, u, v);
                self.photos[photo_idx].recipe.active_mask = Some(mask);
                self.show_mask_overlay = true;
            }
            MaskBrushMode::PaintAdd | MaskBrushMode::PaintSubtract => {
                let add = self.mask_brush_mode == MaskBrushMode::PaintAdd;
                let mask = self.photos[photo_idx]
                    .recipe
                    .active_mask
                    .get_or_insert_with(|| MaskData {
                        width: 192,
                        height: 192,
                        alpha: vec![0; 192 * 192],
                        inverted: false,
                    });
                mask.paint_circle(u, v, 0.06, add);
                self.show_mask_overlay = true;
            }
        }
        self.rebuild_mask_silhouette();
        self.schedule_darkroom_render(cx);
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
                    let target = self.hovered_stack.unwrap_or(0);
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

fn spawn_folder_load(
    folder: PathBuf,
    source_kind: SourceKind,
    similarity_threshold: f32,
    tx: Sender<BgEvent>,
) {
    let Ok(mut photos) = scan_folder(&folder) else {
        let _ = tx.send(BgEvent::Toast("Could not scan folder".into()));
        return;
    };

    struct AnalyzedThumb {
        idx: usize,
        render: Arc<RenderImage>,
        analysis: atelje_core::PhotoAnalysis,
        issues: Vec<atelje_core::PhotoIssue>,
        seed: u32,
    }

    use rayon::prelude::*;
    let analyzed: Vec<AnalyzedThumb> = photos
        .par_iter()
        .enumerate()
        .filter_map(|(idx, photo)| {
            let img = image::open(&photo.path).ok()?;
            let thumb = img.thumbnail(360, 360).to_rgb8();
            let analysis = analyze_thumbnail(&thumb);
            let issues = inspect_thumbnail(&thumb, analysis.sharpness);
            let seed = extract_seed_rgb(&thumb);
            let rgba = image::DynamicImage::ImageRgb8(thumb).to_rgba8();
            let render = rgba_image_to_render_image(rgba);
            Some(AnalyzedThumb {
                idx,
                render,
                analysis,
                issues,
                seed,
            })
        })
        .collect();

    let mut descriptors = vec![[0.0f32; atelje_core::DESCRIPTOR_DIM]; photos.len()];
    let mut thumbs = Vec::with_capacity(photos.len());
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
        thumbs.push((item.idx, item.render));
    }

    let stacks = build_stacks(&mut photos, &descriptors, similarity_threshold);

    let _ = tx.send(BgEvent::FolderLoaded {
        folder,
        source_kind,
        photos,
        stacks,
        seed_rgb,
        thumbs,
    });
}
