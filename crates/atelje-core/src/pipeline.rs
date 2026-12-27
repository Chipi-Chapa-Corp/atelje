use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::io::{Cursor, Read};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use image::{ImageFormat, Rgba, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::{AiModelChoice, AiToolchain, ComputeBackend, VramProfile};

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

    pub fn sample_bicubic(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 || self.alpha.is_empty() {
            return 1.0;
        }
        #[inline]
        fn cr(t: f32, p0: f32, p1: f32, p2: f32, p3: f32) -> f32 {
            let t2 = t * t;
            let t3 = t2 * t;
            0.5 * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
        }
        let iw = self.width as isize;
        let ih = self.height as isize;
        let fx = u.clamp(0.0, 1.0) * (self.width - 1) as f32;
        let fy = v.clamp(0.0, 1.0) * (self.height - 1) as f32;
        let ix = fx.floor() as isize;
        let iy = fy.floor() as isize;
        let tx = fx - ix as f32;
        let ty = fy - iy as f32;
        let w = self.width as usize;
        let at = |x: isize, y: isize| -> f32 {
            let cx = x.clamp(0, iw - 1) as usize;
            let cy = y.clamp(0, ih - 1) as usize;
            self.alpha[cy * w + cx] as f32 * (1.0 / 255.0)
        };
        let mut rows = [0.0f32; 4];
        for (j, dy) in (-1..=2).enumerate() {
            let y = iy + dy;
            rows[j] = cr(
                tx,
                at(ix - 1, y),
                at(ix, y),
                at(ix + 1, y),
                at(ix + 2, y),
            );
        }
        let val = cr(ty, rows[0], rows[1], rows[2], rows[3]).clamp(0.0, 1.0);
        if self.inverted { 1.0 - val } else { val }
    }

    pub fn new_for_image(img_w: u32, img_h: u32) -> Self {
        let max_side = 1536.0f32;
        let sw = img_w.max(1) as f32;
        let sh = img_h.max(1) as f32;
        let scale = max_side / sw.max(sh);
        let w = (sw * scale).round().clamp(128.0, max_side) as u32;
        let h = (sh * scale).round().clamp(128.0, max_side) as u32;
        Self {
            width: w,
            height: h,
            alpha: vec![0; (w * h) as usize],
            inverted: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        if self.inverted {
            self.alpha.iter().all(|&a| a >= 250)
        } else {
            self.alpha.iter().all(|&a| a <= 5)
        }
    }

    pub fn union_with(&mut self, other: &MaskData, add: bool) {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return;
        }
        let target = if add ^ self.inverted { 255u8 } else { 0u8 };
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let om = other.sample(u, v);
                if om > 0.02 {
                    let idx = y * w + x;
                    let cur = self.alpha[idx] as f32;
                    let next = if target == 255 {
                        cur.max(om * 255.0)
                    } else {
                        cur * (1.0 - om)
                    };
                    self.alpha[idx] = next.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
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
                    let dist = d2.sqrt();
                    let cov = ((r - dist) / 1.5).clamp(0.0, 1.0);
                    let idx = (y * w + x) as usize;
                    let cur = self.alpha[idx] as f32;
                    let next = if target == 255 {
                        cur.max(cov * 255.0)
                    } else {
                        cur * (1.0 - cov)
                    };
                    self.alpha[idx] = next.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    pub fn apply_selection_stroke(&mut self, points: &[(f32, f32)], radius_norm: f32, add: bool) {
        if points.is_empty() || self.width == 0 || self.height == 0 {
            return;
        }
        let w = self.width as f32;
        let h = self.height as f32;
        let r_px = (radius_norm * w.min(h)).max(3.0);

        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        let mut path_len = 0.0f32;
        for (i, &(u, v)) in points.iter().enumerate() {
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
            if i > 0 {
                let du = u - points[i - 1].0;
                let dv = v - points[i - 1].1;
                path_len += (du * du + dv * dv).sqrt();
            }
        }

        let bbox_w = (max_u - min_u).max(0.0);
        let bbox_h = (max_v - min_v).max(0.0);
        let diag = (bbox_w * bbox_w + bbox_h * bbox_h).sqrt();
        let end_gap = if points.len() >= 2 {
            let a = points[0];
            let b = *points.last().unwrap();
            ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
        } else {
            1.0
        };
        let is_lasso_loop = points.len() >= 5
            && diag > 0.035
            && path_len > diag * 1.45
            && end_gap < (diag * 0.60).max(0.06);

        let target = if add ^ self.inverted { 255u8 } else { 0u8 };

        if is_lasso_loop {
            // Smooth Catmull-Rom spline subdivision + 4x4 supersampled anti-aliased polygon fill
            let raw: Vec<(f32, f32)> = points.iter().map(|&(u, v)| (u * w, v * h)).collect();
            let mut poly = Vec::with_capacity(raw.len() * 4);
            let rn = raw.len();
            for i in 0..rn {
                let p0 = raw[(i + rn - 1) % rn];
                let p1 = raw[i];
                let p2 = raw[(i + 1) % rn];
                let p3 = raw[(i + 2) % rn];
                let seg_len = ((p2.0 - p1.0).powi(2) + (p2.1 - p1.1).powi(2)).sqrt();
                let subdiv = (seg_len / 5.0).ceil().clamp(1.0, 8.0) as usize;
                for s in 0..subdiv {
                    let t = s as f32 / subdiv as f32;
                    let t2 = t * t;
                    let t3 = t2 * t;
                    let sx = 0.5
                        * ((2.0 * p1.0)
                            + (-p0.0 + p2.0) * t
                            + (2.0 * p0.0 - 5.0 * p1.0 + 4.0 * p2.0 - p3.0) * t2
                            + (-p0.0 + 3.0 * p1.0 - 3.0 * p2.0 + p3.0) * t3);
                    let sy = 0.5
                        * ((2.0 * p1.1)
                            + (-p0.1 + p2.1) * t
                            + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                            + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
                    poly.push((sx, sy));
                }
            }
            let y0 = ((min_v * h).floor() as isize - 2).max(0) as usize;
            let y1 = ((max_v * h).ceil() as usize + 2).min(self.height as usize - 1);
            let iw = self.width as usize;
            let mut xs = Vec::with_capacity(32);
            let mut row_cov = vec![0u8; iw];
            let pn = poly.len();
            for y in y0..=y1 {
                row_cov.fill(0);
                for sy in 0..4 {
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;
                    xs.clear();
                    for i in 0..pn {
                        let (x1, y1p) = poly[i];
                        let (x2, y2p) = poly[(i + 1) % pn];
                        if (y1p <= py && y2p > py) || (y2p <= py && y1p > py) {
                            let t = (py - y1p) / (y2p - y1p);
                            xs.push(x1 + t * (x2 - x1));
                        }
                    }
                    xs.sort_by(|a, b| a.total_cmp(b));
                    for [xa_f, xb_f] in xs.as_chunks::<2>().0 {
                        let xa = (xa_f.floor() as isize).max(0) as usize;
                        let xb = (xb_f.ceil() as usize).min(iw - 1);
                        for (x, cov_slot) in row_cov.iter_mut().enumerate().take(xb + 1).skip(xa) {
                            let fx = x as f32;
                            let mut hits = 0u8;
                            for sx in 0..4 {
                                let px = fx + (sx as f32 + 0.5) * 0.25;
                                if px >= *xa_f && px <= *xb_f {
                                    hits += 1;
                                }
                            }
                            *cov_slot = cov_slot.saturating_add(hits);
                        }
                    }
                }
                let row_off = y * iw;
                for (x, &hits) in row_cov.iter().enumerate() {
                    if hits > 0 {
                        let cov = (hits as f32 / 16.0).clamp(0.0, 1.0);
                        let idx = row_off + x;
                        let cur = self.alpha[idx] as f32;
                        let next = if target == 255 {
                            cur.max(cov * 255.0)
                        } else {
                            cur * (1.0 - cov)
                        };
                        self.alpha[idx] = next.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        } else {
            let step = (r_px * 0.35).max(1.0);
            for win in points.windows(2) {
                let (u0, v0) = win[0];
                let (u1, v1) = win[1];
                let dist_px = (((u1 - u0) * w).powi(2) + ((v1 - v0) * h).powi(2)).sqrt();
                let n = (dist_px / step).ceil().max(1.0) as usize;
                for i in 0..=n {
                    let t = i as f32 / n as f32;
                    self.paint_circle(u0 + (u1 - u0) * t, v0 + (v1 - v0) * t, radius_norm, add);
                }
            }
            if points.len() == 1 {
                self.paint_circle(points[0].0, points[0].1, radius_norm, add);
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

    pub fn dilated(&self, radius_norm: f32) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || self.alpha.is_empty() {
            return self.clone();
        }
        let r = ((w.max(h) as f32 * radius_norm).round() as usize).clamp(2, 32);
        let eff: Vec<u8> = if self.inverted {
            self.alpha.iter().map(|&a| 255 - a).collect()
        } else {
            self.alpha.clone()
        };
        let mut horiz = vec![0u8; w * h];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let x0 = x.saturating_sub(r);
                let x1 = (x + r).min(w - 1);
                let mut m = 0u8;
                for xx in x0..=x1 {
                    m = m.max(eff[row + xx]);
                }
                horiz[row + x] = m;
            }
        }
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let y0 = y.saturating_sub(r);
            let y1 = (y + r).min(h - 1);
            for x in 0..w {
                let mut m = 0u8;
                for yy in y0..=y1 {
                    m = m.max(horiz[yy * w + x]);
                }
                out[y * w + x] = m;
            }
        }
        Self {
            width: self.width,
            height: self.height,
            alpha: out,
            inverted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiEditKind {
    AutoFix,
    DeGlare,
    DeShadow,
    AiLight,
    AiRefine,
    AiDenoise,
    CustomPrompt,
}

impl AiEditKind {
    pub fn default_label(self) -> &'static str {
        match self {
            Self::AutoFix => "Auto Fix",
            Self::DeGlare => "De-glare",
            Self::DeShadow => "De-shadow",
            Self::AiLight => "AI Light",
            Self::AiRefine => "Refine",
            Self::AiDenoise => "Denoise",
            Self::CustomPrompt => "Prompt Edit",
        }
    }

    pub fn busy_label(self) -> &'static str {
        match self {
            Self::AutoFix => "Enhancing photo…",
            Self::DeGlare => "Removing glare…",
            Self::DeShadow => "Removing shadows…",
            Self::AiLight => "Balancing light…",
            Self::AiRefine => "Refining details…",
            Self::AiDenoise => "Cleaning noise…",
            Self::CustomPrompt => "Applying edit…",
        }
    }

    pub fn default_strength(self) -> f32 {
        match self {
            Self::AiLight => 0.90,
            Self::AutoFix
            | Self::DeGlare
            | Self::DeShadow
            | Self::AiRefine
            | Self::AiDenoise
            | Self::CustomPrompt => 1.0,
        }
    }

    pub fn default_prompt(self) -> &'static str {
        match self {
            Self::AutoFix => "Remove glare, haze, and digital noise, balance lighting naturally, and restore crisp detail while keeping the exact same scene, subjects, and authentic colors unchanged.",
            Self::DeGlare => "Remove reflections and glare from glass and shiny surfaces cleanly while keeping all text, textures, and exact original colors unchanged.",
            Self::DeShadow => "Remove harsh dark cast shadows so lighting is even natural daylight matching sunlit areas while keeping all objects, textures, text, and colors completely unchanged.",
            Self::AiLight => "Fix harsh lighting, atmospheric haze, and exposure naturally while preserving authentic realistic colors and every detail unchanged.",
            Self::AiRefine => "Upscale, fix quality, remove motion blur and digital noise, restore crisp natural sharpness while keeping exact same scene, subjects, text, and colors.",
            Self::AiDenoise => "Denoise, remove digital sensor noise and color grain cleanly, change nothing, keep exact same colors, lighting, sharp textures, and every detail completely identical.",
            Self::CustomPrompt => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiProgress {
    pub stage: String,
    pub fraction: f32,
}

#[derive(Debug, Clone, Default)]
pub struct AiCancelToken(Arc<AtomicBool>);

impl AiCancelToken {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone)]
pub enum AiRunOutcome {
    Completed { path: PathBuf, from_cache: bool },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiEditLayer {
    pub kind: AiEditKind,
    pub label: String,
    pub result_path: PathBuf,
    pub strength: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct EditRecipe {
    pub tone: ToneParams,
    pub color_pick: ColorPickParams,
    pub double_exp: DoubleExposureParams,
    pub crop_doc: CropDocParams,
    #[serde(skip)]
    pub active_mask: Option<MaskData>,
    #[serde(default)]
    pub erased_override: Option<PathBuf>,
    #[serde(default)]
    pub ai_layers: Vec<AiEditLayer>,
    #[serde(default, skip_serializing)]
    pub ai_edit: Option<AiEditLayer>,
}

impl EditRecipe {
    pub fn normalize_ai_layers(&mut self) {
        if let Some(legacy) = self.ai_edit.take()
            && !self.ai_layers.iter().any(|l| l.result_path == legacy.result_path)
        {
            self.ai_layers.push(legacy);
        }
    }

    pub fn active_ai_layers(&self) -> Vec<&AiEditLayer> {
        let mut out: Vec<&AiEditLayer> = self.ai_layers.iter().collect();
        if let Some(legacy) = &self.ai_edit
            && !out.iter().any(|l| l.result_path == legacy.result_path)
        {
            out.push(legacy);
        }
        out
    }

    pub fn is_identity(&self) -> bool {
        self.tone.is_identity()
            && !self.color_pick.is_active()
            && self.double_exp.overlay_path.is_none()
            && self.crop_doc.quarter_turns.is_multiple_of(4)
            && self.crop_doc.rotation_deg.abs() < 0.05
            && !self.crop_doc.has_crop()
            && self.crop_doc.doc_scan == DocScanMode::Off
            && self.erased_override.is_none()
            && self.ai_layers.iter().all(|a| a.strength < 0.005)
            && self.ai_edit.as_ref().is_none_or(|a| a.strength < 0.005)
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

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn rgb_to_oklab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);
    let l = (0.41222146 * lr + 0.53633255 * lg + 0.051445995 * lb)
        .max(0.0)
        .cbrt();
    let m = (0.2119035 * lr + 0.6806995 * lg + 0.10739696 * lb)
        .max(0.0)
        .cbrt();
    let s = (0.08830246 * lr + 0.28171885 * lg + 0.6299787 * lb)
        .max(0.0)
        .cbrt();
    (
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    )
}

fn oklab_to_rgb(l_in: f32, a_in: f32, b_in: f32) -> (f32, f32, f32) {
    let l = (l_in + 0.39633778 * a_in + 0.21580376 * b_in).powi(3);
    let m = (l_in - 0.10556135 * a_in - 0.06385417 * b_in).powi(3);
    let s = (l_in - 0.08948418 * a_in - 1.2914855 * b_in).powi(3);
    let r = 4.0767417 * l - 3.3077116 * m + 0.23096993 * s;
    let g = -1.268438 * l + 2.6097574 * m - 0.3413194 * s;
    let b = -0.004196086 * l - 0.7034186 * m + 1.7076147 * s;
    (linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b))
}

#[derive(Copy, Clone)]
struct GeoNode {
    cost: f32,
    idx: usize,
}

impl PartialEq for GeoNode {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.idx == other.idx
    }
}

impl Eq for GeoNode {}

impl PartialOrd for GeoNode {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for GeoNode {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other.cost.total_cmp(&self.cost)
    }
}

/// Interactive OKLab + Sobel edge-barrier geodesic object segmentation at normalized `(u, v)`.
/// Isolates objects cleanly even in low-light scenes (e.g., matte phone against dark background)
/// without L1 diamond artifacts, and fills enclosed interior holes (camera lenses, specular dots).
pub fn segment_at_point(src: &RgbaImage, u: f32, v: f32) -> MaskData {
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    let scale = (512.0 / sw.max(sh) as f32).min(1.0);
    let mw = (sw as f32 * scale).round().clamp(64.0, 512.0) as u32;
    let mh = (sh as f32 * scale).round().clamp(64.0, 512.0) as u32;
    let small = image::imageops::resize(src, mw, mh, image::imageops::FilterType::Triangle);

    let w = mw as usize;
    let h = mh as usize;
    let n = w * h;
    let sx = ((u.clamp(0.0, 1.0)) * (w - 1) as f32).round() as usize;
    let sy = ((v.clamp(0.0, 1.0)) * (h - 1) as f32).round() as usize;

    let raw = small.as_raw();
    let mut lab = vec![[0.0f32; 3]; n];
    for (i, dst) in lab.iter_mut().enumerate() {
        let p = i * 4;
        let (l, a, b) = rgb_to_oklab(
            raw[p] as f32 / 255.0,
            raw[p + 1] as f32 / 255.0,
            raw[p + 2] as f32 / 255.0,
        );
        *dst = [l, a, b];
    }

    // Sobel edge gradient in perceptual OKLab (catches subtle specular/bezel edges even in dark scenes)
    let mut edge = vec![0.0f32; n];
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let mut mag2 = 0.0f32;
            for c in 0..3 {
                let weight = if c == 0 { 1.0 } else { 1.4 };
                let tl = lab[(y - 1) * w + (x - 1)][c];
                let tc = lab[(y - 1) * w + x][c];
                let tr = lab[(y - 1) * w + (x + 1)][c];
                let ml = lab[y * w + (x - 1)][c];
                let mr = lab[y * w + (x + 1)][c];
                let bl = lab[(y + 1) * w + (x - 1)][c];
                let bc = lab[(y + 1) * w + x][c];
                let br = lab[(y + 1) * w + (x + 1)][c];
                let gx = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
                let gy = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);
                let g = (gx * gx + gy * gy).sqrt() * 0.25 * weight;
                mag2 += g * g;
            }
            edge[y * w + x] = mag2.sqrt();
        }
    }

    // Seed OKLab mean & local texture std in 7x7 patch around click
    let mut seed = [0.0f32; 3];
    let mut cnt = 0.0f32;
    let mut patch = Vec::with_capacity(49);
    for dy in -3isize..=3 {
        let yy = (sy as isize + dy).clamp(0, h as isize - 1) as usize;
        for dx in -3isize..=3 {
            let xx = (sx as isize + dx).clamp(0, w as isize - 1) as usize;
            let v = lab[yy * w + xx];
            seed[0] += v[0];
            seed[1] += v[1];
            seed[2] += v[2];
            patch.push(v);
            cnt += 1.0;
        }
    }
    seed[0] /= cnt;
    seed[1] /= cnt;
    seed[2] /= cnt;

    let lab_dist = |a: [f32; 3], b: [f32; 3]| -> f32 {
        let dl = a[0] - b[0];
        let da = (a[1] - b[1]) * 1.6;
        let db = (a[2] - b[2]) * 1.6;
        (dl * dl + da * da + db * db).sqrt()
    };

    let seed_var = (patch
        .iter()
        .map(|&v| lab_dist(v, seed).powi(2))
        .sum::<f32>()
        / cnt)
        .sqrt()
        .clamp(0.012, 0.09);

    let max_color_seed = (0.095 + seed_var * 1.9).clamp(0.11, 0.24);
    let edge_wall = (0.048 + seed_var * 0.7).clamp(0.055, 0.14);
    let diag = ((w * w + h * h) as f32).sqrt().max(1.0);
    let max_cost = 0.48f32;
    let max_pixels = (n * 38) / 100;

    let mut dist = vec![f32::INFINITY; n];
    let mut heap = BinaryHeap::new();
    let start_idx = sy * w + sx;
    dist[start_idx] = 0.0;
    heap.push(GeoNode {
        cost: 0.0,
        idx: start_idx,
    });

    let mut alpha = vec![0u8; n];
    let mut selected = 0usize;
    const NEIGHBORS: [(isize, isize, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, std::f32::consts::SQRT_2),
        (1, -1, std::f32::consts::SQRT_2),
        (-1, 1, std::f32::consts::SQRT_2),
        (1, 1, std::f32::consts::SQRT_2),
    ];

    while let Some(GeoNode { cost, idx }) = heap.pop() {
        if cost > dist[idx] || cost > max_cost {
            continue;
        }
        if alpha[idx] == 255 {
            continue;
        }
        alpha[idx] = 255;
        selected += 1;
        if selected >= max_pixels {
            break;
        }

        let cx = (idx % w) as isize;
        let cy = (idx / w) as isize;
        let c_lab = lab[idx];
        for &(dx, dy, step_len) in &NEIGHBORS {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                continue;
            }
            let nidx = ny as usize * w + nx as usize;
            if alpha[nidx] == 255 {
                continue;
            }
            let n_lab = lab[nidx];
            let d_seed = lab_dist(n_lab, seed);
            if d_seed > max_color_seed * 1.45 {
                continue;
            }
            let d_step = lab_dist(n_lab, c_lab);
            let e = edge[nidx].max(edge[idx] * 0.5);
            if e > edge_wall && d_seed > max_color_seed * 0.55 {
                continue;
            }
            let spatial = step_len / diag;
            let step_cost = spatial * 0.45
                + (d_step / max_color_seed) * 0.22 * step_len
                + (d_seed / max_color_seed).powi(2) * 0.045 * step_len
                + (e / edge_wall).powi(2) * 0.24 * step_len;
            let next_cost = cost + step_cost;
            if next_cost < dist[nidx] && next_cost <= max_cost {
                dist[nidx] = next_cost;
                heap.push(GeoNode {
                    cost: next_cost,
                    idx: nidx,
                });
            }
        }
    }

    // Fill enclosed interior holes (e.g. camera lenses or highlights inside a selected object)
    let mut exterior = vec![false; n];
    let mut bq = VecDeque::new();
    for x in 0..w {
        for &y in &[0, h - 1] {
            let i = y * w + x;
            if alpha[i] == 0 && !exterior[i] {
                exterior[i] = true;
                bq.push_back(i);
            }
        }
    }
    for y in 0..h {
        for &x in &[0, w - 1] {
            let i = y * w + x;
            if alpha[i] == 0 && !exterior[i] {
                exterior[i] = true;
                bq.push_back(i);
            }
        }
    }
    while let Some(i) = bq.pop_front() {
        let x = i % w;
        let y = i / w;
        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0 && ny >= 0 && nx < w as isize && ny < h as isize {
                let ni = ny as usize * w + nx as usize;
                if alpha[ni] == 0 && !exterior[ni] {
                    exterior[ni] = true;
                    bq.push_back(ni);
                }
            }
        }
    }
    for i in 0..n {
        if !exterior[i] {
            alpha[i] = 255;
        }
    }

    // Crisp 1px morphological closing without blurry widening
    let closed = dilate_mask(&alpha, w, h, 1);
    let closed = erode_mask(&closed, w, h, 1);

    MaskData {
        width: mw,
        height: mh,
        alpha: closed,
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

/// Applies the full non-destructive EditRecipe onto `src` (RGB/RGBA) and returns processed RGBA.
pub fn render_edited(
    src: &RgbaImage,
    recipe: &EditRecipe,
    overlay: Option<&RgbaImage>,
    ai_images: &HashMap<PathBuf, Arc<RgbaImage>>,
    show_mask_tint: Option<u32>,
) -> RgbaImage {
    let mut base = src.clone();
    for layer in recipe.active_ai_layers() {
        if layer.strength > 0.005
            && let Some(ai_img) = ai_images.get(&layer.result_path)
        {
            base = blend_ai_layer(&base, ai_img, layer.strength.clamp(0.0, 1.0));
        }
    }

    let mut img = match recipe.crop_doc.quarter_turns % 4 {
        1 => image::imageops::rotate90(&base),
        2 => image::imageops::rotate180(&base),
        3 => image::imageops::rotate270(&base),
        _ => base,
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

    // 1. Optional resolution-independent edge-preserving chroma + luma denoise (mask-aware!)
    if recipe.tone.denoise > 1.0 {
        img = edge_preserving_denoise(
            &img,
            (recipe.tone.denoise / 100.0).clamp(0.0, 1.0),
            recipe.active_mask.as_ref(),
        );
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

                // Hi-res subpixel-antialiased modern selection: subtle frosted tint + razor-thin 1.25px luminous hairline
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
                    let gx = (m_r - m_l) * 0.5;
                    let gy = (m_d - m_u) * 0.5;
                    let grad = (gx * gx + gy * gy).sqrt();
                    let signed_px = if grad > 1e-4 {
                        (m_c - 0.5) / grad
                    } else if m_c >= 0.5 {
                        10.0
                    } else {
                        -10.0
                    };

                    // Subtle modern glass shimmer inside selection (gentle cool-iridescent veil)
                    let inside = (signed_px + 0.5).clamp(0.0, 1.0);
                    if inside > 0.001 {
                        let diag_sheen = 0.5 + 0.5 * ((u * 5.0 + v * 4.0).sin());
                        let fill_a = inside * (0.14 + 0.05 * diag_sheen);
                        let sr = 0.62 * tr + 0.38 * (0.70 + 0.16 * diag_sheen);
                        let sg = 0.62 * tg + 0.38 * (0.80 + 0.12 * (1.0 - diag_sheen));
                        let sb = 0.62 * tb + 0.38 * 1.0;
                        r = r * (1.0 - fill_a) + sr * fill_a;
                        g = g * (1.0 - fill_a) + sg * fill_a;
                        b = b * (1.0 - fill_a) + sb * fill_a;
                    }

                    // Hairline outer contrast shadow (1.5px outside edge) so white hairline pops on bright skies
                    if signed_px < 0.0 && signed_px > -2.4 {
                        let sh = ((2.4 + signed_px) / 2.4).powi(2) * 0.34;
                        r *= 1.0 - sh;
                        g *= 1.0 - sh;
                        b *= 1.0 - sh;
                    }

                    // Razor-thin subpixel-antialiased 1.2px luminous hairline right on the 0.5 contour
                    let edge_dist = signed_px.abs();
                    if edge_dist < 1.35 {
                        let rim = (1.0 - ((edge_dist - 0.35).max(0.0) / 1.0)).clamp(0.0, 1.0);
                        let a = rim * rim * 0.92;
                        r = r * (1.0 - a) + 0.98 * a;
                        g = g * (1.0 - a) + 0.99 * a;
                        b = b * (1.0 - a) + 1.00 * a;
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

/// O(N) sliding-window Guided Filter (He et al.): filters `p` guided by luminance `g` in time
/// completely independent of `radius`, eliminating color blotches with zero edge bleed or halos.
fn guided_filter_f32(p: &[f32], g: &[f32], w: usize, h: usize, radius: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    let mean_g = box_blur_f32(g, w, h, radius);
    let mean_p = box_blur_f32(p, w, h, radius);
    let mut gg = vec![0.0f32; n];
    let mut gp = vec![0.0f32; n];
    gg.par_iter_mut()
        .zip(gp.par_iter_mut())
        .enumerate()
        .for_each(|(i, (o_gg, o_gp))| {
            let gv = g[i];
            *o_gg = gv * gv;
            *o_gp = gv * p[i];
        });
    let mean_gg = box_blur_f32(&gg, w, h, radius);
    let mean_gp = box_blur_f32(&gp, w, h, radius);

    let mut a = vec![0.0f32; n];
    let mut b = vec![0.0f32; n];
    a.par_iter_mut()
        .zip(b.par_iter_mut())
        .enumerate()
        .for_each(|(i, (oa, ob))| {
            let mg = mean_g[i];
            let mp = mean_p[i];
            let var_g = (mean_gg[i] - mg * mg).max(0.0);
            let cov_gp = mean_gp[i] - mg * mp;
            let av = cov_gp / (var_g + eps);
            *oa = av;
            *ob = mp - av * mg;
        });
    let mean_a = box_blur_f32(&a, w, h, radius);
    let mean_b = box_blur_f32(&b, w, h, radius);
    let mut out = vec![0.0f32; n];
    out.par_iter_mut().enumerate().for_each(|(i, dst)| {
        *dst = mean_a[i] * g[i] + mean_b[i];
    });
    out
}

fn edge_preserving_denoise(
    src: &RgbaImage,
    strength: f32,
    mask: Option<&MaskData>,
) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let n = w * h;
    if n == 0 {
        return src.clone();
    }
    let raw = src.as_raw();

    let mut y_ch = vec![0.0f32; n];
    let mut cb_ch = vec![0.0f32; n];
    let mut cr_ch = vec![0.0f32; n];
    y_ch.par_iter_mut()
        .zip(cb_ch.par_iter_mut())
        .zip(cr_ch.par_iter_mut())
        .enumerate()
        .for_each(|(i, ((yc, cbc), crc))| {
            let p = i * 4;
            let r = raw[p] as f32;
            let g = raw[p + 1] as f32;
            let b = raw[p + 2] as f32;
            *yc = 0.299 * r + 0.587 * g + 0.114 * b;
            *cbc = -0.168736 * r - 0.331264 * g + 0.5 * b;
            *crc = 0.5 * r - 0.418688 * g - 0.081312 * b;
        });

    let max_dim = w.max(h) as f32;
    let r_luma = ((max_dim / 640.0).round() as isize).clamp(1, 2);
    let r_chroma = ((max_dim / 140.0).round() as usize).clamp(3, 12);
    let sigma_y = 14.0 + strength * 38.0;
    let inv_2sy = 1.0 / (2.0 * sigma_y * sigma_y);

    // Precomputed 256-entry Gaussian LUT eliminates 100% of transcendental exp() calls in the inner loop!
    let mut lut = [0.0f32; 256];
    for (d, slot) in lut.iter_mut().enumerate() {
        let df = d as f32;
        *slot = (-(df * df) * inv_2sy).exp();
    }

    // Fast LUT-based separable edge-preserving bilateral pass for luminance
    let mut tmp = vec![0.0f32; n];
    let mut y_clean = vec![0.0f32; n];
    tmp.par_chunks_mut(w).enumerate().for_each(|(row_y, out_row)| {
        let off = row_y * w;
        for (x, cell) in out_row.iter_mut().enumerate() {
            let cy = y_ch[off + x];
            let mut acc = 0.0f32;
            let mut sw = 0.0f32;
            for dx in -r_luma..=r_luma {
                let xx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let ny = y_ch[off + xx];
                let d = ((ny - cy).abs() as usize).min(255);
                let wgt = lut[d];
                acc += ny * wgt;
                sw += wgt;
            }
            *cell = acc / sw.max(1e-5);
        }
    });
    y_clean.par_chunks_mut(w).enumerate().for_each(|(row_y, out_row)| {
        let off = row_y * w;
        for (x, cell) in out_row.iter_mut().enumerate() {
            let cy = y_ch[off + x];
            let mut acc = 0.0f32;
            let mut sw = 0.0f32;
            for dy in -r_luma..=r_luma {
                let yy = (row_y as isize + dy).clamp(0, h as isize - 1) as usize;
                let idx = yy * w + x;
                let d = ((y_ch[idx] - cy).abs() as usize).min(255);
                let wgt = lut[d];
                acc += tmp[idx] * wgt;
                sw += wgt;
            }
            *cell = acc / sw.max(1e-5);
        }
    });

    // O(N) luma-guided chroma denoiser (radius-independent, crushes color blotches with zero color shift!)
    let eps_c = (18.0 + strength * 50.0).powi(2);
    let cb_clean = guided_filter_f32(&cb_ch, &y_ch, w, h, r_chroma, eps_c);
    let cr_clean = guided_filter_f32(&cr_ch, &y_ch, w, h, r_chroma, eps_c);

    let y_mix = (strength * 0.88).clamp(0.0, 0.92);
    let c_mix = (strength * 1.25).clamp(0.0, 0.98);

    let mut out = vec![255u8; n * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h.max(1) as f32;
        for x in 0..w {
            let i = y * w + x;
            let m = mask
                .map(|mk| mk.sample((x as f32 + 0.5) / w.max(1) as f32, v))
                .unwrap_or(1.0);
            let ym = y_mix * m;
            let cm = c_mix * m;
            let yf = y_ch[i] * (1.0 - ym) + y_clean[i] * ym;
            let cbf = cb_ch[i] * (1.0 - cm) + cb_clean[i] * cm;
            let crf = cr_ch[i] * (1.0 - cm) + cr_clean[i] * cm;
            let r = (yf + 1.402 * crf).clamp(0.0, 255.0);
            let g = (yf - 0.344136 * cbf - 0.714136 * crf).clamp(0.0, 255.0);
            let b = (yf + 1.772 * cbf).clamp(0.0, 255.0);
            let o = x * 4;
            row[o] = r.round() as u8;
            row[o + 1] = g.round() as u8;
            row[o + 2] = b.round() as u8;
            row[o + 3] = 255;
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

fn blend_ai_layer(src: &RgbaImage, ai: &RgbaImage, strength: f32) -> RgbaImage {
    let ai_sized = if ai.width() == src.width() && ai.height() == src.height() {
        std::borrow::Cow::Borrowed(ai)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            ai,
            src.width(),
            src.height(),
            image::imageops::FilterType::Triangle,
        ))
    };
    if strength >= 0.995 {
        return ai_sized.into_owned();
    }
    let w = src.width() as usize;
    let h = src.height() as usize;
    let s_raw = src.as_raw();
    let a_raw = ai_sized.as_raw();
    let mut out = vec![255u8; w * h * 4];
    let inv = 1.0 - strength;
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let row_off = y * w * 4;
        for x in 0..w {
            let i = row_off + x * 4;
            let o = x * 4;
            row[o] = (s_raw[i] as f32 * inv + a_raw[i] as f32 * strength).round() as u8;
            row[o + 1] = (s_raw[i + 1] as f32 * inv + a_raw[i + 1] as f32 * strength).round() as u8;
            row[o + 2] = (s_raw[i + 2] as f32 * inv + a_raw[i + 2] as f32 * strength).round() as u8;
            row[o + 3] = 255;
        }
    });
    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

fn configure_sd_env(cmd: &mut Command, exe: &Path, backend: ComputeBackend) {
    if let Some(dir) = exe.parent() {
        let mut ld_parts = vec![dir.to_string_lossy().into_owned()];
        if backend == ComputeBackend::Rocm {
            let rocm_lib = dir.join("rocm_lib");
            if rocm_lib.is_dir() {
                ld_parts.push(rocm_lib.to_string_lossy().into_owned());
                let tensile = rocm_lib.join("rocblas/library");
                if tensile.is_dir() {
                    cmd.env("ROCBLAS_TENSILE_LIBPATH", tensile);
                }
                let hipblaslt = rocm_lib.join("hipblaslt/tensilelite");
                if hipblaslt.is_dir() {
                    cmd.env("HIPBLASLT_TENSILE_LIBPATH", hipblaslt);
                }
            }
            cmd.env("HIP_VISIBLE_DEVICES", "0");
        } else if backend == ComputeBackend::Vulkan {
            cmd.env("GGML_VK_ALLOW_GRAPHICS_QUEUE", "1");
        }
        if let Ok(prev) = std::env::var("LD_LIBRARY_PATH")
            && !prev.is_empty()
        {
            ld_parts.push(prev);
        }
        cmd.env("LD_LIBRARY_PATH", ld_parts.join(":"));
    }
}

pub fn compute_mask_crop_rect(
    img_w: u32,
    img_h: u32,
    mask: &MaskData,
) -> Option<(u32, u32, u32, u32)> {
    if img_w < 576 || img_h < 576 {
        return None;
    }
    let mw = mask.width as usize;
    let mh = mask.height as usize;
    if mw == 0 || mh == 0 {
        return None;
    }
    let mut min_x = mw;
    let mut max_x = 0usize;
    let mut min_y = mh;
    let mut max_y = 0usize;
    let mut count = 0usize;
    for y in 0..mh {
        for x in 0..mw {
            let raw = mask.alpha[y * mw + x];
            let a = if mask.inverted { 255 - raw } else { raw };
            if a > 16 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                count += 1;
            }
        }
    }
    if count == 0 {
        return None;
    }
    let u0 = min_x as f32 / mw as f32;
    let u1 = (max_x + 1) as f32 / mw as f32;
    let v0 = min_y as f32 / mh as f32;
    let v1 = (max_y + 1) as f32 / mh as f32;
    let bw = (u1 - u0) * img_w as f32;
    let bh = (v1 - v0) * img_h as f32;
    if (bw * bh) / (img_w as f32 * img_h as f32) > 0.36 {
        return None;
    }
    let cx = ((u0 + u1) * 0.5) * img_w as f32;
    let cy = ((v0 + v1) * 0.5) * img_h as f32;
    let crop_w = (bw * 2.6).max(512.0).min(img_w as f32).round() as u32;
    let crop_h = (bh * 2.6).max(512.0).min(img_h as f32).round() as u32;
    if (crop_w as u64 * crop_h as u64) * 100 > (img_w as u64 * img_h as u64) * 72 {
        return None;
    }
    let x0 = (cx - crop_w as f32 * 0.5)
        .clamp(0.0, (img_w - crop_w) as f32)
        .round() as u32;
    let y0 = (cy - crop_h as f32 * 0.5)
        .clamp(0.0, (img_h - crop_h) as f32)
        .round() as u32;
    Some((x0, y0, crop_w, crop_h))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let clean = input.split_once(',').map_or(input, |(_, rhs)| rhs);
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for byte in clean.bytes() {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => anyhow::bail!("invalid base64 byte"),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

const QWEN21_TURBO_SIGMAS: [f32; 9] = [
    1.0, 0.978_453, 0.954_18, 0.926_626, 0.895_08, 0.845_148, 0.704_534, 0.414_568, 0.0,
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct SdServerKey {
    server_bin: PathBuf,
    backend: ComputeBackend,
    ai_model: AiModelChoice,
    diffusion_model: PathBuf,
    llm: PathBuf,
    llm_vision: Option<PathBuf>,
    vae: PathBuf,
    vram_profile: VramProfile,
}

struct SdServerHandle {
    key: SdServerKey,
    port: u16,
    child: Child,
}

impl SdServerHandle {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static WARM_SD_SERVER: OnceLock<Mutex<Option<SdServerHandle>>> = OnceLock::new();

fn warm_server_slot() -> &'static Mutex<Option<SdServerHandle>> {
    WARM_SD_SERVER.get_or_init(|| Mutex::new(None))
}

pub fn shutdown_ai_server() {
    if let Ok(mut guard) = warm_server_slot().lock()
        && let Some(mut handle) = guard.take()
    {
        handle.stop();
    }
}

fn ensure_warm_sd_server(
    key: SdServerKey,
    cancel: &AiCancelToken,
    on_progress: &(dyn Fn(AiProgress) + Send + Sync),
) -> Result<Option<u16>> {
    let mut guard = warm_server_slot()
        .lock()
        .map_err(|_| anyhow::anyhow!("sd-server lock poisoned"))?;
    if let Some(handle) = guard.as_mut() {
        if handle.key == key && handle.is_alive() {
            return Ok(Some(handle.port));
        }
        handle.stop();
        *guard = None;
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);

    on_progress(AiProgress {
        stage: "Preparing engine…".into(),
        fraction: 0.08,
    });

    let is_qwen21 = key.ai_model == AiModelChoice::QwenImage21Turbo;
    let is_fibo2 = key.ai_model == AiModelChoice::Fibo2EditTurbo;
    let is_convrot = key
        .diffusion_model
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.contains("convrot"));
    let needs_offload = !is_convrot
        && (key.vram_profile.offload_to_cpu()
            || (is_qwen21 && !matches!(key.vram_profile, VramProfile::Pro | VramProfile::Monster)));
    let te_on_cpu = is_convrot && !matches!(key.vram_profile, VramProfile::Pro | VramProfile::Monster);

    let mut cmd = Command::new(&key.server_bin);
    configure_sd_env(&mut cmd, &key.server_bin, key.backend);
    cmd.args([
        "--listen-ip",
        "127.0.0.1",
        "--listen-port",
        &port.to_string(),
        "--diffusion-model",
        &key.diffusion_model.to_string_lossy(),
        "--vae",
        &key.vae.to_string_lossy(),
        "--llm",
        &key.llm.to_string_lossy(),
        "--attn-type",
        "flash",
        "--vae-tiling",
        "--conditioning-cache-size",
        "32",
        "--weight-residency-ttl",
        &key.vram_profile.weight_residency_ttl().to_string(),
    ]);
    if let Some(vis) = &key.llm_vision {
        cmd.args(["--llm_vision", &vis.to_string_lossy()]);
    }
    if is_qwen21 {
        cmd.args(["--model-args", "qwen_image_2_1_prefix_cache_type=q8_0"]);
    }
    if is_fibo2 && !is_convrot && !needs_offload && key.backend == ComputeBackend::Rocm {
        cmd.args(["--linear-type", "dit=i8"]);
    }
    if te_on_cpu {
        cmd.args(["--backend", "te=cpu"]);
    }
    if (key.vram_profile.eager_load() || is_convrot) && !needs_offload {
        cmd.arg("--eager-load");
    }
    if needs_offload {
        cmd.arg("--offload-to-cpu");
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn()?;

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            anyhow::bail!("warm sd-server exited during startup");
        }
        if let Ok(resp) = client.get(&url).send()
            && resp.status().is_success()
        {
            *guard = Some(SdServerHandle { key, port, child });
            return Ok(Some(port));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    let _ = child.kill();
    let _ = child.wait();
    anyhow::bail!("warm sd-server startup timed out");
}

struct WarmGenParams<'a> {
    key: SdServerKey,
    ref_img: &'a RgbaImage,
    prompt: &'a str,
    action_label: &'a str,
    w: u32,
    h: u32,
    steps: u32,
    cancel: &'a AiCancelToken,
    on_progress: &'a (dyn Fn(AiProgress) + Send + Sync),
}

pub fn parse_sd_server_progress(
    st: &serde_json::Value,
    action_label: &str,
    default_steps: u32,
    elapsed_secs: f32,
    prev_frac: f32,
) -> AiProgress {
    let prog = st.get("progress");
    let stage_raw = prog
        .and_then(|p| p.get("stage"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let completed = prog
        .and_then(|p| p.get("completed").or_else(|| p.get("step")))
        .or_else(|| st.pointer("/preview/step"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let total = prog
        .and_then(|p| p.get("total").or_else(|| p.get("steps")))
        .or_else(|| st.pointer("/preview/total_steps"))
        .and_then(|v| v.as_u64())
        .unwrap_or(default_steps as u64)
        .max(1) as u32;

    let time_curve = |start: f32, span: f32, tau: f32| -> f32 {
        start + span * (1.0 - (-elapsed_secs.max(0.0) / tau).exp())
    };

    let (stage, raw_frac) = if stage_raw.contains("decode") || stage_raw.contains("saving") {
        ("Finishing image…".to_string(), time_curve(0.90, 0.06, 2.5))
    } else if stage_raw.contains("load") || stage_raw.contains("queue") {
        ("Preparing engine…".to_string(), time_curve(0.08, 0.10, 4.0))
    } else if stage_raw.contains("prompt") || stage_raw.contains("condition") || stage_raw.contains("text") {
        ("Understanding scene…".to_string(), time_curve(0.16, 0.18, 5.0))
    } else if stage_raw.contains("encode") && !stage_raw.contains("prompt") {
        ("Reading image…".to_string(), time_curve(0.12, 0.10, 3.0))
    } else if completed > 0 {
        let step_ratio = (completed.min(total) as f32) / (total as f32);
        let frac = 0.34 + step_ratio * 0.56;
        let lbl = if completed >= total {
            "Finishing image…".to_string()
        } else {
            action_label.to_string()
        };
        (lbl, frac)
    } else if stage_raw.contains("sampl") || stage_raw.contains("generat") || stage_raw.contains("denois") {
        (action_label.to_string(), time_curve(0.32, 0.48, 16.0))
    } else {
        (action_label.to_string(), time_curve(0.14, 0.72, 18.0))
    };

    AiProgress {
        stage,
        fraction: raw_frac.max(prev_frac).clamp(0.05, 0.96),
    }
}

fn run_flux2_via_warm_server(params: WarmGenParams<'_>) -> Result<Option<RgbaImage>> {
    let WarmGenParams {
        key,
        ref_img,
        prompt,
        action_label,
        w,
        h,
        steps,
        cancel,
        on_progress,
    } = params;
    let is_qwen21 = key.ai_model == AiModelChoice::QwenImage21Turbo;
    let Some(port) = ensure_warm_sd_server(key, cancel, on_progress)? else {
        return Ok(None);
    };
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(ref_img.clone())
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)?;
    let img_b64 = base64_encode(&png_bytes);

    let custom_sigmas: Vec<f32> = if is_qwen21 && steps == 8 {
        QWEN21_TURBO_SIGMAS.to_vec()
    } else {
        Vec::new()
    };
    let payload = serde_json::json!({
        "prompt": prompt,
        "width": w,
        "height": h,
        "seed": 42,
        "ref_images": [img_b64],
        "sample_params": {
            "sample_method": "euler",
            "sample_steps": steps,
            "custom_sigmas": custom_sigmas,
            "guidance": { "txt_cfg": 1.0 }
        },
        "output_format": "png"
    });

    on_progress(AiProgress {
        stage: action_label.to_string(),
        fraction: 0.12,
    });

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let submit_url = format!("http://127.0.0.1:{port}/sdcpp/v1/img_gen");
    let sub_bytes = client
        .post(&submit_url)
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(&payload)?)
        .send()?
        .error_for_status()?
        .bytes()?;
    let sub: serde_json::Value = serde_json::from_slice(&sub_bytes)?;
    let job_id = sub
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("sd-server returned no job id"))?
        .to_string();

    let poll_url = format!("http://127.0.0.1:{port}/sdcpp/v1/jobs/{job_id}");
    let cancel_url = format!("http://127.0.0.1:{port}/sdcpp/v1/jobs/{job_id}/cancel");
    let mut cancel_sent = false;
    let started = Instant::now();
    let mut last_frac = 0.12f32;

    loop {
        if cancel.is_cancelled() && !cancel_sent {
            cancel_sent = true;
            let _ = client.post(&cancel_url).send();
        }
        let st_bytes = client
            .get(&poll_url)
            .send()?
            .error_for_status()?
            .bytes()?;
        let st: serde_json::Value = serde_json::from_slice(&st_bytes)?;
        let status = st.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let prog = parse_sd_server_progress(
            &st,
            action_label,
            steps,
            started.elapsed().as_secs_f32(),
            last_frac,
        );
        last_frac = prog.fraction;
        on_progress(prog);

        match status {
            "completed" => {
                if cancel.is_cancelled() {
                    return Ok(None);
                }
                let result = st
                    .get("result")
                    .ok_or_else(|| anyhow::anyhow!("sd-server completed without result"))?;
                let first = result
                    .get("data")
                    .or_else(|| result.get("images"))
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .ok_or_else(|| anyhow::anyhow!("sd-server result contained no images"))?;
                let b64 = first
                    .get("b64_json")
                    .and_then(|v| v.as_str())
                    .or_else(|| first.as_str())
                    .ok_or_else(|| anyhow::anyhow!("sd-server image missing base64 payload"))?;
                let decoded = base64_decode(b64)?;
                let img = image::load_from_memory(&decoded)?.to_rgba8();
                return Ok(Some(img));
            }
            "cancelled" => return Ok(None),
            "failed" => {
                let err = st
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown sd-server error");
                anyhow::bail!("sd-server job failed: {err}");
            }
            _ => std::thread::sleep(Duration::from_millis(80)),
        }
    }
}

fn percentile_f32(vals: &mut [f32], q: f32) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let idx = ((vals.len() - 1) as f32 * q.clamp(0.0, 1.0)).round() as usize;
    vals[idx]
}

fn box_blur_f32(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0f32; w * h];
    let mut out = vec![0.0f32; w * h];
    let r = radius as isize;
    let diam = (2 * radius + 1) as f32;
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let srow = &src[y * w..(y + 1) * w];
        let mut acc = 0.0f32;
        for dx in -r..=r {
            acc += srow[dx.clamp(0, w as isize - 1) as usize];
        }
        row[0] = acc / diam;
        for (x, cell) in row.iter_mut().enumerate().skip(1) {
            let add_x = (x as isize + r).min(w as isize - 1) as usize;
            let rem_x = (x as isize - 1 - r).max(0) as usize;
            acc += srow[add_x] - srow[rem_x];
            *cell = acc / diam;
        }
    });
    let inv_diam = 1.0 / diam;
    let mut col_acc = vec![0.0f32; w];
    for dy in -r..=r {
        let yy = dy.clamp(0, h as isize - 1) as usize;
        let trow = &tmp[yy * w..(yy + 1) * w];
        for x in 0..w {
            col_acc[x] += trow[x];
        }
    }
    for y in 0..h {
        let orow = &mut out[y * w..(y + 1) * w];
        for x in 0..w {
            orow[x] = col_acc[x] * inv_diam;
        }
        let add_y = (y as isize + 1 + r).min(h as isize - 1) as usize;
        let rem_y = (y as isize - r).max(0) as usize;
        let arow = &tmp[add_y * w..(add_y + 1) * w];
        let rrow = &tmp[rem_y * w..(rem_y + 1) * w];
        for x in 0..w {
            col_acc[x] += arow[x] - rrow[x];
        }
    }
    out
}

/// Anchors a generative glare/shadow edit back to the original image's exact white balance and
/// exposure using genuinely untouched pixels, and blends through a smooth change mask so untouched
/// regions remain pixel-identical to the full-resolution source.
pub fn apply_oklab_color_anchor(
    src: &RgbaImage,
    gen_img: &RgbaImage,
    is_shadow: bool,
) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let gen_full = if gen_img.width() == src.width() && gen_img.height() == src.height() {
        std::borrow::Cow::Borrowed(gen_img)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            gen_img,
            src.width(),
            src.height(),
            image::imageops::FilterType::Lanczos3,
        ))
    };

    let n = w * h;
    let s_raw = src.as_raw();
    let g_raw = gen_full.as_raw();

    let mut src_lab = vec![[0.0f32; 3]; n];
    let mut gen_lab = vec![[0.0f32; 3]; n];
    src_lab.par_iter_mut().enumerate().for_each(|(i, dst)| {
        let p = i * 4;
        let (l, a, b) = rgb_to_oklab(
            s_raw[p] as f32 / 255.0,
            s_raw[p + 1] as f32 / 255.0,
            s_raw[p + 2] as f32 / 255.0,
        );
        *dst = [l, a, b];
    });
    gen_lab.par_iter_mut().enumerate().for_each(|(i, dst)| {
        let p = i * 4;
        let (l, a, b) = rgb_to_oklab(
            g_raw[p] as f32 / 255.0,
            g_raw[p + 1] as f32 / 255.0,
            g_raw[p + 2] as f32 / 255.0,
        );
        *dst = [l, a, b];
    });

    // Subsample up to ~40k pixels for ultra-fast robust median/IQR estimation
    let step = (n / 40_000).max(1);
    let mut unchanged_idx = Vec::new();
    let mut fallback_idx = Vec::new();
    let mut sampled_total = 0usize;
    for i in (0..n).step_by(step) {
        sampled_total += 1;
        let sl = src_lab[i][0];
        let dl = (gen_lab[i][0] - sl).abs();
        if is_shadow {
            if sl > 0.28 && dl < 0.12 {
                unchanged_idx.push(i);
            }
            if sl > 0.20 {
                fallback_idx.push(i);
            }
        } else {
            if sl > 0.10 && sl < 0.85 {
                fallback_idx.push(i);
                if dl < 0.10 {
                    unchanged_idx.push(i);
                }
            }
        }
    }

    let unchanged_ratio = unchanged_idx.len() as f32 / sampled_total.max(1) as f32;
    let anchor_l = unchanged_ratio >= 0.06;
    let anchor_idx = if anchor_l {
        unchanged_idx
    } else if !fallback_idx.is_empty() {
        fallback_idx
    } else {
        (0..n).step_by(step).collect()
    };

    let mut mx = [0.0f32; 3];
    let mut my = [0.0f32; 3];
    let mut gain = [1.0f32; 3];
    for ch in 0..3 {
        if ch == 0 && !anchor_l {
            continue;
        }
        let mut xs: Vec<f32> = anchor_idx.iter().map(|&i| gen_lab[i][ch]).collect();
        let mut ys: Vec<f32> = anchor_idx.iter().map(|&i| src_lab[i][ch]).collect();
        mx[ch] = percentile_f32(&mut xs, 0.5);
        my[ch] = percentile_f32(&mut ys, 0.5);
        let mut dx: Vec<f32> = xs.iter().map(|&v| (v - mx[ch]).abs()).collect();
        let mut dy: Vec<f32> = ys.iter().map(|&v| (v - my[ch]).abs()).collect();
        let sx = percentile_f32(&mut dx, 0.75) + 1e-4;
        let sy = percentile_f32(&mut dy, 0.75) + 1e-4;
        gain[ch] = if ch == 0 {
            (sy / sx).clamp(0.88, 1.12)
        } else {
            (sy / sx).clamp(0.75, 1.20)
        };
    }

    let mut anchored = vec![[0.0f32; 3]; n];
    let mut raw_change = vec![0.0f32; n];
    anchored
        .par_iter_mut()
        .zip(raw_change.par_iter_mut())
        .enumerate()
        .for_each(|(i, (anc, chg))| {
            let s = src_lab[i];
            let g = gen_lab[i];
            let al = if anchor_l {
                (g[0] - mx[0]) * gain[0] + my[0]
            } else {
                g[0]
            };
            let aa = (g[1] - mx[1]) * gain[1] + my[1];
            let ab = (g[2] - mx[2]) * gain[2] + my[2];
            *anc = [al, aa, ab];
            let dc = ((aa - s[1]).powi(2) + (ab - s[2]).powi(2)).sqrt();
            *chg = if is_shadow {
                (al - s[0]).max(0.0) + 0.35 * dc
            } else {
                (al - s[0]).abs() + 1.2 * dc
            };
        });

    let blur_r = ((w.max(h) as f32 / 220.0).round() as usize).clamp(2, 12);
    let smooth_1 = box_blur_f32(&raw_change, w, h, blur_r);
    let smooth_2 = box_blur_f32(&smooth_1, w, h, blur_r);

    let mut out = vec![255u8; n * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let i = y * w + x;
            let m = ((smooth_2[i] - 0.015) / 0.055).clamp(0.0, 1.0);
            let o = x * 4;
            if m < 0.002 {
                row[o] = s_raw[i * 4];
                row[o + 1] = s_raw[i * 4 + 1];
                row[o + 2] = s_raw[i * 4 + 2];
                row[o + 3] = 255;
            } else {
                let s = src_lab[i];
                let a = anchored[i];
                let (r, g, b) = oklab_to_rgb(
                    s[0] + (a[0] - s[0]) * m,
                    s[1] + (a[1] - s[1]) * m,
                    s[2] + (a[2] - s[2]) * m,
                );
                row[o] = (r * 255.0).round() as u8;
                row[o + 1] = (g * 255.0).round() as u8;
                row[o + 2] = (b * 255.0).round() as u8;
                row[o + 3] = 255;
            }
        }
    });

    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

/// Locks global OKLab exposure and white balance of `gen_img` to `src` without reverting
/// pixel-level denoising changes (ideal for neural denoising where every pixel is cleaned).
pub fn apply_oklab_global_color_match(src: &RgbaImage, gen_img: &RgbaImage) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let n = w * h;
    let gen_full = if gen_img.width() == src.width() && gen_img.height() == src.height() {
        std::borrow::Cow::Borrowed(gen_img)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            gen_img,
            src.width(),
            src.height(),
            image::imageops::FilterType::Lanczos3,
        ))
    };

    let s_raw = src.as_raw();
    let g_raw = gen_full.as_raw();
    let step = (n / 40_000).max(1);
    let mut xs = [Vec::new(), Vec::new(), Vec::new()];
    let mut ys = [Vec::new(), Vec::new(), Vec::new()];
    for i in (0..n).step_by(step) {
        let p = i * 4;
        let (sl, sa, sb) = rgb_to_oklab(
            s_raw[p] as f32 / 255.0,
            s_raw[p + 1] as f32 / 255.0,
            s_raw[p + 2] as f32 / 255.0,
        );
        let (gl, ga, gb) = rgb_to_oklab(
            g_raw[p] as f32 / 255.0,
            g_raw[p + 1] as f32 / 255.0,
            g_raw[p + 2] as f32 / 255.0,
        );
        xs[0].push(gl);
        xs[1].push(ga);
        xs[2].push(gb);
        ys[0].push(sl);
        ys[1].push(sa);
        ys[2].push(sb);
    }

    let mut mx = [0.0f32; 3];
    let mut my = [0.0f32; 3];
    let mut gain = [1.0f32; 3];
    for ch in 0..3 {
        mx[ch] = percentile_f32(&mut xs[ch], 0.5);
        my[ch] = percentile_f32(&mut ys[ch], 0.5);
        let mut dx: Vec<f32> = xs[ch].iter().map(|&v| (v - mx[ch]).abs()).collect();
        let mut dy: Vec<f32> = ys[ch].iter().map(|&v| (v - my[ch]).abs()).collect();
        let sx = percentile_f32(&mut dx, 0.75) + 1e-4;
        let sy = percentile_f32(&mut dy, 0.75) + 1e-4;
        gain[ch] = (sy / sx).clamp(0.85, 1.15);
    }

    let mut out = vec![255u8; n * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let off = y * w * 4;
        for x in 0..w {
            let p = off + x * 4;
            let (gl, ga, gb) = rgb_to_oklab(
                g_raw[p] as f32 / 255.0,
                g_raw[p + 1] as f32 / 255.0,
                g_raw[p + 2] as f32 / 255.0,
            );
            let (r, g, b) = oklab_to_rgb(
                ((gl - mx[0]) * gain[0] + my[0]).clamp(0.0, 1.0),
                (ga - mx[1]) * gain[1] + my[1],
                (gb - mx[2]) * gain[2] + my[2],
            );
            let o = x * 4;
            row[o] = (r * 255.0).round() as u8;
            row[o + 1] = (g * 255.0).round() as u8;
            row[o + 2] = (b * 255.0).round() as u8;
            row[o + 3] = 255;
        }
    });

    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

/// Transfers semantic lighting, haze removal, and white-balance corrections from a lower-resolution
/// AI edit onto the full-resolution source while preserving 100% of original high-frequency detail
/// (faces, text, stonework, foliage) in OKLab.
pub fn apply_detail_preserving_light_transfer(
    src_full: &RgbaImage,
    gen_img: &RgbaImage,
) -> RgbaImage {
    let w = src_full.width() as usize;
    let h = src_full.height() as usize;
    let gw = gen_img.width().max(1);
    let gh = gen_img.height().max(1);

    // Downscale original to the AI working size, compute smooth OKLab lighting/color delta there,
    // then upsample that smooth delta to full resolution so original micro-detail is 100% preserved!
    let src_small = if src_full.width() == gw && src_full.height() == gh {
        std::borrow::Cow::Borrowed(src_full)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            src_full,
            gw,
            gh,
            image::imageops::FilterType::Lanczos3,
        ))
    };

    let sw = gw as usize;
    let sh = gh as usize;
    let sn = sw * sh;
    let ss_raw = src_small.as_raw();
    let g_raw = gen_img.as_raw();

    let mut d_l = vec![0.0f32; sn];
    let mut d_a = vec![0.0f32; sn];
    let mut d_b = vec![0.0f32; sn];
    d_l.par_iter_mut()
        .zip(d_a.par_iter_mut())
        .zip(d_b.par_iter_mut())
        .enumerate()
        .for_each(|(i, ((dl, da), db))| {
            let p = i * 4;
            let (sl, sa, sb) = rgb_to_oklab(
                ss_raw[p] as f32 / 255.0,
                ss_raw[p + 1] as f32 / 255.0,
                ss_raw[p + 2] as f32 / 255.0,
            );
            let (gl, ga, gb) = rgb_to_oklab(
                g_raw[p] as f32 / 255.0,
                g_raw[p + 1] as f32 / 255.0,
                g_raw[p + 2] as f32 / 255.0,
            );
            *dl = gl - sl;
            *da = ga - sa;
            *db = gb - sb;
        });

    // Lightly smooth delta (radius=2 at ~896px) to suppress diffusion micro-jitter while keeping
    // sharp region boundaries (sky/building, face/background).
    let d_l = box_blur_f32(&d_l, sw, sh, 2);
    let d_a = box_blur_f32(&d_a, sw, sh, 2);
    let d_b = box_blur_f32(&d_b, sw, sh, 2);

    let full_raw = src_full.as_raw();
    let mut out = vec![255u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) / h.max(1) as f32 * sh as f32 - 0.5)
            .clamp(0.0, (sh.saturating_sub(1)) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;

        for x in 0..w {
            let fx = ((x as f32 + 0.5) / w.max(1) as f32 * sw as f32 - 0.5)
                .clamp(0.0, (sw.saturating_sub(1)) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;

            let i00 = y0 * sw + x0;
            let i10 = y0 * sw + x1;
            let i01 = y1 * sw + x0;
            let i11 = y1 * sw + x1;
            let bilerp = |arr: &[f32]| -> f32 {
                let top = arr[i00] + (arr[i10] - arr[i00]) * tx;
                let bot = arr[i01] + (arr[i11] - arr[i01]) * tx;
                top + (bot - top) * ty
            };

            let p = (y * w + x) * 4;
            let (sl, sa, sb) = rgb_to_oklab(
                full_raw[p] as f32 / 255.0,
                full_raw[p + 1] as f32 / 255.0,
                full_raw[p + 2] as f32 / 255.0,
            );
            let (r, g, b) = oklab_to_rgb(
                (sl + bilerp(&d_l)).clamp(0.0, 1.0),
                sa + bilerp(&d_a),
                sb + bilerp(&d_b),
            );
            let o = x * 4;
            row[o] = (r * 255.0).round() as u8;
            row[o + 1] = (g * 255.0).round() as u8;
            row[o + 2] = (b * 255.0).round() as u8;
            row[o + 3] = 255;
        }
    });

    RgbaImage::from_raw(src_full.width(), src_full.height(), out)
        .unwrap_or_else(|| src_full.clone())
}

/// Aligns a generated crop's Oklab (L, a, b) color and exposure to match the exact surrounding
/// unmasked border pixels of `orig`, eliminating tonal seams and color drift inside masked edits.
pub fn align_oklab_to_mask_border(
    orig: &RgbaImage,
    generated: &RgbaImage,
    mask: &MaskData,
    crop_rect: Option<(u32, u32, u32, u32)>,
    full_w: u32,
    full_h: u32,
) -> RgbaImage {
    let w = orig.width();
    let h = orig.height();
    let gen_rs = if generated.width() == w && generated.height() == h {
        generated.clone()
    } else {
        image::imageops::resize(generated, w, h, image::imageops::FilterType::Lanczos3)
    };
    let (cx, cy) = crop_rect.map_or((0, 0), |(x, y, _, _)| (x, y));
    let fw = full_w.max(1) as f32;
    let fh = full_h.max(1) as f32;
    let stride = ((w * h) / 60_000).max(1) as usize;

    let mut gl = Vec::with_capacity(2048);
    let mut ga = Vec::with_capacity(2048);
    let mut gb = Vec::with_capacity(2048);
    let mut sl = Vec::with_capacity(2048);
    let mut sa = Vec::with_capacity(2048);
    let mut sb = Vec::with_capacity(2048);

    let s_raw = orig.as_raw();
    let g_raw = gen_rs.as_raw();
    let total_px = (w as usize) * (h as usize);
    for idx in (0..total_px).step_by(stride) {
        let x = (idx % w as usize) as u32;
        let y = (idx / w as usize) as u32;
        let u = (cx + x) as f32 / fw;
        let v = (cy + y) as f32 / fh;
        // Sample unmasked reference pixels outside the soft feather edge
        if mask.sample(u, v) < 0.04 {
            let off = idx * 4;
            let (l0, a0, b0) = rgb_to_oklab(
                s_raw[off] as f32 / 255.0,
                s_raw[off + 1] as f32 / 255.0,
                s_raw[off + 2] as f32 / 255.0,
            );
            let (l1, a1, b1) = rgb_to_oklab(
                g_raw[off] as f32 / 255.0,
                g_raw[off + 1] as f32 / 255.0,
                g_raw[off + 2] as f32 / 255.0,
            );
            sl.push(l0);
            sa.push(a0);
            sb.push(b0);
            gl.push(l1);
            ga.push(a1);
            gb.push(b1);
        }
    }
    if sl.len() < 48 {
        return gen_rs;
    }

    let fit_channel = |mut gv: Vec<f32>, mut sv: Vec<f32>, lo: f32, hi: f32| -> (f32, f32, f32) {
        let mg = percentile_f32(&mut gv, 0.5);
        let ms = percentile_f32(&mut sv, 0.5);
        let mut dg: Vec<f32> = gv.iter().map(|v| (v - mg).abs()).collect();
        let mut ds: Vec<f32> = sv.iter().map(|v| (v - ms).abs()).collect();
        let sg = percentile_f32(&mut dg, 0.75) + 1e-4;
        let ss = percentile_f32(&mut ds, 0.75) + 1e-4;
        (mg, ms, (ss / sg).clamp(lo, hi))
    };

    let (mgl, msl, kl) = fit_channel(gl, sl, 0.85, 1.18);
    let (mga, msa, ka) = fit_channel(ga, sa, 0.80, 1.25);
    let (mgb, msb, kb) = fit_channel(gb, sb, 0.80, 1.25);

    let mut out = vec![255u8; total_px * 4];
    out.par_chunks_mut(w as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let row_off = y * w as usize * 4;
            for x in 0..w as usize {
                let i = row_off + x * 4;
                let o = x * 4;
                let (l, a, b) = rgb_to_oklab(
                    g_raw[i] as f32 / 255.0,
                    g_raw[i + 1] as f32 / 255.0,
                    g_raw[i + 2] as f32 / 255.0,
                );
                let nl = ((l - mgl) * kl + msl).clamp(0.0, 1.0);
                let na = (a - mga) * ka + msa;
                let nb = (b - mgb) * kb + msb;
                let (r, g, bl) = oklab_to_rgb(nl, na, nb);
                row[o] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 2] = (bl.clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 3] = 255;
            }
        });
    RgbaImage::from_raw(w, h, out).unwrap_or(gen_rs)
}

fn composite_through_mask(src: &RgbaImage, edited: &RgbaImage, mask: &MaskData) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let s_raw = src.as_raw();
    let e_raw = edited.as_raw();
    let mut out = vec![255u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h.max(1) as f32;
        let row_off = y * w * 4;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w.max(1) as f32;
            let a = mask.sample(u, v);
            let i = row_off + x * 4;
            let o = x * 4;
            if a <= 0.005 {
                row[o] = s_raw[i];
                row[o + 1] = s_raw[i + 1];
                row[o + 2] = s_raw[i + 2];
                row[o + 3] = 255;
            } else {
                let inv = 1.0 - a;
                row[o] = (s_raw[i] as f32 * inv + e_raw[i] as f32 * a).round() as u8;
                row[o + 1] = (s_raw[i + 1] as f32 * inv + e_raw[i + 1] as f32 * a).round() as u8;
                row[o + 2] = (s_raw[i + 2] as f32 * inv + e_raw[i + 2] as f32 * a).round() as u8;
                row[o + 3] = 255;
            }
        }
    });
    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Computes a deterministic content-addressed cache key for an AI operation (image + tool + prompt + mask).
pub fn compute_ai_cache_key(
    src_img: &RgbaImage,
    tag: &str,
    prompt: &str,
    mask: Option<&MaskData>,
) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    h = fnv1a_update(h, b"atelje_ai_v2");
    h = fnv1a_update(h, tag.as_bytes());
    h = fnv1a_update(h, &[0]);
    h = fnv1a_update(h, prompt.trim().as_bytes());
    h = fnv1a_update(h, &src_img.width().to_le_bytes());
    h = fnv1a_update(h, &src_img.height().to_le_bytes());
    let raw = src_img.as_raw();
    let stride = ((raw.len() / 4) / 2048).max(1) * 4;
    let mut i = 0;
    while i + 3 < raw.len() {
        h = fnv1a_update(h, &raw[i..i + 3]);
        i += stride;
    }
    if let Some(m) = mask {
        h = fnv1a_update(h, &[1, u8::from(m.inverted)]);
        h = fnv1a_update(h, &m.width.to_le_bytes());
        h = fnv1a_update(h, &m.height.to_le_bytes());
        h = fnv1a_update(h, &m.alpha);
    } else {
        h = fnv1a_update(h, &[0]);
    }
    h
}

pub fn ai_cache_path(
    out_dir: &Path,
    src_path: &Path,
    src_img: &RgbaImage,
    tag: &str,
    prompt: &str,
    mask: Option<&MaskData>,
) -> PathBuf {
    let stem = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("photo");
    let hash = compute_ai_cache_key(src_img, tag, prompt, mask);
    out_dir
        .join("cache")
        .join(format!("{stem}_{tag}_{hash:016x}.png"))
}

/// Parses a single `sd-cli` stdout/stderr line into a clean `(stage, fraction)` update.
pub fn parse_sd_cli_progress_line(
    line: &str,
    expected_steps: u32,
    action_label: &str,
) -> Option<AiProgress> {
    let l = line.trim();
    if l.is_empty() {
        return None;
    }
    if l.contains("loaded Vulkan backend") || l.contains("loaded ROCm") {
        return Some(AiProgress {
            stage: "Preparing engine…".into(),
            fraction: 0.08,
        });
    }
    if l.contains("using VAE") {
        return Some(AiProgress {
            stage: "Reading image…".into(),
            fraction: 0.14,
        });
    }
    if l.contains("vae_encode completed") {
        return Some(AiProgress {
            stage: "Understanding scene…".into(),
            fraction: 0.24,
        });
    }
    if l.contains("encode_prompt completed") {
        return Some(AiProgress {
            stage: action_label.to_string(),
            fraction: 0.34,
        });
    }
    if l.contains("sampling started:") {
        let _ = expected_steps;
        return Some(AiProgress {
            stage: action_label.to_string(),
            fraction: 0.38,
        });
    }
    if l.contains("sample completed") {
        return Some(AiProgress {
            stage: "Finishing image…".into(),
            fraction: 0.90,
        });
    }
    if l.contains("vae_decode completed") {
        return Some(AiProgress {
            stage: "Refining full-res…".into(),
            fraction: 0.95,
        });
    }
    if l.starts_with('|')
        && l.contains("s/it")
        && let Some((_, tail)) = l.rsplit_once('|')
    {
        let token = tail.split_whitespace().next()?;
        if let Some((cur_s, tot_s)) = token.split_once('/')
            && let (Ok(cur), Ok(tot)) = (cur_s.parse::<u32>(), tot_s.parse::<u32>())
            && tot > 0
        {
            let frac = 0.38 + (cur.min(tot) as f32 / tot as f32) * 0.52;
            return Some(AiProgress {
                stage: action_label.to_string(),
                fraction: frac,
            });
        }
    }
    None
}

fn run_sd_cli_streaming(
    mut cmd: Command,
    expected_steps: u32,
    action_label: &str,
    cancel: &AiCancelToken,
    on_progress: &(dyn Fn(AiProgress) + Send + Sync),
) -> Result<bool> {
    if cancel.is_cancelled() {
        return Ok(false);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let err_tail = Arc::new(std::sync::Mutex::new(String::new()));

    let mut handles = Vec::new();
    for stream in [
        stdout.map(|s| Box::new(s) as Box<dyn Read + Send>),
        stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tail_ref = Arc::clone(&err_tail);
        let (tx_line, rx_line) = std::sync::mpsc::channel::<String>();
        let reader = std::thread::spawn(move || {
            let mut s = stream;
            let mut byte = [0u8; 1];
            let mut buf = Vec::with_capacity(256);
            while let Ok(1) = s.read(&mut byte) {
                if byte[0] == b'\n' || byte[0] == b'\r' {
                    if !buf.is_empty() {
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        if let Ok(mut guard) = tail_ref.lock() {
                            guard.push_str(&line);
                            guard.push('\n');
                            if guard.len() > 1200 {
                                let cut = guard.len() - 800;
                                guard.drain(..cut);
                            }
                        }
                        let _ = tx_line.send(line);
                        buf.clear();
                    }
                } else if buf.len() < 1024 {
                    buf.push(byte[0]);
                }
            }
        });
        handles.push((reader, rx_line));
    }

    let mut last_frac = 0.0f32;
    let status = loop {
        for (_, rx) in &handles {
            while let Ok(line) = rx.try_recv() {
                if let Some(mut prog) =
                    parse_sd_cli_progress_line(&line, expected_steps, action_label)
                    && prog.fraction >= last_frac - 0.01
                {
                    last_frac = prog.fraction.max(last_frac);
                    prog.fraction = last_frac;
                    on_progress(prog);
                }
            }
        }
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            for (h, _) in handles {
                let _ = h.join();
            }
            return Ok(false);
        }
        if let Some(st) = child.try_wait()? {
            break st;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    for (h, rx) in handles {
        let _ = h.join();
        while let Ok(line) = rx.try_recv() {
            if let Some(prog) = parse_sd_cli_progress_line(&line, expected_steps, action_label)
                && prog.fraction >= last_frac
            {
                last_frac = prog.fraction;
                on_progress(prog);
            }
        }
    }

    if cancel.is_cancelled() {
        return Ok(false);
    }
    if !status.success() {
        let tail = err_tail.lock().map(|g| g.clone()).unwrap_or_default();
        let short: String = tail
            .chars()
            .rev()
            .take(240)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        anyhow::bail!("sd-cli failed: {short}");
    }
    Ok(true)
}

pub struct AiEditRequest<'a> {
    pub src_path: &'a Path,
    pub src_img: &'a RgbaImage,
    pub kind: AiEditKind,
    pub custom_prompt: Option<&'a str>,
    pub mask: Option<&'a MaskData>,
    pub toolchain: &'a AiToolchain,
    pub vram_profile: VramProfile,
    pub backend: ComputeBackend,
    pub ai_model: AiModelChoice,
    pub warm_ai_server: bool,
    pub out_dir: &'a Path,
    pub cancel: &'a AiCancelToken,
    pub on_progress: &'a (dyn Fn(AiProgress) + Send + Sync),
}

pub fn run_flux2_ai_edit(req: AiEditRequest<'_>) -> Result<AiRunOutcome> {
    run_flux2_ai_edit_inner(req, None, None)
}

fn run_flux2_ai_edit_inner(
    req: AiEditRequest<'_>,
    composite_base: Option<&RgbaImage>,
    composite_mask: Option<&MaskData>,
) -> Result<AiRunOutcome> {
    let AiEditRequest {
        src_path,
        src_img,
        kind,
        custom_prompt,
        mask,
        toolchain,
        vram_profile,
        backend,
        ai_model,
        warm_ai_server,
        out_dir,
        cancel,
        on_progress,
    } = req;
    let tag_base = match kind {
        AiEditKind::AutoFix => "autofix",
        AiEditKind::DeGlare => "deglare",
        AiEditKind::DeShadow => "deshadow",
        AiEditKind::AiLight => "ailight",
        AiEditKind::AiRefine => "refine",
        AiEditKind::AiDenoise => "aidenoise",
        AiEditKind::CustomPrompt => "prompt",
    };
    let effective_model = if toolchain.has_model(ai_model) {
        ai_model
    } else if toolchain.has_model(AiModelChoice::Fibo2EditTurbo) {
        AiModelChoice::Fibo2EditTurbo
    } else if toolchain.has_model(AiModelChoice::Flux2Klein4B) {
        AiModelChoice::Flux2Klein4B
    } else {
        AiModelChoice::QwenImage21Turbo
    };
    let is_fibo2 = effective_model == AiModelChoice::Fibo2EditTurbo;
    let is_qwen21 = effective_model == AiModelChoice::QwenImage21Turbo;
    let tag = if is_fibo2 {
        format!("fibo2_{tag_base}")
    } else if is_qwen21 {
        format!("q21_{tag_base}")
    } else {
        tag_base.to_string()
    };
    let prompt = match custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p,
        None => kind.default_prompt(),
    };

    let cache_path = ai_cache_path(out_dir, src_path, src_img, &tag, prompt, mask);
    if cache_path.is_file() {
        return Ok(AiRunOutcome::Completed {
            path: cache_path,
            from_cache: true,
        });
    }

    let resolved_backend = toolchain.resolve_backend(backend);
    let flux2 = toolchain
        .diffusion_model_for(effective_model, vram_profile, resolved_backend)
        .ok_or_else(|| anyhow::anyhow!("AI diffusion weights not found"))?;
    let (llm, llm_vision, vae) = if is_fibo2 {
        (
            toolchain
                .fibo2_llm_gguf
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Qwen3-VL-4B GGUF not found"))?,
            toolchain.fibo2_mmproj_gguf.clone(),
            toolchain
                .fibo2_vae_path
                .as_ref()
                .or(toolchain.flux2_vae_path.as_ref())
                .ok_or_else(|| anyhow::anyhow!("Fibo 2.0 / FLUX.2 VAE not found"))?,
        )
    } else if is_qwen21 {
        (
            toolchain
                .qwen21_llm_gguf
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Qwen3-VL-8B GGUF not found"))?,
            toolchain.qwen21_mmproj_gguf.clone(),
            toolchain
                .qwen21_vae_path
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Qwen Image 2.1 VAE not found"))?,
        )
    } else {
        (
            toolchain
                .flux2_llm_gguf
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Qwen3-4B GGUF text encoder not found"))?,
            None,
            toolchain
                .flux2_vae_path
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("FLUX.2 VAE not found"))?,
        )
    };

    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_final = out_dir.join(format!("_{tag}_tmp_{nonce}.png"));

    let action_label = kind.busy_label();
    on_progress(AiProgress {
        stage: action_label.into(),
        fraction: 0.04,
    });

    let crop_rect = mask.and_then(|m| compute_mask_crop_rect(src_img.width(), src_img.height(), m));
    let work_src: RgbaImage = match crop_rect {
        Some((cx, cy, cw, ch)) => image::imageops::crop_imm(src_img, cx, cy, cw, ch).to_image(),
        None => src_img.clone(),
    };

    let is_refine = kind == AiEditKind::AiRefine;
    let max_side = if crop_rect.is_some() {
        let cap = if is_qwen21 { 576.0 } else { 768.0 };
        vram_profile.max_edit_side(is_refine).min(cap)
    } else {
        vram_profile.max_edit_side(is_refine)
    };
    let align = if is_qwen21 { 32u32 } else { 16u32 };
    let scale = (max_side / work_src.width().max(work_src.height()).max(1) as f32).min(1.0);
    let w = ((((work_src.width() as f32 * scale) as u32) / align) * align).max(256);
    let h = ((((work_src.height() as f32 * scale) as u32) / align) * align).max(256);
    let resized = image::imageops::resize(&work_src, w, h, image::imageops::FilterType::Lanczos3);
    let steps = vram_profile.sample_steps(effective_model.default_steps());

    let mut gen_opt: Option<RgbaImage> = None;
    if warm_ai_server
        && resolved_backend != ComputeBackend::Cpu
        && let Some(server_bin) = toolchain.sd_server_for(resolved_backend)
    {
        let key = SdServerKey {
            server_bin,
            backend: resolved_backend,
            ai_model: effective_model,
            diffusion_model: flux2.clone(),
            llm: llm.clone(),
            llm_vision: llm_vision.clone(),
            vae: vae.clone(),
            vram_profile,
        };
        match run_flux2_via_warm_server(WarmGenParams {
            key,
            ref_img: &resized,
            prompt,
            action_label,
            w,
            h,
            steps,
            cancel,
            on_progress,
        }) {
            Ok(Some(img)) => gen_opt = Some(img),
            Ok(None) => return Ok(AiRunOutcome::Cancelled),
            Err(_) if cancel.is_cancelled() => return Ok(AiRunOutcome::Cancelled),
            Err(_) => {
                shutdown_ai_server();
            }
        }
    }

    let gen_rgba = if let Some(img) = gen_opt {
        img
    } else {
        let sd_cli = toolchain
            .sd_cli_for(resolved_backend)
            .ok_or_else(|| anyhow::anyhow!("sd-cli not found"))?;
        let ref_png = out_dir.join(format!("_{tag}_ref_{nonce}.png"));
        let raw_out = out_dir.join(format!("_{tag}_raw_{nonce}.png"));
        resized.save(&ref_png)?;

        let mut cmd = Command::new(&sd_cli);
        configure_sd_env(&mut cmd, &sd_cli, resolved_backend);
        cmd.args([
            "--diffusion-model",
            &flux2.to_string_lossy(),
            "--vae",
            &vae.to_string_lossy(),
            "--llm",
            &llm.to_string_lossy(),
            "-r",
            &ref_png.to_string_lossy(),
            "-p",
            prompt,
            "--cfg-scale",
            "1.0",
            "--steps",
            &steps.to_string(),
            "-W",
            &w.to_string(),
            "-H",
            &h.to_string(),
            "-s",
            "42",
            "--attn-type",
            "flash",
            "--vae-tiling",
            "-o",
            &raw_out.to_string_lossy(),
        ]);
        let is_convrot = flux2
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains("convrot"));
        if let Some(vis) = &llm_vision {
            cmd.args(["--llm_vision", &vis.to_string_lossy()]);
        }
        if is_qwen21 {
            cmd.args([
                "--sigmas",
                "qwen-image-2.1-turbo",
                "--model-args",
                "qwen_image_2_1_prefix_cache_type=q8_0",
            ]);
        }
        if is_convrot && !matches!(vram_profile, VramProfile::Pro | VramProfile::Monster) {
            cmd.args(["--backend", "te=cpu"]);
        } else if !is_convrot
            && (vram_profile.offload_to_cpu()
                || (is_qwen21 && !matches!(vram_profile, VramProfile::Pro | VramProfile::Monster)))
        {
            cmd.arg("--offload-to-cpu");
        }

        let finished = run_sd_cli_streaming(cmd, steps, action_label, cancel, on_progress);
        let _ = std::fs::remove_file(&ref_png);
        if !finished? {
            let _ = std::fs::remove_file(&raw_out);
            return Ok(AiRunOutcome::Cancelled);
        }
        if !raw_out.exists() {
            anyhow::bail!("AI edit produced no output image");
        }
        let img = image::open(&raw_out)?.to_rgba8();
        let _ = std::fs::remove_file(&raw_out);
        img
    };

    if cancel.is_cancelled() {
        return Ok(AiRunOutcome::Cancelled);
    }

    on_progress(AiProgress {
        stage: "Refining full-res…".into(),
        fraction: 0.96,
    });

    let base_img = composite_base.unwrap_or(src_img);
    let comp_m = composite_mask.or(mask);
    let align_src: RgbaImage = match crop_rect {
        Some((cx, cy, cw, ch)) => image::imageops::crop_imm(base_img, cx, cy, cw, ch).to_image(),
        None => base_img.clone(),
    };

    let crop_processed = if let Some(m) = comp_m {
        // Mask-border ring Oklab lock prevents color/exposure drift & tonal seams inside masks!
        align_oklab_to_mask_border(
            &align_src,
            &gen_rgba,
            m,
            crop_rect,
            base_img.width(),
            base_img.height(),
        )
    } else {
        match kind {
            AiEditKind::DeShadow => apply_oklab_color_anchor(&align_src, &gen_rgba, true),
            AiEditKind::AiDenoise => apply_oklab_global_color_match(&align_src, &gen_rgba),
            AiEditKind::DeGlare
            | AiEditKind::AiLight
            | AiEditKind::AutoFix
            | AiEditKind::AiRefine
            | AiEditKind::CustomPrompt => {
                if gen_rgba.width() == align_src.width() && gen_rgba.height() == align_src.height() {
                    gen_rgba
                } else {
                    image::imageops::resize(
                        &gen_rgba,
                        align_src.width(),
                        align_src.height(),
                        image::imageops::FilterType::Lanczos3,
                    )
                }
            }
        }
    };

    let full_processed = if let Some((cx, cy, _, _)) = crop_rect {
        let mut canvas = base_img.clone();
        image::imageops::replace(&mut canvas, &crop_processed, cx as i64, cy as i64);
        canvas
    } else {
        crop_processed
    };

    let final_img = if let Some(m) = comp_m {
        composite_through_mask(base_img, &full_processed, m)
    } else {
        full_processed
    };
    final_img.save(&tmp_final)?;
    std::fs::rename(&tmp_final, &cache_path)?;
    on_progress(AiProgress {
        stage: "Done".into(),
        fraction: 1.0,
    });
    Ok(AiRunOutcome::Completed {
        path: cache_path,
        from_cache: false,
    })
}

pub struct EraseRequest<'a> {
    pub src_path: &'a Path,
    pub src_img: &'a RgbaImage,
    pub mask: &'a MaskData,
    pub toolchain: &'a AiToolchain,
    pub backend: ComputeBackend,
    pub ai_model: AiModelChoice,
    pub warm_ai_server: bool,
    pub vram_profile: VramProfile,
    pub out_dir: &'a Path,
    pub cancel: &'a AiCancelToken,
    pub on_progress: &'a (dyn Fn(AiProgress) + Send + Sync),
}

fn paint_magenta_mask(src: &RgbaImage, mask: &MaskData) -> RgbaImage {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let mut out = src.as_raw().clone();
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h.max(1) as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w.max(1) as f32;
            if mask.sample(u, v) > 0.35 {
                let o = x * 4;
                row[o] = 255;
                row[o + 1] = 0;
                row[o + 2] = 255;
                row[o + 3] = 255;
            }
        }
    });
    RgbaImage::from_raw(src.width(), src.height(), out).unwrap_or_else(|| src.clone())
}

pub fn erase_masked_object(req: EraseRequest<'_>) -> Result<AiRunOutcome> {
    let EraseRequest {
        src_path,
        src_img,
        mask,
        toolchain,
        backend,
        ai_model,
        warm_ai_server,
        vram_profile,
        out_dir,
        cancel,
        on_progress,
    } = req;
    let use_fibo2_erase = (ai_model == AiModelChoice::Fibo2EditTurbo
        || !toolchain.has_model(ai_model))
        && toolchain.has_model(AiModelChoice::Fibo2EditTurbo);
    let use_qwen21_erase = !use_fibo2_erase
        && ai_model == AiModelChoice::QwenImage21Turbo
        && toolchain.has_model(AiModelChoice::QwenImage21Turbo);
    let cache_tag = if use_fibo2_erase {
        "fibo2_erase"
    } else if use_qwen21_erase {
        "q21_erase"
    } else {
        "erase"
    };
    let cache_path = ai_cache_path(out_dir, src_path, src_img, cache_tag, "", Some(mask));
    if cache_path.is_file() {
        return Ok(AiRunOutcome::Completed {
            path: cache_path,
            from_cache: true,
        });
    }
    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if use_fibo2_erase {
        // Paint magenta wider (2.4%) than the inner composite mask (1.0%) so ANY 1-4px magenta
        // transition rim around the cue edge lies strictly outside the composited region!
        let paint_mask = mask.dilated(0.024);
        let comp_mask = mask.dilated(0.010);
        let painted = paint_magenta_mask(src_img, &paint_mask);
        let erase_prompt = "Remove everything covered by the solid bright magenta mask cleanly and reconstruct the natural background seamlessly, matching surrounding textures, geometry, and lighting. Keep all unmasked areas completely identical.";
        if let Ok(outcome) = run_flux2_ai_edit_inner(
            AiEditRequest {
                src_path,
                src_img: &painted,
                kind: AiEditKind::CustomPrompt,
                custom_prompt: Some(erase_prompt),
                mask: Some(&paint_mask),
                toolchain,
                vram_profile,
                backend,
                ai_model: AiModelChoice::Fibo2EditTurbo,
                warm_ai_server,
                out_dir,
                cancel,
                on_progress,
            },
            Some(src_img),
            Some(&comp_mask),
        ) {
            match outcome {
                AiRunOutcome::Cancelled => return Ok(AiRunOutcome::Cancelled),
                AiRunOutcome::Completed { path, from_cache } => {
                    let final_img = image::open(&path)?.to_rgba8();
                    final_img.save(&cache_path)?;
                    return Ok(AiRunOutcome::Completed {
                        path: cache_path,
                        from_cache,
                    });
                }
            }
        }
    }

    if use_qwen21_erase {
        // Pre-neutralize the masked area with smooth neighbor diffusion so Qwen3-VL-8B sees
        // the exact region to remove cleanly without requiring any user-typed object description!
        let pre_filled = fast_diffusion_inpaint(src_img, mask);
        let erase_prompt = "Remove the blurred masked region cleanly and seamlessly reconstruct the natural background surface, textures, and lighting while keeping all surrounding subjects and colors completely identical.";
        if let Ok(outcome) = run_flux2_ai_edit(AiEditRequest {
            src_path,
            src_img: &pre_filled,
            kind: AiEditKind::CustomPrompt,
            custom_prompt: Some(erase_prompt),
            mask: Some(mask),
            toolchain,
            vram_profile,
            backend,
            ai_model: AiModelChoice::QwenImage21Turbo,
            warm_ai_server,
            out_dir,
            cancel,
            on_progress,
        }) {
            match outcome {
                AiRunOutcome::Cancelled => return Ok(AiRunOutcome::Cancelled),
                AiRunOutcome::Completed { path, from_cache } => {
                    // Composite strictly through mask onto original un-blurred src_img!
                    let edited = image::open(&path)?.to_rgba8();
                    let aligned = align_oklab_to_mask_border(
                        src_img,
                        &edited,
                        mask,
                        None,
                        src_img.width(),
                        src_img.height(),
                    );
                    let final_img = composite_through_mask(src_img, &aligned, mask);
                    final_img.save(&cache_path)?;
                    return Ok(AiRunOutcome::Completed {
                        path: cache_path,
                        from_cache,
                    });
                }
            }
        }
    }

    if toolchain.has_flux_erase() {
        if !matches!(vram_profile, VramProfile::Pro | VramProfile::Monster) {
            shutdown_ai_server();
        }
        match run_flux_fill_erase(
            src_img,
            mask,
            toolchain,
            backend,
            &cache_path,
            cancel,
            on_progress,
        ) {
            Ok(true) => {
                return Ok(AiRunOutcome::Completed {
                    path: cache_path,
                    from_cache: false,
                });
            }
            Ok(false) => return Ok(AiRunOutcome::Cancelled),
            Err(_) if cancel.is_cancelled() => return Ok(AiRunOutcome::Cancelled),
            Err(_) => {}
        }
    }

    if cancel.is_cancelled() {
        return Ok(AiRunOutcome::Cancelled);
    }
    on_progress(AiProgress {
        stage: "Inpainting…".into(),
        fraction: 0.6,
    });
    let inpainted = fast_diffusion_inpaint(src_img, mask);
    inpainted.save(&cache_path)?;
    Ok(AiRunOutcome::Completed {
        path: cache_path,
        from_cache: false,
    })
}

fn run_flux_fill_erase(
    src_img: &RgbaImage,
    mask: &MaskData,
    toolchain: &AiToolchain,
    backend: ComputeBackend,
    out_path: &Path,
    cancel: &AiCancelToken,
    on_progress: &(dyn Fn(AiProgress) + Send + Sync),
) -> Result<bool> {
    let resolved_backend = toolchain.resolve_backend(backend);
    let sd_cli = toolchain
        .sd_cli_for(resolved_backend)
        .ok_or_else(|| anyhow::anyhow!("missing sd-cli"))?;
    let flux = toolchain
        .flux_fill_gguf
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing flux gguf"))?;
    let vae = toolchain
        .flux_vae_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing ae"))?;
    let clip_l = toolchain
        .flux_clip_l_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing clip_l"))?;
    let t5xxl = toolchain
        .flux_t5xxl_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing t5xxl"))?;

    let work_dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let init_png = work_dir.join(format!("_flux_init_{nonce}.png"));
    let mask_png = work_dir.join(format!("_flux_mask_{nonce}.png"));
    let raw_out = work_dir.join(format!("_flux_out_{nonce}.png"));
    let tmp_final = work_dir.join(format!("_flux_final_{nonce}.png"));

    on_progress(AiProgress {
        stage: "Preparing mask…".into(),
        fraction: 0.04,
    });
    let crop_rect = compute_mask_crop_rect(src_img.width(), src_img.height(), mask);
    let (work_src, cx, cy, cw, ch) = match crop_rect {
        Some((x, y, cw, ch)) => (
            image::imageops::crop_imm(src_img, x, y, cw, ch).to_image(),
            x,
            y,
            cw,
            ch,
        ),
        None => (src_img.clone(), 0, 0, src_img.width(), src_img.height()),
    };
    let max_side = if crop_rect.is_some() { 768.0f32 } else { 1024.0f32 };
    let scale = (max_side / cw.max(ch).max(1) as f32).min(1.0);
    let w = ((((cw as f32 * scale) as u32) / 16) * 16).max(256);
    let h = ((((ch as f32 * scale) as u32) / 16) * 16).max(256);
    let resized = image::imageops::resize(&work_src, w, h, image::imageops::FilterType::Lanczos3);
    resized.save(&init_png)?;

    let mut mask_img = image::GrayImage::new(w, h);
    for y in 0..h {
        let img_y = cy as f32 + ((y as f32 + 0.5) / h as f32) * ch as f32;
        let v = img_y / src_img.height().max(1) as f32;
        for x in 0..w {
            let img_x = cx as f32 + ((x as f32 + 0.5) / w as f32) * cw as f32;
            let u = img_x / src_img.width().max(1) as f32;
            let a = if mask.sample(u, v) > 0.45 { 255u8 } else { 0u8 };
            mask_img.put_pixel(x, y, image::Luma([a]));
        }
    }
    mask_img.save(&mask_png)?;

    let mut cmd = Command::new(&sd_cli);
    configure_sd_env(&mut cmd, &sd_cli, resolved_backend);
    let prompt = if toolchain.removal_lora_path.is_some() {
        "<lora:objectRemovalv1_r32:1.0> seamless clean background matching surrounding texture and lighting"
    } else {
        "seamless clean background matching surrounding texture and lighting"
    };
    cmd.args([
        "--diffusion-model",
        &flux.to_string_lossy(),
        "--vae",
        &vae.to_string_lossy(),
        "--clip_l",
        &clip_l.to_string_lossy(),
        "--t5xxl",
        &t5xxl.to_string_lossy(),
        "--init-img",
        &init_png.to_string_lossy(),
        "--mask",
        &mask_png.to_string_lossy(),
        "-p",
        prompt,
        "--cfg-scale",
        "1.0",
        "--guidance",
        "30.0",
        "--strength",
        "1.0",
        "--sampling-method",
        "euler",
        "--steps",
        "16",
        "-s",
        "42",
        "--attn-type",
        "off,diffusion=flash",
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
    let finished = run_sd_cli_streaming(cmd, 16, "Erasing selection…", cancel, on_progress);
    let _ = std::fs::remove_file(&init_png);
    let _ = std::fs::remove_file(&mask_png);
    if !finished? {
        let _ = std::fs::remove_file(&raw_out);
        return Ok(false);
    }
    if !raw_out.exists() {
        anyhow::bail!("sd-cli erase did not complete");
    }

    on_progress(AiProgress {
        stage: "Compositing…".into(),
        fraction: 0.96,
    });
    let filled = image::open(&raw_out)?.to_rgba8();
    let _ = std::fs::remove_file(&raw_out);
    let filled_crop = image::imageops::resize(&filled, cw, ch, image::imageops::FilterType::Lanczos3);
    let mut filled_full = src_img.clone();
    image::imageops::replace(&mut filled_full, &filled_crop, cx as i64, cy as i64);
    let final_img = composite_through_mask(src_img, &filled_full, mask);
    final_img.save(&tmp_final)?;
    std::fs::rename(&tmp_final, out_path)?;
    Ok(true)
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

/// Builds an aspect-matched dark velvety frosted base (~600px) for the chromatic halftone AI wave.
pub fn make_frosted_base(src: &RgbaImage) -> RgbaImage {
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    let max_side = 600.0f32;
    let scale = max_side / sw.max(sh) as f32;
    let w = (sw as f32 * scale).round().clamp(128.0, max_side) as usize;
    let h = (sh as f32 * scale).round().clamp(128.0, max_side) as usize;
    let small = image::imageops::resize(src, w as u32, h as u32, image::imageops::FilterType::Triangle);
    let raw = small.as_raw();
    let n = w * h;
    let mut cr = vec![0.0f32; n];
    let mut cg = vec![0.0f32; n];
    let mut cb = vec![0.0f32; n];
    for i in 0..n {
        cr[i] = raw[i * 4] as f32 / 255.0;
        cg[i] = raw[i * 4 + 1] as f32 / 255.0;
        cb[i] = raw[i * 4 + 2] as f32 / 255.0;
    }
    let rad = (w.max(h) / 18).clamp(10, 34);
    for _ in 0..3 {
        cr = box_blur_f32(&cr, w, h, rad);
        cg = box_blur_f32(&cg, w, h, rad);
        cb = box_blur_f32(&cb, w, h, rad);
    }
    let mut out = vec![255u8; n * 4];
    for i in 0..n {
        out[i * 4] = (cr[i].clamp(0.0, 1.0) * 255.0).round() as u8;
        out[i * 4 + 1] = (cg[i].clamp(0.0, 1.0) * 255.0).round() as u8;
        out[i * 4 + 2] = (cb[i].clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    RgbaImage::from_raw(w as u32, h as u32, out).unwrap_or(small)
}

/// Renders one frame of the Nano-Banana-3-style liquid-refractive chromatic halftone shader in BGRA.
///
/// Uses a continuous 2D domain-warped fluid heightfield `H(u, v, t)` whose spatial gradient `∇H`
/// both subtly refracts the rotated halftone micro-dot screen and drives true optical RGB
/// chromatic dispersion — creating organically swirling iridescent ribbons over dark frosted glass.
pub fn render_gemini_shimmer_bgra(frosted: &RgbaImage, phase: f32) -> RgbaImage {
    let w = frosted.width().max(1) as usize;
    let h = frosted.height().max(1) as usize;
    let src = frosted.as_raw();
    let mut out = vec![255u8; w * h * 4];

    // Fine rotated micro-dot halftone screen (~92 dots across the long edge)
    let pitch = (w.max(h) as f32 / 92.0).clamp(4.8, 7.2);
    let inv_pitch = 1.0 / pitch;
    let grid_angle = 0.44f32; // ~25 deg optical lenticular screen angle
    let g_ca = grid_angle.cos();
    let g_sa = grid_angle.sin();

    // Slowly orbiting fluid flow angle + incommensurate harmonics for organic, never-repetitive motion
    let t = phase * 1.38;
    let orb = t * 0.46 + 0.62 * (t * 0.27).sin();
    let o_ca = orb.cos();
    let o_sa = orb.sin();

    #[inline]
    fn fluid_height(u: f32, v: f32, t: f32, o_ca: f32, o_sa: f32) -> f32 {
        let px = u - 0.5;
        let py = v - 0.5;

        // First fluid domain warp (smooth large-scale liquid drift)
        let wx = 0.27 * (py * 3.3 + t * 0.76).sin() + 0.17 * (px * 2.6 - t * 0.54 + 1.1).cos();
        let wy = 0.27 * (px * 3.1 - t * 0.69 + 0.7).cos() + 0.17 * (py * 2.8 + t * 0.48).sin();
        let qx = px + wx;
        let qy = py + wy;

        // Second subtle curl-like fold for S-curves, swirling arcs, and organic valleys
        let rx = qx + 0.16 * (qy * 4.2 - t * 0.89).sin();
        let ry = qy + 0.16 * (qx * 3.9 + t * 0.81).cos();

        // Orbiting primary caustic ribbon + secondary counter-drifting harmonic
        let a1 = rx * o_ca + ry * o_sa;
        let a2 = -rx * o_sa + ry * o_ca;
        let w1 = (a1 * 3.5 - t * 1.02 + 0.72 * (a2 * 2.7 + t * 0.61).sin()).sin();
        let w2 = ((rx * 2.4 - ry * 2.2) + t * 0.68
            + 0.58 * (rx * 2.2 + ry * 2.6 - t * 0.43).cos())
        .cos();

        // C-infinity smooth superellipse bevel (zero 45-degree corner creases!)
        let ax = px * 2.0;
        let ay = py * 2.0;
        let edge_r = (ax * ax * ax * ax + ay * ay * ay * ay).powf(0.25);
        let bevel = ((edge_r - 0.76).max(0.0) / 0.24).powi(2) * 0.26;

        0.58 * w1 + 0.42 * w2 + bevel
    }

    #[inline]
    fn soft_dot(gx: f32, gy: f32, inv_sigma2: f32) -> f32 {
        let fx = gx - gx.floor() - 0.5;
        let fy = gy - gy.floor() - 0.5;
        let d2 = fx * fx + fy * fy;
        (-d2 * inv_sigma2).exp()
    }

    #[inline]
    fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
        let s = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        s * s * (3.0 - 2.0 * s)
    }

    let eps = 0.014f32;
    let inv_eps = 1.0 / eps;

    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let yf = y as f32 + 0.5;
        let v = yf / h as f32;
        let row_off = y * w * 4;
        let edge_v = v.min(1.0 - v);
        for x in 0..w {
            let xf = x as f32 + 0.5;
            let u = xf / w as f32;
            let i = row_off + x * 4;

            // Deep obsidian velvety frosted photo underneath
            let br = (src[i] as f32 / 255.0) * 0.13 + 0.044;
            let bg = (src[i + 1] as f32 / 255.0) * 0.13 + 0.044;
            let bb = (src[i + 2] as f32 / 255.0) * 0.14 + 0.048;

            // Evaluate continuous 2D liquid heightfield & its exact gradient ∇H
            let h0 = fluid_height(u, v, t, o_ca, o_sa);
            let gx = (fluid_height(u + eps, v, t, o_ca, o_sa) - h0) * inv_eps;
            let gy = (fluid_height(u, v + eps, t, o_ca, o_sa) - h0) * inv_eps;
            let grad_mag = (gx * gx + gy * gy).sqrt();

            // Soft feathered outer edge fade (dreamy rounded glass halo)
            let edge_min = u.min(1.0 - u).min(edge_v);
            let outer_fade = smoothstep(0.0, 0.052, edge_min);

            // High-contrast organic luminous ribbon over deep obsidian valleys
            let wave = smoothstep(-0.08, 0.88, h0);
            let wave_soft = smoothstep(-0.28, 0.72, h0);
            let intensity = (wave * outer_fade).clamp(0.0, 1.0);

            // Liquid glass refraction subtly bends the halftone dot grid along ∇H
            let bx = xf + gx * 1.85;
            let by = yf + gy * 1.85;
            let rx = (bx * g_ca - by * g_sa) * inv_pitch;
            let ry = (bx * g_sa + by * g_ca) * inv_pitch;

            // Optical RGB chromatic dispersion driven by wave gradient + radial lens curve
            let raw_dx = gx * 0.095 + (u - 0.5) * 0.24 + 0.14;
            let raw_dy = gy * 0.095 + (v - 0.5) * 0.24 - 0.12;
            let raw_len = (raw_dx * raw_dx + raw_dy * raw_dy).sqrt().max(1e-4);
            let rim_boost = smoothstep(0.16, 0.02, edge_min) * 0.12;
            let disp_len = (0.20 + 0.10 * (1.0 - wave) + 0.045 * grad_mag.min(3.5) + rim_boost)
                .clamp(0.18, 0.42);
            let dx = (raw_dx / raw_len) * disp_len;
            let dy = (raw_dy / raw_len) * disp_len;

            // Soft Gaussian bokeh micro-dots with triangular RGB subpixel prism (mint-green, cobalt-violet, rose)
            let sigma = 0.175 + 0.115 * intensity;
            let inv_sigma2 = 1.0 / (2.0 * sigma * sigma);
            let gx_off = -0.35 * dx - 0.62 * dy;
            let gy_off = 0.62 * dx - 0.35 * dy;
            let dr = soft_dot(rx - dx, ry - dy, inv_sigma2);
            let dg = soft_dot(rx + gx_off, ry + gy_off, inv_sigma2);
            let db = soft_dot(rx + dx, ry + dy, inv_sigma2);

            // Delicate iridescent caustic edge glow along steep wave shoulders (cobalt/violet & rose/mint)
            let shoulder = wave_soft * (1.0 - wave * 0.85) * outer_fade;
            let slope_factor = smoothstep(0.4, 3.2, grad_mag);
            let phase_tint = (gx - gy).clamp(-2.0, 2.0) * 0.5;
            let caustic_r = shoulder * slope_factor * (0.08 + 0.08 * phase_tint.max(0.0));
            let caustic_g = shoulder * slope_factor * 0.07;
            let caustic_b = shoulder * slope_factor * (0.11 + 0.10 * (-phase_tint).max(0.0));

            // Muted velvety pearl-silver peak (~0.62 max, never harsh blown-out white)
            let veil = intensity * 0.085;
            let dot_gain = (0.04 * wave_soft * outer_fade) + intensity * 0.50;

            let r = (br + veil * 0.88 + caustic_r + dr * dot_gain * 1.02).clamp(0.0, 0.84);
            let g = (bg + veil * 0.90 + caustic_g + dg * dot_gain * 0.99).clamp(0.0, 0.84);
            let b = (bb + veil * 0.96 + caustic_b + db * dot_gain * 1.05).clamp(0.0, 0.88);

            let o = x * 4;
            row[o] = (b * 255.0).round() as u8;
            row[o + 1] = (g * 255.0).round() as u8;
            row[o + 2] = (r * 255.0).round() as u8;
            row[o + 3] = 255;
        }
    });

    RgbaImage::from_raw(w as u32, h as u32, out).unwrap_or_else(|| frosted.clone())
}

fn edt_1d_sq(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    const INF: f32 = 1e15;
    let mut has_any = false;
    let mut k = 0usize;
    for (q, &fq) in f.iter().enumerate() {
        if fq >= INF * 0.5 {
            continue;
        }
        if !has_any {
            has_any = true;
            k = 0;
            v[0] = q;
            z[0] = f32::NEG_INFINITY;
            z[1] = f32::INFINITY;
            continue;
        }
        let qf = q as f32;
        let q2 = qf * qf;
        loop {
            let vk = v[k];
            let vkf = vk as f32;
            let s = ((fq + q2) - (f[vk] + vkf * vkf)) / (2.0 * (qf - vkf));
            if s <= z[k] {
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    if !has_any {
        out.fill(INF);
        return;
    }
    let mut k = 0usize;
    for (q, dst) in out.iter_mut().enumerate() {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let d = qf - v[k] as f32;
        *dst = d * d + f[v[k]];
    }
}

fn edt_2d_sq(seeds: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut pass1 = vec![0.0f32; w * h];
    pass1.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let src = &seeds[y * w..(y + 1) * w];
        let mut v = vec![0usize; w];
        let mut z = vec![0.0f32; w + 1];
        edt_1d_sq(src, dst, &mut v, &mut z);
    });
    let mut trans = vec![0.0f32; w * h];
    for y in 0..h {
        let row = &pass1[y * w..(y + 1) * w];
        for x in 0..w {
            trans[x * h + y] = row[x];
        }
    }
    let mut pass2_t = vec![0.0f32; w * h];
    pass2_t.par_chunks_mut(h).enumerate().for_each(|(x, dst)| {
        let src = &trans[x * h..(x + 1) * h];
        let mut v = vec![0usize; h];
        let mut z = vec![0.0f32; h + 1];
        edt_1d_sq(src, dst, &mut v, &mut z);
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        for (x, slot) in dst.iter_mut().enumerate() {
            *slot = pass2_t[x * h + y];
        }
    });
    out
}

fn smooth_field_3x3(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            let l = row[x.saturating_sub(1)];
            let c = row[x];
            let r = row[(x + 1).min(w - 1)];
            dst[x] = (l + 2.0 * c + r) * 0.25;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let yu = y.saturating_sub(1) * w;
        let yc = y * w;
        let yd = (y + 1).min(h - 1) * w;
        for x in 0..w {
            dst[x] = (tmp[yu + x] + 2.0 * tmp[yc + x] + tmp[yd + x]) * 0.25;
        }
    });
    out
}

/// Renders a crisp, resolution-independent screen-space selection overlay in straight BGRA.
///
/// Uses Catmull-Rom bicubic sampling + Felzenszwalb-Huttenlocher exact 2D Euclidean Distance Transform
/// with subpixel zero-crossing refinement so the outline stays vector-sharp at any zoom level (1x–6x).
///
/// - Outside selection: clean dark studio scrim so the selected subject stays 100% sharp & untouched
/// - Inside selection: completely transparent center (zero milky fog) with a delicate cool-iridescent
///   inner rim glow hugging the boundary
/// - Boundary: razor-thin 1.4 logical px anti-aliased luminous white hairline + subtle dark outer shadow
pub fn render_selection_overlay_bgra(
    mask: &MaskData,
    uv_rect: [f32; 4],
    out_w: u32,
    out_h: u32,
    dpr: f32,
) -> RgbaImage {
    const INF: f32 = 1e15;
    let [u0, v0, u1, v1] = uv_rect;
    let w = out_w.clamp(32, 1920) as usize;
    let h = out_h.clamp(32, 1920) as usize;
    let dpr = dpr.clamp(1.0, 3.0);
    let span_u = (u1 - u0).max(1e-5);
    let span_v = (v1 - v0).max(1e-5);

    let mut field = vec![0.0f32; w * h];
    field.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let v = v0 + ((y as f32 + 0.5) / h as f32) * span_v;
        for (x, slot) in row.iter_mut().enumerate() {
            let u = u0 + ((x as f32 + 0.5) / w as f32) * span_u;
            *slot = mask.sample_bicubic(u, v);
        }
    });

    // Dissolve any mask-grid stairsteps when zoomed in, plus 1 gentle 3x3 binomial pass for smooth subpixel gradients
    let px_per_texel = ((w as f32) / (span_u * mask.width.max(1) as f32))
        .max((h as f32) / (span_v * mask.height.max(1) as f32));
    if px_per_texel > 1.05 {
        let rad = ((px_per_texel * 0.72).round() as usize).clamp(1, 4);
        field = box_blur_f32(&field, w, h, rad);
        field = box_blur_f32(&field, w, h, rad);
    }
    let smooth = smooth_field_3x3(&field, w, h);

    let mut in_seeds = vec![INF; w * h];
    let mut out_seeds = vec![INF; w * h];
    for i in 0..(w * h) {
        if smooth[i] < 0.5 {
            in_seeds[i] = 0.0;
        } else {
            out_seeds[i] = 0.0;
        }
    }
    let d_in_sq = edt_2d_sq(&in_seeds, w, h);
    let d_out_sq = edt_2d_sq(&out_seeds, w, h);

    #[inline]
    fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    fn over(dst: &mut [f32; 4], src: [f32; 4]) {
        let a = src[3];
        if a <= 1e-5 {
            return;
        }
        let inv = 1.0 - a;
        dst[0] = src[0] * a + dst[0] * inv;
        dst[1] = src[1] * a + dst[1] * inv;
        dst[2] = src[2] * a + dst[2] * inv;
        dst[3] = a + dst[3] * inv;
    }

    let inv_dpr = 1.0 / dpr;
    let mut out = vec![0u8; w * h * 4];

    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let ym = y.saturating_sub(1) * w;
        let yc = y * w;
        let yp = (y + 1).min(h - 1) * w;
        let v = v0 + ((y as f32 + 0.5) / h as f32) * span_v;
        for x in 0..w {
            let i = yc + x;
            let a_c = smooth[i];
            let sdf_grid = if a_c >= 0.5 {
                let dsq = d_in_sq[i];
                if dsq >= INF * 0.5 { 1000.0 } else { dsq.sqrt() - 0.5 }
            } else {
                let dsq = d_out_sq[i];
                if dsq >= INF * 0.5 { -1000.0 } else { -(dsq.sqrt() - 0.5) }
            };

            let sdf_px = if sdf_grid.abs() < 2.2 {
                let xl = x.saturating_sub(1);
                let xr = (x + 1).min(w - 1);
                let gx = (smooth[yc + xr] - smooth[yc + xl]) * 0.5;
                let gy = (smooth[yp + x] - smooth[ym + x]) * 0.5;
                let grad = (gx * gx + gy * gy).sqrt();
                if grad > 0.06 {
                    let sub = ((a_c - 0.5) / grad).clamp(-2.0, 2.0);
                    let blend = smoothstep(0.9, 2.1, sdf_grid.abs());
                    sub * (1.0 - blend) + sdf_grid * blend
                } else {
                    sdf_grid
                }
            } else {
                sdf_grid
            };

            let d = sdf_px * inv_dpr;
            let mut acc = [0.0f32; 4];

            // 1. Clean dark studio scrim strictly outside the selection (zero fog inside!)
            if d < 0.8 {
                let outside_cov = smoothstep(0.55, -0.65, d);
                over(&mut acc, [6.0 / 255.0, 8.0 / 255.0, 12.0 / 255.0, 0.36 * outside_cov]);
            }

            // 2. Whisper-delicate cool-prismatic inner rim glow hugging 0..14 logical px inside
            if d > -0.6 && d < 18.0 {
                let inner_cov = smoothstep(-0.5, 0.6, d);
                let falloff = (-d.max(0.0) / 5.2).exp();
                let glow_a = 0.17 * inner_cov * falloff;
                if glow_a > 0.002 {
                    let u = u0 + ((x as f32 + 0.5) / w as f32) * span_u;
                    let sheen = 0.5 + 0.5 * (u * 5.2 + v * 4.1).sin();
                    let gr = (158.0 + 62.0 * sheen) / 255.0;
                    let gg = (224.0 - 16.0 * sheen) / 255.0;
                    over(&mut acc, [gr, gg, 1.0, glow_a]);
                }
            }

            // 3. Subtle dark outer micro-shadow so the thin hairline pops on bright skies/paper
            if d > -2.8 && d < 0.6 {
                let sh = smoothstep(-2.8, -0.25, d) * smoothstep(0.55, -0.35, d);
                over(&mut acc, [0.0, 0.0, 0.0, 0.36 * sh]);
            }

            // 4. Razor-thin 1.4 logical px subpixel-antialiased luminous white hairline
            let ad = d.abs();
            if ad < 1.35 {
                let line_cov = smoothstep(1.15, 0.22, ad);
                over(&mut acc, [250.0 / 255.0, 252.0 / 255.0, 1.0, 0.94 * line_cov]);
            }

            let o = x * 4;
            let pa = acc[3];
            if pa > 1e-4 {
                let inv_a = 1.0 / pa;
                // Straight-alpha BGRA for GPUI RenderImage
                row[o] = ((acc[2] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 1] = ((acc[1] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 2] = ((acc[0] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                row[o + 3] = (pa.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    });

    RgbaImage::from_raw(w as u32, h as u32, out).unwrap()
}

/// Renders a smooth, Catmull-Rom anti-aliased thin glowing stroke curve in straight BGRA
/// directly at visible viewport resolution so dragging stays vector-crisp at any zoom level.
pub fn render_live_stroke_bgra(
    w: u32,
    h: u32,
    uv_rect: [f32; 4],
    dpr: f32,
    points: &[(f32, f32)],
    add: bool,
) -> RgbaImage {
    let [u0, v0, u1, v1] = uv_rect;
    let w = w.clamp(32, 1920) as usize;
    let h = h.clamp(32, 1920) as usize;
    let dpr = dpr.clamp(1.0, 3.0);
    let mut out = vec![0u8; w * h * 4];
    if points.is_empty() {
        return RgbaImage::from_raw(w as u32, h as u32, out).unwrap();
    }
    let wf = w as f32;
    let hf = h as f32;
    let span_u = (u1 - u0).max(1e-5);
    let span_v = (v1 - v0).max(1e-5);
    let to_px = |&(u, v): &(f32, f32)| -> (f32, f32) {
        (((u - u0) / span_u) * wf, ((v - v0) / span_v) * hf)
    };
    let raw: Vec<(f32, f32)> = points.iter().map(to_px).collect();

    // Open Catmull-Rom subdivision so even fast drags draw a silky curve without kinks
    let mut smooth_pts = Vec::with_capacity(raw.len() * 3);
    if raw.len() <= 2 {
        smooth_pts.extend_from_slice(&raw);
    } else {
        let n = raw.len();
        for i in 0..(n - 1) {
            let p0 = raw[i.saturating_sub(1)];
            let p1 = raw[i];
            let p2 = raw[i + 1];
            let p3 = raw[(i + 2).min(n - 1)];
            let seg_len = ((p2.0 - p1.0).powi(2) + (p2.1 - p1.1).powi(2)).sqrt();
            let subdiv = (seg_len / (4.5 * dpr)).ceil().clamp(1.0, 10.0) as usize;
            for s in 0..subdiv {
                let t = s as f32 / subdiv as f32;
                let t2 = t * t;
                let t3 = t2 * t;
                let sx = 0.5
                    * ((2.0 * p1.0)
                        + (-p0.0 + p2.0) * t
                        + (2.0 * p0.0 - 5.0 * p1.0 + 4.0 * p2.0 - p3.0) * t2
                        + (-p0.0 + 3.0 * p1.0 - 3.0 * p2.0 + p3.0) * t3);
                let sy = 0.5
                    * ((2.0 * p1.1)
                        + (-p0.1 + p2.1) * t
                        + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                        + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
                smooth_pts.push((sx, sy));
            }
        }
        smooth_pts.push(*raw.last().unwrap());
    }

    let (cr, cg, cb) = if add {
        (250.0f32, 252.0f32, 255.0f32)
    } else {
        (255.0f32, 126.0f32, 138.0f32)
    };
    let max_rad = 3.4 * dpr;
    let pad = max_rad.ceil() as isize + 1;
    let inv_dpr = 1.0 / dpr;

    let draw_seg = |out: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32| {
        if x0.max(x1) < -max_rad
            || x0.min(x1) > wf + max_rad
            || y0.max(y1) < -max_rad
            || y0.min(y1) > hf + max_rad
        {
            return;
        }
        let min_x = (x0.min(x1).floor() as isize - pad).max(0) as usize;
        let max_x = ((x0.max(x1).ceil() as isize + pad).min(w as isize - 1)).max(0) as usize;
        let min_y = (y0.min(y1).floor() as isize - pad).max(0) as usize;
        let max_y = ((y0.max(y1).ceil() as isize + pad).min(h as isize - 1)).max(0) as usize;
        let vx = x1 - x0;
        let vy = y1 - y0;
        let vlen2 = (vx * vx + vy * vy).max(1e-6);
        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let t = (((px - x0) * vx + (py - y0) * vy) / vlen2).clamp(0.0, 1.0);
                let dx = px - (x0 + vx * t);
                let dy = py - (y0 + vy * t);
                let d_log = (dx * dx + dy * dy).sqrt() * inv_dpr;
                if d_log < 3.4 {
                    let core = (1.0 - ((d_log - 0.55).max(0.0) / 0.85)).clamp(0.0, 1.0);
                    let core = core * core * (3.0 - 2.0 * core);
                    let halo = (1.0 - (d_log / 3.4)).clamp(0.0, 1.0).powi(2) * 0.48;
                    let a = (core * 0.96).max(halo);
                    let o = (y * w + x) * 4;
                    let old_a = out[o + 3] as f32 / 255.0;
                    if a > old_a {
                        let mix_core = if a > 1e-3 { ((core * 0.96) / a).clamp(0.0, 1.0) } else { 0.0 };
                        out[o] = (cb * mix_core).round() as u8;
                        out[o + 1] = (cg * mix_core).round() as u8;
                        out[o + 2] = (cr * mix_core).round() as u8;
                        out[o + 3] = (a * 255.0).round() as u8;
                    }
                }
            }
        }
    };

    if smooth_pts.len() == 1 {
        let (x0, y0) = smooth_pts[0];
        draw_seg(&mut out, x0, y0, x0 + 0.1, y0 + 0.1);
    } else {
        for win in smooth_pts.windows(2) {
            draw_seg(&mut out, win[0].0, win[0].1, win[1].0, win[1].1);
        }
    }
    RgbaImage::from_raw(w as u32, h as u32, out).unwrap()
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
        let empty_ai = HashMap::new();
        let recipe = EditRecipe::default();
        let out = render_edited(&img, &recipe, None, &empty_ai, None);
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
        let out_m = render_edited(&img, &masked, None, &empty_ai, None);
        assert_eq!(out_m.get_pixel(4, 10)[0], 50);
        assert!(out_m.get_pixel(24, 10)[0] > 60);
    }

    #[test]
    fn segment_at_point_isolates_distinct_and_dark_rimmed_objects() {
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

        // Dark matte phone (RGB 38,40,46) with bright rim on dark foliage (RGB 18,22,16)
        let mut dark = RgbaImage::new(128, 128);
        for y in 0..128 {
            for x in 0..128 {
                let in_phone = (44..84).contains(&x) && (24..104).contains(&y);
                let on_rim = in_phone && (x == 44 || x == 83 || y == 24 || y == 103);
                let is_lens = (50..58).contains(&x) && (32..40).contains(&y);
                let px = if on_rim {
                    Rgba([95, 98, 108, 255])
                } else if is_lens {
                    Rgba([14, 14, 16, 255])
                } else if in_phone {
                    Rgba([38, 40, 46, 255])
                } else {
                    Rgba([18, 22, 16, 255])
                };
                dark.put_pixel(x, y, px);
            }
        }
        let phone_mask = segment_at_point(&dark, 0.5, 0.5);
        assert!(phone_mask.sample(0.5, 0.5) > 0.9, "phone center should be selected");
        assert!(phone_mask.sample(54.0 / 128.0, 36.0 / 128.0) > 0.9, "camera lens hole should fill");
        assert!(phone_mask.sample(0.1, 0.1) < 0.1, "dark background must not bleed");
    }

    #[test]
    fn selection_lasso_loop_fills_and_subtracts_cleanly() {
        let mut mask = MaskData::new_for_image(200, 200);
        let mut ring = Vec::new();
        for i in 0..=24 {
            let a = (i as f32 / 24.0) * std::f32::consts::TAU;
            ring.push((0.5 + 0.25 * a.cos(), 0.5 + 0.25 * a.sin()));
        }
        mask.apply_selection_stroke(&ring, 0.02, true);
        assert!(mask.sample(0.5, 0.5) > 0.9, "lasso loop must fill center");
        assert!(mask.sample(0.05, 0.05) < 0.1, "outside lasso stays empty");

        // Subtract inner circle
        let mut inner = Vec::new();
        for i in 0..=24 {
            let a = (i as f32 / 24.0) * std::f32::consts::TAU;
            inner.push((0.5 + 0.08 * a.cos(), 0.5 + 0.08 * a.sin()));
        }
        mask.apply_selection_stroke(&inner, 0.02, false);
        assert!(mask.sample(0.5, 0.5) < 0.1, "inner subtract should clear center");
        assert!(mask.sample(0.66, 0.5) > 0.9, "outer ring stays selected");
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
        let out = render_edited(&img, &recipe, None, &HashMap::new(), None);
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
        let out = render_edited(&img, &recipe, None, &HashMap::new(), None);
        assert_eq!((out.width(), out.height()), (12, 30));
    }

    #[test]
    fn crop_rect_extracts_exact_subregion() {
        let img = RgbaImage::new(100, 80);
        let mut recipe = EditRecipe::default();
        recipe.crop_doc.crop_rect = [0.25, 0.25, 0.75, 0.75];
        assert!(!recipe.is_identity());
        let out = render_edited(&img, &recipe, None, &HashMap::new(), None);
        assert_eq!((out.width(), out.height()), (50, 40));
    }

    #[test]
    fn oklab_anchor_preserves_lit_wall_color_while_lifting_shadow() {
        let mut src = RgbaImage::new(64, 64);
        let mut gen_img = RgbaImage::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                if x < 20 {
                    // Cast shadow strip on left
                    src.put_pixel(x, y, Rgba([65, 62, 55, 255]));
                } else {
                    // Sunlit neutral ochre wall on right (68% of image)
                    src.put_pixel(x, y, Rgba([180, 165, 130, 255]));
                }
                // Simulated raw FLUX.2 output: shadow removed, but whole wall drifted warmer/brighter!
                gen_img.put_pixel(x, y, Rgba([210, 192, 135, 255]));
            }
        }
        let anchored = apply_oklab_color_anchor(&src, &gen_img, true);
        // Untouched sunlit right side must match original sunlit wall (zero color drift!)
        let lit = anchored.get_pixel(52, 32);
        assert!((lit[0] as i32 - 180).abs() <= 2, "lit R drifted: {lit:?}");
        assert!((lit[1] as i32 - 165).abs() <= 2, "lit G drifted: {lit:?}");
        assert!((lit[2] as i32 - 130).abs() <= 2, "lit B drifted: {lit:?}");
        // Shadowed left strip must be lifted close to the original sunlit wall!
        let lifted = anchored.get_pixel(6, 32);
        assert!(lifted[0] > 165 && lifted[1] > 150, "shadow did not lift: {lifted:?}");
    }

    #[test]
    fn detail_preserving_light_transfer_keeps_high_frequency_contrast() {
        let mut src = RgbaImage::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let v = if (x + y) % 2 == 0 { 90u8 } else { 140u8 };
                src.put_pixel(x, y, Rgba([v, v, v, 255]));
            }
        }
        let gen_small = RgbaImage::from_pixel(16, 16, Rgba([170, 168, 165, 255]));
        let out = apply_detail_preserving_light_transfer(&src, &gen_small);
        let p0 = out.get_pixel(30, 30)[0] as i32;
        let p1 = out.get_pixel(31, 30)[0] as i32;
        // Lighting lifted AND checkerboard high-frequency edge contrast preserved!
        assert!(p0 > 120 && p1 > 160 && (p1 - p0) >= 35, "p0={p0}, p1={p1}");
    }

    #[test]
    fn ai_layers_stack_and_remove_independently_in_render_edited() {
        let src = RgbaImage::from_pixel(16, 16, Rgba([40, 40, 40, 255]));
        let ai1 = Arc::new(RgbaImage::from_pixel(16, 16, Rgba([200, 200, 200, 255])));
        let ai2 = Arc::new(RgbaImage::from_pixel(16, 16, Rgba([100, 160, 220, 255])));
        let p1 = PathBuf::from("layer1.png");
        let p2 = PathBuf::from("layer2.png");
        let mut map = HashMap::new();
        map.insert(p1.clone(), ai1);
        map.insert(p2.clone(), ai2);

        let mut recipe = EditRecipe {
            ai_layers: vec![
                AiEditLayer {
                    kind: AiEditKind::AiLight,
                    label: "AI Light".into(),
                    result_path: p1.clone(),
                    strength: 0.5,
                },
                AiEditLayer {
                    kind: AiEditKind::DeGlare,
                    label: "De-glare".into(),
                    result_path: p2.clone(),
                    strength: 1.0,
                },
            ],
            ..Default::default()
        };
        assert!(!recipe.is_identity());
        let stacked = render_edited(&src, &recipe, None, &map, None);
        assert_eq!(stacked.get_pixel(8, 8).0, [100, 160, 220, 255]);

        // Removing the second layer keeps the first AI Light layer intact!
        recipe.ai_layers.retain(|l| l.kind != AiEditKind::DeGlare);
        let remaining = render_edited(&src, &recipe, None, &map, None);
        assert!((remaining.get_pixel(8, 8)[0] as i32 - 120).abs() <= 2);
    }

    #[test]
    fn parses_real_sd_server_and_sd_cli_progress_monotonically() {
        let j0 = serde_json::json!({"status":"running","progress":{"stage":"encoding_prompt","completed":0,"total":1}});
        let j1 = serde_json::json!({"status":"running","progress":{"stage":"sampling","completed":2,"total":4}});
        let j2 = serde_json::json!({"status":"running","progress":{"stage":"decoding","completed":1,"total":1}});
        let s0 = parse_sd_server_progress(&j0, "Balancing light…", 4, 2.0, 0.12);
        let s1 = parse_sd_server_progress(&j1, "Balancing light…", 4, 8.0, s0.fraction);
        let s2 = parse_sd_server_progress(&j2, "Balancing light…", 4, 15.0, s1.fraction);
        assert!(s0.fraction < s1.fraction && s1.fraction < s2.fraction);
        assert!(!s1.stage.contains("Denois"), "must never confuse user with Denoising label");
        assert_eq!(s1.stage, "Balancing light…");

        let p1 = parse_sd_cli_progress_line("[I] vae_encode completed in 355ms", 4, "Balancing light…").unwrap();
        let p2 = parse_sd_cli_progress_line("[I] encode_prompt completed in 1.15s", 4, "Balancing light…").unwrap();
        let p3 = parse_sd_cli_progress_line("|=============>  | 2/4 - 1.02s/it", 4, "Balancing light…").unwrap();
        let p4 = parse_sd_cli_progress_line("|================| 4/4 - 2.34s/it", 4, "Balancing light…").unwrap();
        let p5 = parse_sd_cli_progress_line("[I] vae_decode completed in 754ms", 4, "Balancing light…").unwrap();
        assert!(p1.fraction < p2.fraction && p2.fraction < p3.fraction);
        assert!(p3.fraction < p4.fraction && p4.fraction < p5.fraction);
        assert_eq!(p3.stage, "Balancing light…");
    }

    #[test]
    fn ai_cache_key_is_deterministic_and_sensitive_to_inputs() {
        let img = RgbaImage::from_pixel(64, 64, Rgba([100, 120, 140, 255]));
        let k1 = compute_ai_cache_key(&img, "deshadow", "remove shadows", None);
        let k2 = compute_ai_cache_key(&img, "deshadow", "  remove shadows ", None);
        let k3 = compute_ai_cache_key(&img, "deglare", "remove shadows", None);
        let mask = MaskData {
            width: 8,
            height: 8,
            alpha: vec![255; 64],
            inverted: false,
        };
        let k4 = compute_ai_cache_key(&img, "deshadow", "remove shadows", Some(&mask));
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k1, k4);
    }

    #[test]
    fn denoise_is_effective_at_both_preview_and_high_resolution() {
        let make_noisy = |w: u32, h: u32| -> RgbaImage {
            let mut img = RgbaImage::new(w, h);
            let mut seed = 1234567u32;
            for y in 0..h {
                for x in 0..w {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let n1 = ((seed >> 24) as i32 % 41) - 20;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let n2 = ((seed >> 24) as i32 % 41) - 20;
                    let r = (120 + n1).clamp(0, 255) as u8;
                    let g = (120 + n2).clamp(0, 255) as u8;
                    let b = (120 - n1).clamp(0, 255) as u8;
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            img
        };
        let variance = |img: &RgbaImage| -> f32 {
            let mut sum = 0.0f64;
            let mut sq = 0.0f64;
            let mut cnt = 0.0f64;
            for p in img.pixels() {
                for c in 0..3 {
                    let v = p[c] as f64;
                    sum += v;
                    sq += v * v;
                    cnt += 1.0;
                }
            }
            let mean = sum / cnt;
            (sq / cnt - mean * mean) as f32
        };

        for (w, h) in [(256, 256), (1024, 1024)] {
            let noisy = make_noisy(w, h);
            let v_before = variance(&noisy);
            let clean = edge_preserving_denoise(&noisy, 0.55, None);
            let v_after = variance(&clean);
            assert!(
                v_after < v_before * 0.30,
                "denoise too weak at {w}x{h}: before={v_before:.1} after={v_after:.1}"
            );
        }
    }

    #[test]
    fn mask_crop_rect_crops_localized_mask_and_skips_full_frame() {
        let mut small = MaskData {
            width: 100,
            height: 100,
            alpha: vec![0; 10_000],
            inverted: false,
        };
        for y in 40..50 {
            for x in 40..50 {
                small.alpha[y * 100 + x] = 255;
            }
        }
        let rect = compute_mask_crop_rect(1600, 1200, &small).expect("should crop localized mask");
        assert!(rect.2 >= 512 && rect.3 >= 512);
        assert!(rect.2 < 1600 && rect.3 < 1200);
        assert!(rect.0 <= 640 && rect.0 + rect.2 >= 800);

        let full = MaskData {
            width: 100,
            height: 100,
            alpha: vec![255; 10_000],
            inverted: false,
        };
        assert!(compute_mask_crop_rect(1600, 1200, &full).is_none());
    }

    #[test]
    fn base64_roundtrip_matches_bytes() {
        let sample: Vec<u8> = (0u8..=255).collect();
        let enc = base64_encode(&sample);
        assert_eq!(base64_decode(&enc).unwrap(), sample);
        assert_eq!(
            base64_decode(&format!("data:image/png;base64,{enc}")).unwrap(),
            sample
        );
    }

    #[test]
    fn mask_border_color_lock_cancels_color_and_exposure_drift() {
        let orig = RgbaImage::from_pixel(64, 64, Rgba([160, 140, 110, 255]));
        // Simulated drifted model output: brighter + strong magenta/blue tint shift
        let drifted = RgbaImage::from_pixel(64, 64, Rgba([205, 160, 165, 255]));
        let mut mask = MaskData {
            width: 64,
            height: 64,
            alpha: vec![0; 64 * 64],
            inverted: false,
        };
        for y in 24..40 {
            for x in 24..40 {
                mask.alpha[y * 64 + x] = 255;
            }
        }
        let aligned = align_oklab_to_mask_border(&orig, &drifted, &mask, None, 64, 64);
        let p = aligned.get_pixel(32, 32);
        assert!((p[0] as i32 - 160).abs() <= 4, "R drift: {}", p[0]);
        assert!((p[1] as i32 - 140).abs() <= 4, "G drift: {}", p[1]);
        assert!((p[2] as i32 - 110).abs() <= 4, "B drift: {}", p[2]);
    }

    #[test]
    fn dilated_mask_expands_silhouette_and_paints_magenta() {
        let mut mask = MaskData {
            width: 100,
            height: 100,
            alpha: vec![0; 10_000],
            inverted: false,
        };
        for y in 45..55 {
            for x in 45..55 {
                mask.alpha[y * 100 + x] = 255;
            }
        }
        let dil = mask.dilated(0.04);
        assert_eq!(dil.alpha[42 * 100 + 50], 255);
        assert_eq!(dil.alpha[57 * 100 + 50], 255);
        assert_eq!(dil.alpha[10 * 100 + 10], 0);

        let src = RgbaImage::from_pixel(100, 100, Rgba([40, 80, 120, 255]));
        let painted = paint_magenta_mask(&src, &dil);
        assert_eq!(painted.get_pixel(50, 42).0, [255, 0, 255, 255]);
        assert_eq!(painted.get_pixel(10, 10).0, [40, 80, 120, 255]);
    }

    #[test]
    fn erase_inner_composite_discards_outer_magenta_fringe() {
        let mut mask = MaskData {
            width: 200,
            height: 200,
            alpha: vec![0; 40_000],
            inverted: false,
        };
        for y in 80..120 {
            for x in 80..120 {
                mask.alpha[y * 200 + x] = 255;
            }
        }
        let paint_mask = mask.dilated(0.024);
        let comp_mask = mask.dilated(0.010);
        let src = RgbaImage::from_pixel(200, 200, Rgba([180, 205, 230, 255]));
        // Simulate model output that cleanly fills interior with sky blue, EXCEPT leaves a bright
        // magenta fringe right along the outer boundary of paint_mask.
        let mut gen_with_fringe = src.clone();
        for y in 0..200 {
            let v = (y as f32 + 0.5) / 200.0;
            for x in 0..200 {
                let u = (x as f32 + 0.5) / 200.0;
                let pm = paint_mask.sample(u, v);
                if pm > 0.25 && pm < 0.75 {
                    gen_with_fringe.put_pixel(x, y, Rgba([255, 0, 255, 255]));
                }
            }
        }
        let result = composite_through_mask(&src, &gen_with_fringe, &comp_mask);
        for p in result.pixels() {
            let magenta_score = (p[0] as i32 + p[2] as i32) / 2 - p[1] as i32;
            assert!(
                magenta_score < 20,
                "Unexpected magenta fringe pixel leaked into final erase output: {:?}",
                p.0
            );
        }
    }

    #[test]
    fn selection_lasso_is_hires_and_antialiased() {
        let mut mask = MaskData::new_for_image(2000, 1500);
        assert_eq!(mask.width, 1536);
        let mut pts = Vec::new();
        for i in 0..24 {
            let a = (i as f32 / 24.0) * std::f32::consts::TAU;
            pts.push((0.5 + 0.18 * a.cos(), 0.5 + 0.18 * a.sin()));
        }
        pts.push(pts[0]);
        mask.apply_selection_stroke(&pts, 0.02, true);
        let aa_pixels = mask.alpha.iter().filter(|&&a| a > 0 && a < 255).count();
        assert!(aa_pixels > 200, "Expected anti-aliased edge pixels, got {aa_pixels}");
    }

    #[test]
    fn selection_overlay_has_clear_interior_dark_scrim_and_smooth_zoomed_outline() {
        let mut mask = MaskData::new_for_image(1200, 900);
        let mut pts = Vec::new();
        for i in 0..32 {
            let a = (i as f32 / 32.0) * std::f32::consts::TAU;
            pts.push((0.5 + 0.22 * a.cos(), 0.5 + 0.22 * a.sin()));
        }
        pts.push(pts[0]);
        mask.apply_selection_stroke(&pts, 0.02, true);

        // Full view: center inside selection must be 100% transparent (zero milky fog), outside must be dark scrim
        let full = render_selection_overlay_bgra(&mask, [0.0, 0.0, 1.0, 1.0], 400, 300, 1.0);
        let center = full.get_pixel(200, 150).0;
        assert_eq!(center[3], 0, "Selected interior must stay crystal clear (alpha=0), got {center:?}");
        let outside = full.get_pixel(10, 10).0;
        assert!(
            outside[3] >= 80 && outside[0] <= 24 && outside[1] <= 24 && outside[2] <= 24,
            "Outside selection should be clean dark scrim, got {outside:?}"
        );

        // 4x zoomed view crossing the top edge of the circle: hairline must have crisp luminous core + smooth AA
        let zoomed = render_selection_overlay_bgra(&mask, [0.38, 0.22, 0.62, 0.40], 480, 360, 1.0);
        let bright_hairline = zoomed
            .pixels()
            .filter(|p| p.0[3] > 200 && p.0[0] > 235 && p.0[1] > 235 && p.0[2] > 235)
            .count();
        let aa_edge = zoomed
            .pixels()
            .filter(|p| p.0[3] > 20 && p.0[3] < 200 && p.0[2] > 100)
            .count();
        assert!(bright_hairline > 80, "Expected crisp luminous white hairline at 4x zoom, got {bright_hairline}");
        assert!(aa_edge > 120, "Expected smooth subpixel AA transition pixels at 4x zoom, got {aa_edge}");
    }
}
