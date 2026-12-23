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
                seed_rgb: 0xA8C7FA,
                dark: true,
                surface_dim: 0x111114,
                surface: 0x16161A,
                surface_low: 0x1B1B20,
                surface_container: 0x222228,
                surface_high: 0x2C2C34,
                surface_highest: 0x373742,
                on_surface: 0xF2F1F6,
                on_surface_variant: 0xB4B3BE,
                outline_variant: 0x444450,
                primary: 0xA8C7FA,
                on_primary: 0x062E6F,
                primary_container: 0x1B4B98,
                on_primary_container: 0xD8E6FF,
                secondary_container: 0x333947,
                on_secondary_container: 0xE0E7F6,
                tertiary: 0x82D9AA,
                on_tertiary: 0x003821,
                tertiary_container: 0x165136,
                on_tertiary_container: 0xC2F5D8,
                error: 0xF2B8B5,
                error_container: 0x7A2727,
                on_error_container: 0xFFDAD6,
            }
        } else {
            Self {
                seed_rgb: 0x1A5CC8,
                dark: false,
                surface_dim: 0xE8EAF0,
                surface: 0xF8F9FC,
                surface_low: 0xF2F4F8,
                surface_container: 0xECEEF4,
                surface_high: 0xE4E7F0,
                surface_highest: 0xDCE0EB,
                on_surface: 0x18191E,
                on_surface_variant: 0x525563,
                outline_variant: 0xC6CAD6,
                primary: 0x1A5CC8,
                on_primary: 0xFFFFFF,
                primary_container: 0xD6E4FF,
                on_primary_container: 0x062B66,
                secondary_container: 0xE0E5F0,
                on_secondary_container: 0x1E2533,
                tertiary: 0x166B44,
                on_tertiary: 0xFFFFFF,
                tertiary_container: 0xC4F1D7,
                on_tertiary_container: 0x053820,
                error: 0xB3261E,
                error_container: 0xF9DEDC,
                on_error_container: 0x410E0B,
            }
        }
    }

    pub fn from_seed_rgb(rgb: u32, dark: bool) -> Self {
        let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
        let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
        let b = (rgb & 0xFF) as f32 / 255.0;
        let (h, s, _) = rgb_to_hsl(r, g, b);
        Self::from_seed_hue(h, s.clamp(0.28, 0.56), dark)
    }

    pub fn from_seed_hue(hue: f32, chroma: f32, dark: bool) -> Self {
        let h = hue.rem_euclid(360.0);
        // Keep dark neutral surfaces ultra-clean graphite (never muddy brown/olive!)
        let neutral_s = (chroma * 0.05).clamp(0.015, 0.035);
        let accent_s = (chroma * 0.68 + 0.24).clamp(0.40, 0.62);
        let tertiary_h = 152.0;

        if dark {
            Self {
                seed_rgb: hsl_to_u32(h, accent_s, 0.76),
                dark: true,
                surface_dim: hsl_to_u32(h, neutral_s, 0.068),
                surface: hsl_to_u32(h, neutral_s, 0.088),
                surface_low: hsl_to_u32(h, neutral_s, 0.112),
                surface_container: hsl_to_u32(h, neutral_s, 0.140),
                surface_high: hsl_to_u32(h, neutral_s, 0.180),
                surface_highest: hsl_to_u32(h, neutral_s, 0.225),
                on_surface: 0xF2F1F6,
                on_surface_variant: 0xB4B3BE,
                outline_variant: hsl_to_u32(h, neutral_s, 0.29),
                primary: hsl_to_u32(h, accent_s, 0.78),
                on_primary: hsl_to_u32(h, accent_s * 0.85, 0.15),
                primary_container: hsl_to_u32(h, accent_s * 0.76, 0.27),
                on_primary_container: hsl_to_u32(h, accent_s * 0.90, 0.90),
                secondary_container: hsl_to_u32(h, neutral_s * 2.5, 0.24),
                on_secondary_container: 0xE4E6F0,
                tertiary: hsl_to_u32(tertiary_h, 0.52, 0.68),
                on_tertiary: 0x003821,
                tertiary_container: hsl_to_u32(tertiary_h, 0.54, 0.21),
                on_tertiary_container: 0xC2F5D8,
                error: 0xF2B8B5,
                error_container: 0x7A2727,
                on_error_container: 0xFFDAD6,
            }
        } else {
            Self {
                seed_rgb: hsl_to_u32(h, accent_s, 0.44),
                dark: false,
                surface_dim: hsl_to_u32(h, neutral_s * 1.4, 0.91),
                surface: hsl_to_u32(h, neutral_s, 0.97),
                surface_low: hsl_to_u32(h, neutral_s * 1.1, 0.95),
                surface_container: hsl_to_u32(h, neutral_s * 1.2, 0.92),
                surface_high: hsl_to_u32(h, neutral_s * 1.3, 0.89),
                surface_highest: hsl_to_u32(h, neutral_s * 1.4, 0.85),
                on_surface: 0x18191E,
                on_surface_variant: 0x525563,
                outline_variant: 0xC6CAD6,
                primary: hsl_to_u32(h, accent_s * 0.9, 0.40),
                on_primary: 0xFFFFFF,
                primary_container: hsl_to_u32(h, accent_s * 0.85, 0.88),
                on_primary_container: hsl_to_u32(h, accent_s * 0.9, 0.16),
                secondary_container: hsl_to_u32(h, neutral_s * 2.2, 0.88),
                on_secondary_container: 0x1E2533,
                tertiary: 0x166B44,
                on_tertiary: 0xFFFFFF,
                tertiary_container: 0xC4F1D7,
                on_tertiary_container: 0x053820,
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
