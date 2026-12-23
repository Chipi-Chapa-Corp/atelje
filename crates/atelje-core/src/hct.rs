use image::RgbImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3Scheme {
    pub seed_rgb: u32,
    pub dark: bool,
    pub surface_dim: u32,
    pub surface: u32,
    pub surface_low: u32,
    pub surface_container: u32,
    pub surface_high: u32,
    pub surface_highest: u32,
    pub on_surface: u32,
    pub on_surface_variant: u32,
    pub outline_variant: u32,
    pub primary: u32,
    pub on_primary: u32,
    pub primary_container: u32,
    pub on_primary_container: u32,
    pub secondary_container: u32,
    pub on_secondary_container: u32,
    pub tertiary: u32,
    pub on_tertiary: u32,
    pub tertiary_container: u32,
    pub on_tertiary_container: u32,
    pub error: u32,
    pub error_container: u32,
    pub on_error_container: u32,
}

impl M3Scheme {
    pub fn warm_default(dark: bool) -> Self {
        if dark {
            Self {
                seed_rgb: 0xF2C682,
                dark: true,
                surface_dim: 0x12110F,
                surface: 0x161412,
                surface_low: 0x1B1916,
                surface_container: 0x23201C,
                surface_high: 0x2E2A24,
                surface_highest: 0x3B362F,
                on_surface: 0xEFE9DF,
                on_surface_variant: 0xC2B8AA,
                outline_variant: 0x4C463D,
                primary: 0xF2C682,
                on_primary: 0x422900,
                primary_container: 0x5C3E0E,
                on_primary_container: 0xFFE0B0,
                secondary_container: 0x474137,
                on_secondary_container: 0xF0E6D6,
                tertiary: 0xB6D3A2,
                on_tertiary: 0x213615,
                tertiary_container: 0x344B27,
                on_tertiary_container: 0xD2EEBD,
                error: 0xF2B8B5,
                error_container: 0x662924,
                on_error_container: 0xFFDAD6,
            }
        } else {
            Self::from_seed_hue(36.0, 0.42, false)
        }
    }

    pub fn from_seed_rgb(rgb: u32, dark: bool) -> Self {
        let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
        let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
        let b = (rgb & 0xFF) as f32 / 255.0;
        let (h, s, _) = rgb_to_hsl(r, g, b);
        Self::from_seed_hue(h, s.clamp(0.24, 0.46), dark)
    }

    pub fn from_seed_hue(hue: f32, chroma: f32, dark: bool) -> Self {
        let h = hue.rem_euclid(360.0);
        let neutral_s = (chroma * 0.11).clamp(0.04, 0.07);
        let accent_s = (chroma * 0.65 + 0.18).clamp(0.32, 0.48);
        let tertiary_h = (h + 72.0).rem_euclid(360.0);
        let tertiary_s = (accent_s * 0.68).clamp(0.24, 0.38);

        if dark {
            Self {
                seed_rgb: hsl_to_u32(h, accent_s, 0.72),
                dark: true,
                surface_dim: hsl_to_u32(h, neutral_s, 0.068),
                surface: hsl_to_u32(h, neutral_s, 0.082),
                surface_low: hsl_to_u32(h, neutral_s, 0.102),
                surface_container: hsl_to_u32(h, neutral_s, 0.128),
                surface_high: hsl_to_u32(h, neutral_s, 0.165),
                surface_highest: hsl_to_u32(h, neutral_s, 0.215),
                on_surface: hsl_to_u32(h, neutral_s * 0.7, 0.915),
                on_surface_variant: hsl_to_u32(h, neutral_s * 0.9, 0.73),
                outline_variant: hsl_to_u32(h, neutral_s, 0.28),
                primary: hsl_to_u32(h, accent_s, 0.73),
                on_primary: hsl_to_u32(h, accent_s * 0.85, 0.14),
                primary_container: hsl_to_u32(h, accent_s * 0.72, 0.22),
                on_primary_container: hsl_to_u32(h, accent_s * 0.88, 0.86),
                secondary_container: hsl_to_u32(h, neutral_s * 1.8, 0.24),
                on_secondary_container: hsl_to_u32(h, neutral_s * 1.1, 0.90),
                tertiary: hsl_to_u32(tertiary_h, tertiary_s, 0.72),
                on_tertiary: hsl_to_u32(tertiary_h, tertiary_s, 0.14),
                tertiary_container: hsl_to_u32(tertiary_h, tertiary_s * 0.78, 0.23),
                on_tertiary_container: hsl_to_u32(tertiary_h, tertiary_s * 0.9, 0.86),
                error: 0xF2B8B5,
                error_container: 0x662924,
                on_error_container: 0xFFDAD6,
            }
        } else {
            Self {
                seed_rgb: hsl_to_u32(h, accent_s, 0.45),
                dark: false,
                surface_dim: hsl_to_u32(h, neutral_s * 1.2, 0.91),
                surface: hsl_to_u32(h, neutral_s * 1.1, 0.96),
                surface_low: hsl_to_u32(h, neutral_s * 1.1, 0.94),
                surface_container: hsl_to_u32(h, neutral_s * 1.2, 0.91),
                surface_high: hsl_to_u32(h, neutral_s * 1.25, 0.87),
                surface_highest: hsl_to_u32(h, neutral_s * 1.3, 0.83),
                on_surface: hsl_to_u32(h, neutral_s, 0.12),
                on_surface_variant: hsl_to_u32(h, neutral_s, 0.34),
                outline_variant: hsl_to_u32(h, neutral_s, 0.76),
                primary: hsl_to_u32(h, accent_s * 0.88, 0.34),
                on_primary: 0xFFFFFF,
                primary_container: hsl_to_u32(h, accent_s * 0.85, 0.85),
                on_primary_container: hsl_to_u32(h, accent_s * 0.95, 0.14),
                secondary_container: hsl_to_u32(h, neutral_s * 1.8, 0.84),
                on_secondary_container: hsl_to_u32(h, neutral_s * 1.2, 0.16),
                tertiary: hsl_to_u32(tertiary_h, tertiary_s * 0.9, 0.34),
                on_tertiary: 0xFFFFFF,
                tertiary_container: hsl_to_u32(tertiary_h, tertiary_s * 0.85, 0.84),
                on_tertiary_container: hsl_to_u32(tertiary_h, tertiary_s * 0.9, 0.15),
                error: 0xB3261E,
                error_container: 0xF9DEDC,
                on_error_container: 0x410E0B,
            }
        }
    }
}

pub fn extract_seed_rgb(img: &RgbImage) -> u32 {
    let mut hue_weights = [0.0f32; 36];
    let mut hue_sat_sum = [0.0f32; 36];
    let step = ((img.width() * img.height()) / 4096).max(1) as usize;
    let raw = img.as_raw();
    let total_px = (img.width() * img.height()) as usize;

    for idx in (0..total_px).step_by(step) {
        let base = idx * 3;
        let r = raw[base] as f32 / 255.0;
        let g = raw[base + 1] as f32 / 255.0;
        let b = raw[base + 2] as f32 / 255.0;
        let (h, s, l) = rgb_to_hsl(r, g, b);
        if s < 0.16 || l < 0.10 || l > 0.92 {
            continue;
        }
        let bin = ((h / 10.0).floor() as usize).min(35);
        let l_weight = 1.0 - (l - 0.5).abs() * 1.4;
        let w = (s * s) * l_weight.max(0.15);
        hue_weights[bin] += w;
        hue_sat_sum[bin] += s * w;
    }

    let mut best_bin = 3usize;
    let mut best_w = 0.0f32;
    for (i, &w) in hue_weights.iter().enumerate() {
        let smoothed = w
            + 0.45 * hue_weights[(i + 35) % 36]
            + 0.45 * hue_weights[(i + 1) % 36];
        if smoothed > best_w {
            best_w = smoothed;
            best_bin = i;
        }
    }

    if best_w < 1.0 {
        return hsl_to_u32(36.0, 0.56, 0.68);
    }
    let avg_s = (hue_sat_sum[best_bin] / hue_weights[best_bin].max(1e-4)).clamp(0.38, 0.72);
    let hue = best_bin as f32 * 10.0 + 5.0;
    hsl_to_u32(hue, avg_s, 0.62)
}

pub fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

pub fn hsl_to_u32(h: f32, s: f32, l: f32) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r, g, b) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let ri = ((r + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    let gi = ((g + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    let bi = ((b + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (ri << 16) | (gi << 8) | bi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_dominant_warm_seed_and_builds_dark_light_schemes() {
        let mut img = RgbImage::new(32, 32);
        for p in img.pixels_mut() {
            *p = image::Rgb([220, 140, 50]);
        }
        let seed = extract_seed_rgb(&img);
        let dark = M3Scheme::from_seed_rgb(seed, true);
        let light = M3Scheme::from_seed_rgb(seed, false);
        assert!(dark.dark);
        assert!(!light.dark);
        assert_ne!(dark.surface_dim, dark.surface_high);
        assert_ne!(light.surface_dim, light.primary);
    }
}
