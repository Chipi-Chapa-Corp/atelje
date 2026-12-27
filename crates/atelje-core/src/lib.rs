pub mod config;
pub mod gphotos;
pub mod hct;
pub mod inspector;
pub mod library;
pub mod metadata;
pub mod pipeline;
pub mod stacks;

pub use config::{
    AiModelChoice, AiToolchain, ComputeBackend, Config, GpuInfo, HotkeyMap, HotkeyPreset,
    ThemeMode, VramProfile, WindowControlsMode,
};
pub use gphotos::{
    AlbumDiskCache, CachedPhotoMeta, GPhotosAlbum, GPhotosBenchStats, GPhotosClient,
    GPhotosMediaItem, load_album_cache, save_album_cache,
};
pub use hct::{M3Scheme, extract_seed_rgb, hsl_to_u32, rgb_to_hsl};
pub use inspector::{IssueKind, PhotoIssue, inspect_thumbnail};
pub use library::{
    AdbDevice, AlbumSidecar, AlbumSource, PhotoDecision, PhotoItem, SourceKind, SubfolderEntry,
    apply_cull_to_trash, apply_unstacked_splits, detect_adb_devices, is_supported_image,
    mark_photos_unstacked, save_album_state, scan_folder, scan_subfolders, sync_adb_album,
};
pub use metadata::{inject_jpeg_metadata, save_jpeg_preserving_metadata};
pub use pipeline::{
    AiCancelToken, AiEditKind, AiEditLayer, AiEditRequest, AiProgress, AiRunOutcome, BlendMode,
    ColorPickParams, CropDocParams, DocScanMode, DoubleExposureParams, EditRecipe, EraseRequest,
    MaskData, PickedColor, ToneParams, ai_cache_path, align_oklab_to_mask_border,
    apply_detail_preserving_light_transfer, apply_oklab_color_anchor, compute_ai_cache_key,
    compute_mask_crop_rect, erase_masked_object, extract_loupe_crop, loupe_crop_rect,
    make_frosted_base, parse_sd_cli_progress_line, parse_sd_server_progress, render_edited,
    render_gemini_shimmer_bgra, render_live_stroke_bgra, render_selection_overlay_bgra,
    rgba_to_bgra, run_flux2_ai_edit,
    sample_average_color, segment_at_point, shutdown_ai_server,
};
pub use stacks::{
    DESCRIPTOR_DIM, PhotoAnalysis, PhotoStack, analyze_thumbnail, build_stacks, cosine_sim,
};
