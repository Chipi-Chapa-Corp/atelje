use std::fs::{self, File, FileTimes};
use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use image::RgbaImage;

/// Encodes `img` to JPEG while preserving EXIF (APP1), ICC (APP2), and other APP/COM segments from `original_path`,
/// plus restoring the original filesystem modification time on `out_path`.
pub fn save_jpeg_preserving_metadata(
    img: &RgbaImage,
    original_path: &Path,
    out_path: &Path,
    quality: u8,
) -> Result<()> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut encoded = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
        Cursor::new(&mut encoded),
        quality,
    );
    encoder.encode_image(&rgb)?;

    let orig_bytes = fs::read(original_path).ok();
    let final_bytes = match orig_bytes.as_deref() {
        Some(orig) => inject_jpeg_metadata(orig, &encoded),
        None => encoded,
    };

    let orig_mtime = fs::metadata(original_path)
        .ok()
        .and_then(|m| m.modified().ok());

    let tmp = out_path.with_extension("atelje.tmp");
    fs::write(&tmp, &final_bytes)?;
    if let Some(mtime) = orig_mtime
        && let Ok(f) = File::options().write(true).open(&tmp)
    {
        let _ = f.set_times(FileTimes::new().set_modified(mtime));
    }
    fs::rename(&tmp, out_path)?;
    Ok(())
}

/// Copies APP1..APP15 (EXIF, XMP, ICC) and COM segments from `original_jpeg` into `new_jpeg`
/// right after SOI (`FF D8`), skipping duplicate JFIF (APP0).
pub fn inject_jpeg_metadata(original_jpeg: &[u8], new_jpeg: &[u8]) -> Vec<u8> {
    if original_jpeg.len() < 4
        || new_jpeg.len() < 4
        || original_jpeg[0] != 0xFF
        || original_jpeg[1] != 0xD8
        || new_jpeg[0] != 0xFF
        || new_jpeg[1] != 0xD8
    {
        return new_jpeg.to_vec();
    }

    let mut meta_segments = Vec::new();
    let mut i = 2usize;
    while i + 4 <= original_jpeg.len() {
        if original_jpeg[i] != 0xFF {
            break;
        }
        let marker = original_jpeg[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            i += 2;
            continue;
        }
        let seg_len = u16::from_be_bytes([original_jpeg[i + 2], original_jpeg[i + 3]]) as usize;
        if seg_len < 2 || i + 2 + seg_len > original_jpeg.len() {
            break;
        }
        // Preserve EXIF/XMP (APP1), ICC (APP2), IPTC (APP13), Adobe (APP14), COM (FE)
        if matches!(marker, 0xE1..=0xEF | 0xFE) {
            meta_segments.extend_from_slice(&original_jpeg[i..i + 2 + seg_len]);
        }
        i += 2 + seg_len;
    }

    if meta_segments.is_empty() {
        return new_jpeg.to_vec();
    }

    // Insert extracted segments right after new_jpeg's SOI (and optional APP0 JFIF)
    let mut insert_at = 2usize;
    if new_jpeg.len() >= 6 && new_jpeg[2] == 0xFF && new_jpeg[3] == 0xE0 {
        let len = u16::from_be_bytes([new_jpeg[4], new_jpeg[5]]) as usize;
        if len >= 2 && 4 + len <= new_jpeg.len() {
            insert_at = 4 + len;
        }
    }

    let mut out = Vec::with_capacity(new_jpeg.len() + meta_segments.len());
    out.extend_from_slice(&new_jpeg[..insert_at]);
    out.extend_from_slice(&meta_segments);
    out.extend_from_slice(&new_jpeg[insert_at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_exif_app1_segment_when_reencoding_jpeg() {
        // Minimal fake JPEG with SOI + APP1 ("Exif\0\0test") + SOS
        let mut orig = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x0C];
        orig.extend_from_slice(b"Exif\0\0test");
        orig.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);

        let fresh = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xDA, 0xFF, 0xD9];
        let merged = inject_jpeg_metadata(&orig, &fresh);
        assert!(merged.windows(10).any(|w| w == b"Exif\0\0test"));
        assert_eq!(&merged[..2], &[0xFF, 0xD8]);
    }
}
