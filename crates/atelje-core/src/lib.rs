pub mod config;
pub mod gphotos;
pub mod hct;
pub mod inspector;
pub mod library;
pub mod pipeline;
pub mod stacks;

pub use config::{
    AiToolchain, Config, GpuInfo, HotkeyMap, HotkeyPreset, ThemeMode, VramProfile,
    WindowControlsMode,
};
pub use gphotos::{
    AlbumDiskCache, CachedPhotoMeta, GPhotosAlbum, GPhotosBenchStats, GPhotosClient,
    GPhotosMediaItem, load_album_cache, save_album_cache,
};
pub use hct::{M3Scheme, extract_seed_rgb, hsl_to_u32, rgb_to_hsl};
pub use inspector::{IssueKind, PhotoIssue, inspect_thumbnail};
pub use library::{
    AdbDevice, AlbumSidecar, AlbumSource, PhotoDecision, PhotoItem, SourceKind,
    apply_cull_to_trash, detect_adb_devices, is_supported_image, save_album_state, scan_folder,
    sync_adb_album,
};
pub use pipeline::{
    BlendMode, ColorPickParams, CropDocParams, DocScanMode, DoubleExposureParams, EditRecipe,
    MaskData, ToneParams, erase_masked_object, extract_loupe_crop, loupe_crop_rect, render_edited,
    rgba_to_bgra, segment_at_point,
};
pub use stacks::{
    DESCRIPTOR_DIM, PhotoAnalysis, PhotoStack, analyze_thumbnail, build_stacks, cosine_sim,
};
