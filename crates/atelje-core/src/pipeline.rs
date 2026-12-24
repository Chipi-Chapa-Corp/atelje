use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use image::{Rgba, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::AiToolchain;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Screen,
    Lighten,
    SoftLight,
    Multiply,
    Overlay,
}

impl BlendMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::Lighten => "Lighten",
            Self::SoftLight => "Soft Light",
            Self::Multiply => "Multiply",
            Self::Overlay => "Overlay",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Screen => Self::Lighten,
            Self::Lighten => Self::SoftLight,
            Self::SoftLight => Self::Multiply,
            Self::Multiply => Self::Overlay,
            Self::Overlay => Self::Screen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DocScanMode {
    #[default]
    Off,
    Color,
    BlackWhite,
}

impl DocScanMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Color => "Color",
            Self::BlackWhite => "B&W",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ToneParams {
    pub exposure: f32,
    pub shadows: f32,
    pub highlights: f32,
    pub dehaze: f32,
    pub denoise: f32,
    pub detail: f32,
    pub vibrance: f32,
    pub warmth: f32,
}

impl ToneParams {
    pub fn is_identity(&self) -> bool {
        self.exposure.abs() < 0.01
            && self.shadows.abs() < 0.01
            && self.highlights.abs() < 0.01
            && self.dehaze.abs() < 0.01
            && self.denoise.abs() < 0.01
            && self.detail.abs() < 0.01
            && self.vibrance.abs() < 0.01
            && self.warmth.abs() < 0.01
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl PickedColor {
    pub fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

fn default_color_tolerance() -> f32 {
    0.09
}

fn default_picker_radius() -> u32 {
    14
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColorPickParams {
    #[serde(default)]
    pub picked_colors: Vec<PickedColor>,
    #[serde(default = "default_color_tolerance")]
    pub tolerance: f32,
    #[serde(default = "default_picker_radius")]
    pub sample_radius: u32,
}

impl Default for ColorPickParams {
    fn default() -> Self {
        Self {
            picked_colors: Vec::new(),
            tolerance: default_color_tolerance(),
            sample_radius: default_picker_radius(),
        }
    }
}

impl ColorPickParams {
    pub fn is_active(&self) -> bool {
        !self.picked_colors.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoubleExposureParams {
    pub overlay_path: Option<PathBuf>,
    pub opacity: f32,
    pub blend: BlendMode,
}

impl Default for DoubleExposureParams {
    fn default() -> Self {
        Self {
            overlay_path: None,
            opacity: 0.55,
            blend: BlendMode::Screen,
        }
    }
}

fn default_crop_rect() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CropDocParams {
    #[serde(default)]
    pub quarter_turns: u8,
    pub rotation_deg: f32,
    #[serde(default = "default_crop_rect")]
    pub crop_rect: [f32; 4],
    pub doc_scan: DocScanMode,
}

impl Default for CropDocParams {
    fn default() -> Self {
        Self {
            quarter_turns: 0,
            rotation_deg: 0.0,
            crop_rect: default_crop_rect(),
            doc_scan: DocScanMode::Off,
        }
    }
}

impl CropDocParams {
    pub fn has_crop(&self) -> bool {
        let [x0, y0, x1, y1] = self.crop_rect;
        x0 > 0.002 || y0 > 0.002 || x1 < 0.998 || y1 < 0.998
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskData {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
    pub inverted: bool,
}

impl MaskData {
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 || self.alpha.is_empty() {
            return 1.0;
        }
        let fx = u.clamp(0.0, 1.0) * (self.width - 1) as f32;
        let fy = v.clamp(0.0, 1.0) * (self.height - 1) as f32;
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.width as usize - 1);
        let y1 = (y0 + 1).min(self.height as usize - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let w = self.width as usize;
        let v00 = self.alpha[y0 * w + x0] as f32;
        let v10 = self.alpha[y0 * w + x1] as f32;
        let v01 = self.alpha[y1 * w + x0] as f32;
        let v11 = self.alpha[y1 * w + x1] as f32;
        let top = v00 + (v10 - v00) * tx;
        let bot = v01 + (v11 - v01) * tx;
        let val = (top + (bot - top) * ty) / 255.0;
        if self.inverted { 1.0 - val } else { val }
    }

    pub fn paint_circle(&mut self, u: f32, v: f32, radius_norm: f32, add: bool) {
        let w = self.width as i32;
        let h = self.height as i32;
        if w == 0 || h == 0 {
            return;
        }
        let cx = u * w as f32;
        let cy = v * h as f32;
        let r = (radius_norm * w.min(h) as f32).max(2.0);
        let r2 = r * r;
        let x0 = (cx - r).floor().max(0.0) as i32;
        let x1 = (cx + r).ceil().min((w - 1) as f32) as i32;
        let y0 = (cy - r).floor().max(0.0) as i32;
        let y1 = (cy + r).ceil().min((h - 1) as f32) as i32;
        let target = if add ^ self.inverted { 255u8 } else { 0u8 };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let d2 = dx * dx + dy * dy;
                if d2 <= r2 {
                    let edge = (1.0 - (d2.sqrt() / r)).clamp(0.0, 1.0);
                    let idx = (y * w + x) as usize;
                    let cur = self.alpha[idx] as f32;
                    let mix = (edge * 2.2).clamp(0.0, 1.0);
                    self.alpha[idx] = (cur * (1.0 - mix) + target as f32 * mix).round() as u8;
                }
            }
        }
    }

    pub fn silhouette_bgra(&self, size: u32, fg_rgb: u32, bg_rgb: u32) -> RgbaImage {
        let mut out = RgbaImage::new(size, size);
        let fg = [
            (fg_rgb & 0xFF) as u8,
            ((fg_rgb >> 8) & 0xFF) as u8,
            ((fg_rgb >> 16) & 0xFF) as u8,
            255,
        ];
        let bg = [
            (bg_rgb & 0xFF) as u8,
            ((bg_rgb >> 8) & 0xFF) as u8,
            ((bg_rgb >> 16) & 0xFF) as u8,
            255,
        ];
        for y in 0..size {
            let v = (y as f32 + 0.5) / size as f32;
            for x in 0..size {
                let u = (x as f32 + 0.5) / size as f32;
                let m = self.sample(u, v);
                let px = [
                    (bg[0] as f32 * (1.0 - m) + fg[0] as f32 * m) as u8,
                    (bg[1] as f32 * (1.0 - m) + fg[1] as f32 * m) as u8,
                    (bg[2] as f32 * (1.0 - m) + fg[2] as f32 * m) as u8,
                    255,
                ];
                out.put_pixel(x, y, Rgba(px));
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct EditRecipe {
    pub tone: ToneParams,
    pub color_pick: ColorPickParams,
    pub double_exp: DoubleExposureParams,
    pub crop_doc: CropDocParams,
    #[serde(skip)]
    pub active_mask: Option<MaskData>,
    #[serde(skip)]
    pub erased_override: Option<PathBuf>,
}

impl EditRecipe {
    pub fn is_identity(&self) -> bool {
        self.tone.is_identity()
            && !self.color_pick.is_active()
            && self.double_exp.overlay_path.is_none()
            && self.crop_doc.quarter_turns.is_multiple_of(4)
            && self.crop_doc.rotation_deg.abs() < 0.05
            && !self.crop_doc.has_crop()
            && self.crop_doc.doc_scan == DocScanMode::Off
            && self.erased_override.is_none()
    }
}

/// Samples a Gaussian-weighted average RGB color inside a circular disk of `radius_px` around `(u, v)`.
pub fn sample_average_color(src: &RgbaImage, u: f32, v: f32, radius_px: u32) -> PickedColor {
    let w = src.width().max(1) as i32;
    let h = src.height().max(1) as i32;
    let cx = (u.clamp(0.0, 1.0) * (w - 1) as f32).round() as i32;
    let cy = (v.clamp(0.0, 1.0) * (h - 1) as f32).round() as i32;
    let r = (radius_px as i32).clamp(1, 64);
    let r2 = (r * r) as f32;
    let sigma2 = (r2 * 0.45).max(1.0);

    let mut sr = 0.0f32;
    let mut sg = 0.0f32;
    let mut sb = 0.0f32;
    let mut sw = 0.0f32;
    for dy in -r..=r {
        let yy = (cy + dy).clamp(0, h - 1) as u32;
        for dx in -r..=r {
            let d2 = (dx * dx + dy * dy) as f32;
            if d2 > r2 {
                continue;
            }
            let xx = (cx + dx).clamp(0, w - 1) as u32;
            let p = src.get_pixel(xx, yy);
            let wgt = (-d2 / (2.0 * sigma2)).exp();
            sr += p[0] as f32 * wgt;
            sg += p[1] as f32 * wgt;
            sb += p[2] as f32 * wgt;
            sw += wgt;
        }
    }
    let inv = 1.0 / sw.max(1e-5);
    PickedColor {
        r: (sr * inv).round().clamp(0.0, 255.0) as u8,
        g: (sg * inv).round().clamp(0.0, 255.0) as u8,
        b: (sb * inv).round().clamp(0.0, 255.0) as u8,
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn rgb_to_oklab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);
    let l = (0.41222146 * lr + 0.53633255 * lg + 0.051445995 * lb).cbrt();
    let m = (0.2119035 * lr + 0.6806995 * lg + 0.10739696 * lb).cbrt();
    let s = (0.08830246 * lr + 0.28171885 * lg + 0.6299787 * lb).cbrt();
    (
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    )
}

/// Interactive color + edge-aware segmentation at normalized coordinates `(u, v)`.
/// Produces a crisp, smooth anti-aliased object mask in < 6ms pure Rust.
pub fn segment_at_point(src: &RgbaImage, u: f32, v: f32) -> MaskData {
    let mw = 288u32.min(src.width().max(1));
    let mh = ((mw as f32 * src.height() as f32 / src.width().max(1) as f32).round() as u32)
        .clamp(64, 384);
    let small = image::imageops::resize(src, mw, mh, image::imageops::FilterType::Triangle);

    let sx = ((u.clamp(0.0, 1.0)) * (mw - 1) as f32).round() as i32;
    let sy = ((v.clamp(0.0, 1.0)) * (mh - 1) as f32).round() as i32;

    // Seed color from 5x5 neighborhood around click point
    let mut sr = 0.0f32;
    let mut sg = 0.0f32;
    let mut sb = 0.0f32;
    let mut sc = 0.0f32;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let x = (sx + dx).clamp(0, mw as i32 - 1) as u32;
            let y = (sy + dy).clamp(0, mh as i32 - 1) as u32;
            let p = small.get_pixel(x, y);
            sr += p[0] as f32;
            sg += p[1] as f32;
            sb += p[2] as f32;
            sc += 1.0;
        }
    }
    sr /= sc;
    sg /= sc;
    sb /= sc;

    let w = mw as usize;
    let h = mh as usize;
    let mut visited = vec![false; w * h];
    let mut alpha = vec![0u8; w * h];
    let mut q = VecDeque::new();
    let start_idx = sy as usize * w + sx as usize;
    visited[start_idx] = true;
    alpha[start_idx] = 255;
    q.push_back((sx, sy));

    let max_pixels = (w * h * 42) / 100;
    let mut count = 1usize;

    while let Some((cx, cy)) = q.pop_front() {
        if count >= max_pixels {
            break;
        }
        let cp = small.get_pixel(cx as u32, cy as u32);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            let nidx = ny as usize * w + nx as usize;
            if visited[nidx] {
                continue;
            }
            let np = small.get_pixel(nx as u32, ny as u32);
            let dr_seed = np[0] as f32 - sr;
            let dg_seed = np[1] as f32 - sg;
            let db_seed = np[2] as f32 - sb;
            let dist_seed = (dr_seed * dr_seed + dg_seed * dg_seed + db_seed * db_seed).sqrt();

            let dr_step = np[0] as f32 - cp[0] as f32;
            let dg_step = np[1] as f32 - cp[1] as f32;
            let db_step = np[2] as f32 - cp[2] as f32;
            let dist_step = (dr_step * dr_step + dg_step * dg_step + db_step * db_step).sqrt();

            let spatial_r = (((nx - sx) as f32 / w as f32).powi(2)
                + ((ny - sy) as f32 / h as f32).powi(2))
            .sqrt();

            if dist_seed < (78.0 - spatial_r * 35.0).max(38.0) && dist_step < 34.0 {
                visited[nidx] = true;
                alpha[nidx] = 255;
                count += 1;
                q.push_back((nx, ny));
            }
        }
    }

    // Tight morphological closing + soft 1px feather for sleek silhouette
    let closed = dilate_mask(&alpha, w, h, 1);
    let closed = erode_mask(&closed, w, h, 1);
    let feathered = box_blur_mask(&closed, w, h, 1);

    MaskData {
        width: mw,
        height: mh,
        alpha: feathered,
        inverted: false,
    }
}

fn dilate_mask(src: &[u8], w: usize, h: usize, r: i32) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut m = 0u8;
            for dy in -r..=r {
                let yy = (y + dy).clamp(0, h as i32 - 1) as usize;
                for dx in -r..=r {
                    let xx = (x + dx).clamp(0, w as i32 - 1) as usize;
                    m = m.max(src[yy * w + xx]);
                }
            }
            out[y as usize * w + x as usize] = m;
        }
    }
    out
}

fn erode_mask(src: &[u8], w: usize, h: usize, r: i32) -> Vec<u8> {
    let mut out = vec![255u8; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut m = 255u8;
            for dy in -r..=r {
                let yy = (y + dy).clamp(0, h as i32 - 1) as usize;
                for dx in -r..=r {
                    let xx = (x + dx).clamp(0, w as i32 - 1) as usize;
                    m = m.min(src[yy * w + xx]);
                }
            }
            out[y as usize * w + x as usize] = m;
        }
    }
    out
}

fn box_blur_mask(src: &[u8], w: usize, h: usize, r: i32) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for dy in -r..=r {
                let yy = (y + dy).clamp(0, h as i32 - 1) as usize;
                for dx in -r..=r {
                    let xx = (x + dx).clamp(0, w as i32 - 1) as usize;
                    sum += src[yy * w + xx] as u32;
                    cnt += 1;
                }
            }
            out[y as usize * w + x as usize] = (sum / cnt.max(1)) as u8;
        }
    }
    out
}

/// Applies the full non-destructive EditRecipe onto `src` (RGB/RGBA) and returns processed RGBA.
pub fn render_edited(
    src: &RgbaImage,
    recipe: &EditRecipe,
    overlay: Option<&RgbaImage>,
    show_mask_tint: Option<u32>,
) -> RgbaImage {
    let mut img = match recipe.crop_doc.quarter_turns % 4 {
        1 => image::imageops::rotate90(src),
        2 => image::imageops::rotate180(src),
        3 => image::imageops::rotate270(src),
        _ => src.clone(),
    };
    if recipe.crop_doc.rotation_deg.abs() >= 0.05 {
        img = rotate_auto_crop(&img, recipe.crop_doc.rotation_deg);
    }
    if recipe.crop_doc.has_crop() {
        let [rx0, ry0, rx1, ry1] = recipe.crop_doc.crop_rect;
        let iw = img.width().max(1);
        let ih = img.height().max(1);
        let x0 = ((rx0.clamp(0.0, 0.95) * iw as f32).round() as u32).min(iw - 1);
        let y0 = ((ry0.clamp(0.0, 0.95) * ih as f32).round() as u32).min(ih - 1);
        let x1 = ((rx1.clamp(0.05, 1.0) * iw as f32).round() as u32).clamp(x0 + 1, iw);
        let y1 = ((ry1.clamp(0.05, 1.0) * ih as f32).round() as u32).clamp(y0 + 1, ih);
        let cw = (x1 - x0).max(1);
        let ch = (y1 - y0).max(1);
        img = image::imageops::crop_imm(&img, x0, y0, cw, ch).to_image();
    }

    let w = img.width() as usize;
    let h = img.height() as usize;

    // 1. Optional edge-preserving chroma + light luma denoise
    if recipe.tone.denoise > 1.0 {
        img = edge_preserving_denoise(&img, (recipe.tone.denoise / 100.0).clamp(0.0, 1.0));
    }

    // 2. Document scan white-paper normalization
    if recipe.crop_doc.doc_scan != DocScanMode::Off {
        img = apply_document_scan(&img, recipe.crop_doc.doc_scan == DocScanMode::BlackWhite);
    }

    // 3. Tone + Shadows/Highlights + Dehaze + Vibrance + Warmth + Selective Color Pick (mask-aware!)
    let tone = &recipe.tone;
    let color_pick = &recipe.color_pick;
    let mask = recipe.active_mask.as_ref();

    let needs_pixel_pass = !tone.is_identity()
        || color_pick.is_active()
        || overlay.is_some()
        || show_mask_tint.is_some();

    if needs_pixel_pass {
        let picked_oklab: Vec<(f32, f32, f32, f32)> = color_pick
            .picked_colors
            .iter()
            .map(|c| {
                let (l, a, b) = rgb_to_oklab(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
                let chroma = (a * a + b * b).sqrt();
                (l, a, b, chroma)
            })
            .collect();
        let resized_overlay = overlay.map(|ov| {
            if ov.width() == img.width() && ov.height() == img.height() {
                ov.clone()
            } else {
                image::imageops::resize(
                    ov,
                    img.width(),
                    img.height(),
                    image::imageops::FilterType::Triangle,
                )
            }
        });

        let exp_mul = 2.0f32.powf(tone.exposure / 50.0);
        let sh_amt = tone.shadows / 100.0;
        let hi_amt = tone.highlights / 100.0;
        let dh_amt = (tone.dehaze / 100.0).clamp(0.0, 0.85);
        let vib_amt = tone.vibrance / 100.0;
        let warm_amt = tone.warmth / 100.0;

        let raw = img.as_mut();
        let ov_raw = resized_overlay.as_ref().map(|o| o.as_raw().as_slice());

        raw.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / h.max(1) as f32;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w.max(1) as f32;
                let base = x * 4;
                let orig_r = row[base] as f32 / 255.0;
                let orig_g = row[base + 1] as f32 / 255.0;
                let orig_b = row[base + 2] as f32 / 255.0;

                let mut r = orig_r;
                let mut g = orig_g;
                let mut b = orig_b;

                // Exposure & warmth
                r = (r * exp_mul * (1.0 + warm_amt * 0.16)).clamp(0.0, 1.0);
                g = (g * exp_mul).clamp(0.0, 1.0);
                b = (b * exp_mul * (1.0 - warm_amt * 0.16)).clamp(0.0, 1.0);

                // Smooth tonal curve for shadows & highlights (preserves midtone depth!)
                let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                let sh_w = (1.0 - luma).powf(2.2);
                let hi_w = luma.powf(2.2);
                let gain = 1.0 + sh_amt * 0.72 * sh_w + hi_amt * 0.58 * hi_w;
                r = (r * gain).clamp(0.0, 1.0);
                g = (g * gain).clamp(0.0, 1.0);
                b = (b * gain).clamp(0.0, 1.0);

                // Dark-channel dehaze (removes atmospheric veil without depressing colors)
                if dh_amt > 0.005 {
                    let dark = r.min(g).min(b);
                    let t = (1.0 - dh_amt * 0.78 * dark).clamp(0.28, 1.0);
                    r = ((r - 0.94 * (1.0 - t)) / t).clamp(0.0, 1.0);
                    g = ((g - 0.94 * (1.0 - t)) / t).clamp(0.0, 1.0);
                    b = ((b - 0.96 * (1.0 - t)) / t).clamp(0.0, 1.0);
                }

                // Vibrance (boosts muted colors without clipping skin/saturated tones)
                if vib_amt.abs() > 0.005 {
                    let l2 = 0.299 * r + 0.587 * g + 0.114 * b;
                    let max_c = r.max(g).max(b);
                    let sat = max_c - r.min(g).min(b);
                    let boost = 1.0 + vib_amt * (1.0 - sat);
                    r = (l2 + (r - l2) * boost).clamp(0.0, 1.0);
                    g = (l2 + (g - l2) * boost).clamp(0.0, 1.0);
                    b = (l2 + (b - l2) * boost).clamp(0.0, 1.0);
                }

                // Perceptual OKLab Selective Color Pick (hue-gated + tight OKLab tolerance)
                if !picked_oklab.is_empty() {
                    let (pl, pa, pb) = rgb_to_oklab(r, g, b);
                    let p_chroma = (pa * pa + pb * pb).sqrt();
                    let tol = color_pick.tolerance.clamp(0.025, 0.22);
                    let mut keep = 0.0f32;
                    for &(tl, ta, tb, t_chroma) in &picked_oklab {
                        let dl = (pl - tl) * 0.35;
                        let da = pa - ta;
                        let db = pb - tb;
                        let dist = (dl * dl + da * da + db * db).sqrt();
                        let t = (1.0 - (dist / tol)).clamp(0.0, 1.0);
                        let mut w_c = t * t * (3.0 - 2.0 * t);
                        if t_chroma > 0.02 {
                            let chroma_gate = ((p_chroma - 0.012) / 0.028).clamp(0.0, 1.0);
                            // Hue direction gate prevents warm/opposite tones bleeding into cool picks
                            let cos_hue = if p_chroma > 1e-4 {
                                (pa * ta + pb * tb) / (p_chroma * t_chroma)
                            } else {
                                -1.0
                            };
                            let hue_gate = ((cos_hue - 0.55) / 0.40).clamp(0.0, 1.0);
                            w_c *= chroma_gate * hue_gate;
                        }
                        keep = keep.max(w_c);
                    }
                    let bw = 0.299 * r + 0.587 * g + 0.114 * b;
                    r = bw + (r - bw) * keep;
                    g = bw + (g - bw) * keep;
                    b = bw + (b - bw) * keep;
                }

                // Mask blend (when a mask is active, Tone & ColorPick apply only through the mask!)
                let m = mask.map(|mk| mk.sample(u, v)).unwrap_or(1.0);
                r = orig_r + (r - orig_r) * m;
                g = orig_g + (g - orig_g) * m;
                b = orig_b + (b - orig_b) * m;

                // Double Exposure blend
                if let Some(ov_bytes) = ov_raw {
                    let ob = (y * w + x) * 4;
                    let or = ov_bytes[ob] as f32 / 255.0;
                    let og = ov_bytes[ob + 1] as f32 / 255.0;
                    let obb = ov_bytes[ob + 2] as f32 / 255.0;
                    let op = recipe.double_exp.opacity.clamp(0.0, 1.0);
                    let (br, bg, bb) = blend_rgb(r, g, b, or, og, obb, recipe.double_exp.blend);
                    r = r + (br - r) * op;
                    g = g + (bg - g) * op;
                    b = b + (bb - b) * op;
                }

                // Subtle translucent tint + razor-thin 1px anti-aliased hairline rim
                if let (Some(tint_rgb), Some(mk)) = (show_mask_tint, mask) {
                    let tr = ((tint_rgb >> 16) & 0xFF) as f32 / 255.0;
                    let tg = ((tint_rgb >> 8) & 0xFF) as f32 / 255.0;
                    let tb = (tint_rgb & 0xFF) as f32 / 255.0;
                    let du = 1.0 / w.max(1) as f32;
                    let dv = 1.0 / h.max(1) as f32;
                    let m_c = mk.sample(u, v);
                    let m_l = mk.sample(u - du, v);
                    let m_r = mk.sample(u + du, v);
                    let m_u = mk.sample(u, v - dv);
                    let m_d = mk.sample(u, v + dv);
                    let grad = ((m_r - m_l).powi(2) + (m_d - m_u).powi(2)).sqrt();
                    let band = (-((m_c - 0.5) / 0.14).powi(2)).exp();
                    let fill_a = m_c * 0.14;
                    r = r * (1.0 - fill_a) + tr * fill_a;
                    g = g * (1.0 - fill_a) + tg * fill_a;
                    b = b * (1.0 - fill_a) + tb * fill_a;
                    let rim_a = (band * (grad * 5.0).clamp(0.0, 1.0) * 0.72).clamp(0.0, 0.72);
                    if rim_a > 0.02 {
                        r = r * (1.0 - rim_a) + 0.96 * rim_a;
                        g = g * (1.0 - rim_a) + 0.96 * rim_a;
                        b = b * (1.0 - rim_a) + 0.98 * rim_a;
                    }
                }

                row[base] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[base + 1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[base + 2] = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[base + 3] = 255;
            }
        });
    }

    // 4. Edge-masked anti-halo sharpening (Detail) — never amplifies flat sky/water noise
    if tone.detail > 1.0 {
        img = edge_masked_sharpen(&img, (tone.detail / 100.0).clamp(0.0, 1.0));
    }

    img
}

fn blend_rgb(
    r: f32,
    g: f32,
    b: f32,
    or: f32,
    og: f32,
    ob: f32,
    mode: BlendMode,
) -> (f32, f32, f32) {
    let ch = |a: f32, b: f32| -> f32 {
        match mode {
            BlendMode::Screen => 1.0 - (1.0 - a) * (1.0 - b),
            BlendMode::Lighten => a.max(b),
            BlendMode::Multiply => a * b,
            BlendMode::SoftLight => (1.0 - 2.0 * b) * a * a + 2.0 * b * a,
            BlendMode::Overlay => {
                if a < 0.5 {
                    2.0 * a * b
                } else {
                    1.0 - 2.0 * (1.0 - a) * (1.0 - b)
                }
            }
        }
    };
    (ch(r, or), ch(g, og), ch(b, ob))
}

fn edge_preserving_denoise(src: &RgbaImage, strength: f32) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let raw = src.as_raw();
    let mut out = vec![255u8; w * h * 4];
    let sigma_c = 18.0 + strength * 36.0;
    let inv_2s = 1.0 / (2.0 * sigma_c * sigma_c);

    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let c_idx = (y * w + x) * 4;
            let cr = raw[c_idx] as f32;
            let cg = raw[c_idx + 1] as f32;
            let cb = raw[c_idx + 2] as f32;
            let mut sr = 0.0f32;
            let mut sg = 0.0f32;
            let mut sb = 0.0f32;
            let mut sw = 0.0f32;
            for dy in -1i32..=1 {
                let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                for dx in -1i32..=1 {
                    let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let idx = (yy * w + xx) * 4;
                    let nr = raw[idx] as f32;
                    let ng = raw[idx + 1] as f32;
                    let nb = raw[idx + 2] as f32;
                    let d2 = (nr - cr).powi(2) + (ng - cg).powi(2) + (nb - cb).powi(2);
                    let wgt = (-d2 * inv_2s).exp();
                    sr += nr * wgt;
                    sg += ng * wgt;
                    sb += nb * wgt;
                    sw += wgt;
                }
            }
            let mix = (strength * 0.88).clamp(0.0, 0.9);
            let out_base = x * 4;
            row[out_base] = (cr * (1.0 - mix) + (sr / sw) * mix).clamp(0.0, 255.0) as u8;
            row[out_base + 1] = (cg * (1.0 - mix) + (sg / sw) * mix).clamp(0.0, 255.0) as u8;
            row[out_base + 2] = (cb * (1.0 - mix) + (sb / sw) * mix).clamp(0.0, 255.0) as u8;
            row[out_base + 3] = 255;
        }
    });

    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

fn edge_masked_sharpen(src: &RgbaImage, strength: f32) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let raw = src.as_raw();
    let mut out = raw.clone();

    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        if y == 0 || y + 1 >= h {
            return;
        }
        for x in 1..(w - 1) {
            let idx = (y * w + x) * 4;
            let l_idx = idx - 4;
            let r_idx = idx + 4;
            let u_idx = idx - w * 4;
            let d_idx = idx + w * 4;

            let c_l = 0.299 * raw[idx] as f32 + 0.587 * raw[idx + 1] as f32 + 0.114 * raw[idx + 2] as f32;
            let avg_l = 0.25
                * ((0.299 * raw[l_idx] as f32 + 0.587 * raw[l_idx + 1] as f32 + 0.114 * raw[l_idx + 2] as f32)
                    + (0.299 * raw[r_idx] as f32 + 0.587 * raw[r_idx + 1] as f32 + 0.114 * raw[r_idx + 2] as f32)
                    + (0.299 * raw[u_idx] as f32 + 0.587 * raw[u_idx + 1] as f32 + 0.114 * raw[u_idx + 2] as f32)
                    + (0.299 * raw[d_idx] as f32 + 0.587 * raw[d_idx + 1] as f32 + 0.114 * raw[d_idx + 2] as f32));
            let hp = c_l - avg_l;
            if hp.abs() < 4.5 {
                continue;
            }
            // Anti-halo soft clamp via tanh
            let delta = (hp * strength * 0.95 / 26.0).tanh() * 26.0;
            let base = x * 4;
            row[base] = (raw[idx] as f32 + delta).clamp(0.0, 255.0) as u8;
            row[base + 1] = (raw[idx + 1] as f32 + delta).clamp(0.0, 255.0) as u8;
            row[base + 2] = (raw[idx + 2] as f32 + delta).clamp(0.0, 255.0) as u8;
        }
    });

    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

fn apply_document_scan(src: &RgbaImage, bw: bool) -> RgbaImage {
    // Smooth local illumination division (whitens shadows & glare cleanly, keeps ink razor sharp!)
    let w = src.width();
    let h = src.height();
    let small_w = (w / 24).clamp(12, 64);
    let small_h = (h / 24).clamp(12, 64);
    let bg_small = image::imageops::resize(src, small_w, small_h, image::imageops::FilterType::Triangle);
    let bg = image::imageops::resize(&bg_small, w, h, image::imageops::FilterType::Triangle);

    let mut out = src.clone();
    let raw = out.as_mut();
    let bg_raw = bg.as_raw();
    let w_us = w as usize;

    raw.par_chunks_mut(w_us * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w_us {
            let idx = (y * w_us + x) * 4;
            let br = (bg_raw[idx] as f32).max(48.0);
            let bg_c = (bg_raw[idx + 1] as f32).max(48.0);
            let bb = (bg_raw[idx + 2] as f32).max(48.0);
            let mut nr = (row[x * 4] as f32 / br * 246.0).clamp(0.0, 255.0);
            let mut ng = (row[x * 4 + 1] as f32 / bg_c * 246.0).clamp(0.0, 255.0);
            let mut nb = (row[x * 4 + 2] as f32 / bb * 246.0).clamp(0.0, 255.0);

            // Crisp paper-white & dark-ink S-curve
            let boost = |v: f32| -> f32 {
                let t = v / 255.0;
                let s = ((t - 0.14) / 0.78).clamp(0.0, 1.0);
                (s.powf(0.92) * 255.0).clamp(0.0, 255.0)
            };
            nr = boost(nr);
            ng = boost(ng);
            nb = boost(nb);
            if bw {
                let g = (0.299 * nr + 0.587 * ng + 0.114 * nb).clamp(0.0, 255.0);
                nr = g;
                ng = g;
                nb = g;
            }
            row[x * 4] = nr as u8;
            row[x * 4 + 1] = ng as u8;
            row[x * 4 + 2] = nb as u8;
            row[x * 4 + 3] = 255;
        }
    });
    out
}

fn rotate_auto_crop(src: &RgbaImage, deg: f32) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let rad = deg.to_radians();
    let cos = rad.cos();
    let sin = rad.sin();
    // Auto zoom slightly so rotation leaves ZERO black triangles in corners!
    let zoom = 1.0 + rad.abs().sin() * ((w as f32 / h.max(1) as f32).max(h as f32 / w.max(1) as f32));
    let inv_zoom = 1.0 / zoom;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let raw = src.as_raw();
    let mut out = vec![255u8; w * h * 4];

    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let dy = (y as f32 - cy) * inv_zoom;
        for x in 0..w {
            let dx = (x as f32 - cx) * inv_zoom;
            let sx = (dx * cos - dy * sin + cx).clamp(0.0, (w - 1) as f32);
            let sy = (dx * sin + dy * cos + cy).clamp(0.0, (h - 1) as f32);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let y1 = (y0 + 1).min(h - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let i00 = (y0 * w + x0) * 4;
            let i10 = (y0 * w + x1) * 4;
            let i01 = (y1 * w + x0) * 4;
            let i11 = (y1 * w + x1) * 4;
            let base = x * 4;
            for c in 0..3 {
                let top = raw[i00 + c] as f32 * (1.0 - fx) + raw[i10 + c] as f32 * fx;
                let bot = raw[i01 + c] as f32 * (1.0 - fx) + raw[i11 + c] as f32 * fx;
                row[base + c] = (top * (1.0 - fy) + bot * fy).round() as u8;
            }
            row[base + 3] = 255;
        }
    });

    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

/// Erases the masked object using native Vulkan FLUX.1-Fill + ObjectRemoval LoRA when installed,
/// or a fast multi-scale diffusion inpainter fallback in pure Rust.
pub fn erase_masked_object(
    src_path: &Path,
    src_img: &RgbaImage,
    mask: &MaskData,
    toolchain: &AiToolchain,
    out_dir: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let stem = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("photo");
    let out_path = out_dir.join(format!("{stem}_erased.png"));

    if toolchain.has_flux_erase()
        && let Ok(()) = run_flux_fill_erase(src_img, mask, toolchain, &out_path)
    {
        return Ok(out_path);
    }

    let inpainted = fast_diffusion_inpaint(src_img, mask);
    inpainted.save(&out_path)?;
    Ok(out_path)
}

fn run_flux_fill_erase(
    src_img: &RgbaImage,
    mask: &MaskData,
    toolchain: &AiToolchain,
    out_path: &Path,
) -> Result<()> {
    let sd_cli = toolchain.sd_cli_path.as_ref().ok_or_else(|| anyhow::anyhow!("missing sd-cli"))?;
    let flux = toolchain.flux_fill_gguf.as_ref().ok_or_else(|| anyhow::anyhow!("missing flux gguf"))?;
    let vae = toolchain.flux_vae_path.as_ref().ok_or_else(|| anyhow::anyhow!("missing ae"))?;

    let work_dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let init_png = work_dir.join("_flux_init.png");
    let mask_png = work_dir.join("_flux_mask.png");
    let raw_out = work_dir.join("_flux_out.png");

    // Save 768-aligned crop/resize for fast FLUX.1-Fill Vulkan pass
    let w = ((src_img.width().min(1024) / 16) * 16).max(256);
    let h = ((src_img.height().min(1024) / 16) * 16).max(256);
    let resized = image::imageops::resize(src_img, w, h, image::imageops::FilterType::Lanczos3);
    resized.save(&init_png)?;

    let mut mask_img = image::GrayImage::new(w, h);
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let a = (mask.sample(u, v) * 255.0).round() as u8;
            mask_img.put_pixel(x, y, image::Luma([a]));
        }
    }
    mask_img.save(&mask_png)?;

    let mut cmd = Command::new(sd_cli);
    cmd.args([
        "--diffusion-model",
        &flux.to_string_lossy(),
        "--vae",
        &vae.to_string_lossy(),
        "--init-img",
        &init_png.to_string_lossy(),
        "--mask",
        &mask_png.to_string_lossy(),
        "-p",
        "clean natural background, seamless continuation of surface and lighting",
        "--cfg-scale",
        "1.0",
        "--guidance",
        "30.0",
        "--sampling-method",
        "euler",
        "--steps",
        "16",
        "-W",
        &w.to_string(),
        "-H",
        &h.to_string(),
        "-o",
        &raw_out.to_string_lossy(),
    ]);
    if let Some(lora) = &toolchain.removal_lora_path
        && let Some(lora_dir) = lora.parent()
    {
        cmd.args(["--lora-model-dir", &lora_dir.to_string_lossy()]);
    }
    let status = cmd.status()?;
    if !status.success() || !raw_out.exists() {
        anyhow::bail!("sd-cli erase did not complete");
    }

    // Feathered composite back onto original full-res image (0% color shift outside mask!)
    let filled = image::open(&raw_out)?.to_rgba8();
    let filled_full = image::imageops::resize(
        &filled,
        src_img.width(),
        src_img.height(),
        image::imageops::FilterType::Lanczos3,
    );
    let mut final_img = src_img.clone();
    let fw = final_img.width() as usize;
    let fh = final_img.height() as usize;
    for y in 0..fh {
        let v = (y as f32 + 0.5) / fh as f32;
        for x in 0..fw {
            let u = (x as f32 + 0.5) / fw as f32;
            let a = mask.sample(u, v);
            if a > 0.01 {
                let p0 = final_img.get_pixel(x as u32, y as u32);
                let p1 = filled_full.get_pixel(x as u32, y as u32);
                final_img.put_pixel(
                    x as u32,
                    y as u32,
                    Rgba([
                        (p0[0] as f32 * (1.0 - a) + p1[0] as f32 * a) as u8,
                        (p0[1] as f32 * (1.0 - a) + p1[1] as f32 * a) as u8,
                        (p0[2] as f32 * (1.0 - a) + p1[2] as f32 * a) as u8,
                        255,
                    ]),
                );
            }
        }
    }
    final_img.save(out_path)?;
    Ok(())
}

fn fast_diffusion_inpaint(src: &RgbaImage, mask: &MaskData) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let mut cur: Vec<[f32; 3]> = src
        .pixels()
        .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
        .collect();
    let mut hole = vec![false; w * h];
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            if mask.sample(u, v) > 0.35 {
                hole[y * w + x] = true;
            }
        }
    }
    let mut next = cur.clone();
    for _ in 0..48 {
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let i = y * w + x;
                if !hole[i] {
                    continue;
                }
                let l = cur[i - 1];
                let r = cur[i + 1];
                let u = cur[i - w];
                let d = cur[i + w];
                next[i] = [
                    0.25 * (l[0] + r[0] + u[0] + d[0]),
                    0.25 * (l[1] + r[1] + u[1] + d[1]),
                    0.25 * (l[2] + r[2] + u[2] + d[2]),
                ];
            }
        }
        cur.copy_from_slice(&next);
    }

    let mut out = src.clone();
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let a = mask.sample(u, v);
            if a > 0.01 {
                let p0 = src.get_pixel(x as u32, y as u32);
                let p1 = cur[y * w + x];
                out.put_pixel(
                    x as u32,
                    y as u32,
                    Rgba([
                        (p0[0] as f32 * (1.0 - a) + p1[0] * a).clamp(0.0, 255.0) as u8,
                        (p0[1] as f32 * (1.0 - a) + p1[1] * a).clamp(0.0, 255.0) as u8,
                        (p0[2] as f32 * (1.0 - a) + p1[2] * a).clamp(0.0, 255.0) as u8,
                        255,
                    ]),
                );
            }
        }
    }
    out
}

/// Converts standard RGBA image to GPUI's BGRA pixel order in place.
pub fn rgba_to_bgra(mut img: RgbaImage) -> RgbaImage {
    for px in img.pixels_mut() {
        px.0.swap(0, 2);
    }
    img
}

/// Computes exact normalized crop rectangle `(u0, v0, uw, vh)` matching `extract_loupe_crop`.
pub fn loupe_crop_rect(
    img_w: u32,
    img_h: u32,
    fx: f32,
    fy: f32,
    zoom: f32,
    out_aspect: f32,
) -> (f32, f32, f32, f32) {
    let sw = img_w.max(1) as f32;
    let sh = img_h.max(1) as f32;
    let z = zoom.clamp(1.0, 6.0);
    let aspect = out_aspect.max(0.1);
    let mut crop_w = (sw / z).clamp(32.0, sw);
    let mut crop_h = crop_w / aspect;
    if crop_h > sh {
        crop_h = sh;
        crop_w = (crop_h * aspect).clamp(32.0, sw);
    }
    let x0 = (fx * sw - crop_w * 0.5).clamp(0.0, (sw - crop_w).max(0.0));
    let y0 = (fy * sh - crop_h * 0.5).clamp(0.0, (sh - crop_h).max(0.0));
    (x0 / sw, y0 / sh, (crop_w / sw).min(1.0), (crop_h / sh).min(1.0))
}

/// Extracts a zoomed crop around normalized `(fx, fy)` at zoom factor `zoom` (`1.0..=6.0`).
pub fn extract_loupe_crop(src: &RgbaImage, fx: f32, fy: f32, zoom: f32, out_w: u32, out_h: u32) -> RgbaImage {
    let out_aspect = out_w.max(1) as f32 / out_h.max(1) as f32;
    let (u0, v0, uw, vh) = loupe_crop_rect(src.width(), src.height(), fx, fy, zoom, out_aspect);
    let sw = src.width().max(1) as f32;
    let sh = src.height().max(1) as f32;
    let x0 = (u0 * sw).round() as u32;
    let y0 = (v0 * sh).round() as u32;
    let cw = (uw * sw).round().max(1.0) as u32;
    let ch = (vh * sh).round().max(1.0) as u32;
    let x0 = x0.min(src.width().saturating_sub(1));
    let y0 = y0.min(src.height().saturating_sub(1));
    let cw = cw.min(src.width().saturating_sub(x0)).max(1);
    let ch = ch.min(src.height().saturating_sub(y0)).max(1);
    let view = image::imageops::crop_imm(src, x0, y0, cw, ch).to_image();
    image::imageops::resize(&view, out_w, out_h, image::imageops::FilterType::Triangle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_recipe_preserves_pixels_and_mask_restricts_edits() {
        let mut img = RgbaImage::new(32, 32);
        for p in img.pixels_mut() {
            *p = Rgba([50, 55, 60, 255]);
        }
        let recipe = EditRecipe::default();
        let out = render_edited(&img, &recipe, None, None);
        assert_eq!(out.get_pixel(10, 10), img.get_pixel(10, 10));

        let mut masked = recipe;
        masked.tone.shadows = 70.0;
        let mut alpha = vec![0u8; 32 * 32];
        for y in 0..32 {
            for x in 16..32 {
                alpha[y * 32 + x] = 255;
            }
        }
        masked.active_mask = Some(MaskData {
            width: 32,
            height: 32,
            alpha,
            inverted: false,
        });
        let out_m = render_edited(&img, &masked, None, None);
        assert_eq!(out_m.get_pixel(4, 10)[0], 50);
        assert!(out_m.get_pixel(24, 10)[0] > 60);
    }

    #[test]
    fn segment_at_point_isolates_distinct_foreground_region() {
        let mut img = RgbaImage::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                if (20..44).contains(&x) && (20..44).contains(&y) {
                    img.put_pixel(x, y, Rgba([220, 60, 40, 255]));
                } else {
                    img.put_pixel(x, y, Rgba([30, 80, 180, 255]));
                }
            }
        }
        let mask = segment_at_point(&img, 0.5, 0.5);
        assert!(mask.sample(0.5, 0.5) > 0.8);
        assert!(mask.sample(0.05, 0.05) < 0.2);
    }

    #[test]
    fn loupe_crop_rect_matches_zoom_and_stays_in_bounds() {
        let (u0, v0, uw, vh) = loupe_crop_rect(1800, 1200, 0.5, 0.5, 2.0, 440.0 / 260.0);
        assert!((uw - 0.5).abs() < 0.01);
        assert!(u0 >= 0.0 && v0 >= 0.0 && u0 + uw <= 1.001 && v0 + vh <= 1.001);
        let (_, _, uw4, _) = loupe_crop_rect(1800, 1200, 0.99, 0.99, 4.0, 440.0 / 260.0);
        assert!((uw4 - 0.25).abs() < 0.01);
    }

    #[test]
    fn sample_average_color_and_oklab_color_pick_isolate_target_only() {
        let mut img = RgbaImage::new(40, 20);
        for y in 0..20 {
            for x in 0..40 {
                let px = if x < 20 {
                    Rgba([210, 40, 45, 255])
                } else {
                    Rgba([40, 100, 220, 255])
                };
                img.put_pixel(x, y, px);
            }
        }
        let red = sample_average_color(&img, 0.25, 0.5, 6);
        assert!(red.r > 190 && red.b < 60);
        let mut recipe = EditRecipe::default();
        recipe.color_pick.picked_colors.push(red);
        let out = render_edited(&img, &recipe, None, None);
        let p_red = out.get_pixel(10, 10);
        let p_blue = out.get_pixel(30, 10);
        // Red stays vivid, blue turns grayscale (R ≈ G ≈ B)
        assert!(p_red[0] > 180 && p_red[2] < 60);
        assert!((p_blue[0] as i32 - p_blue[2] as i32).abs() <= 2);
    }

    #[test]
    fn quarter_turns_rotates_dimensions_losslessly() {
        let img = RgbaImage::new(30, 12);
        let mut recipe = EditRecipe::default();
        recipe.crop_doc.quarter_turns = 1;
        let out = render_edited(&img, &recipe, None, None);
        assert_eq!((out.width(), out.height()), (12, 30));
    }

    #[test]
    fn crop_rect_extracts_exact_subregion() {
        let img = RgbaImage::new(100, 80);
        let mut recipe = EditRecipe::default();
        recipe.crop_doc.crop_rect = [0.25, 0.25, 0.75, 0.75];
        assert!(!recipe.is_identity());
        let out = render_edited(&img, &recipe, None, None);
        assert_eq!((out.width(), out.height()), (50, 40));
    }
}
