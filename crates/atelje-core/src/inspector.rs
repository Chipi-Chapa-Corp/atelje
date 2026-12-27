use image::RgbImage;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IssueKind {
    Straighten { angle_deg: f32 },
    LiftShadows { strength: f32 },
    RecoverHighlights { strength: f32 },
    Dehaze { strength: f32 },
    Denoise { strength: f32 },
    DocumentScan,
    SoftFocus,
    Glare,
    HarshShadows,
    Underexposed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoIssue {
    pub kind: IssueKind,
    pub label: String,
    pub detail: String,
}

pub fn inspect_thumbnail(img: &RgbImage, sharpness: f32) -> Vec<PhotoIssue> {
    let w = img.width();
    let h = img.height();
    if w < 16 || h < 16 {
        return Vec::new();
    }

    let n = (w * h) as f32;
    let mut lumas = Vec::with_capacity((w * h) as usize);
    let mut dark_min_channel = 0.0f32;
    let mut overexp_count = 0usize;
    let mut deep_shadow_count = 0usize;
    let mut bright_white_count = 0usize;
    let mut low_sat_bright = 0usize;

    for p in img.pixels() {
        let r = p[0] as f32 / 255.0;
        let g = p[1] as f32 / 255.0;
        let b = p[2] as f32 / 255.0;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        lumas.push(luma);
        dark_min_channel += r.min(g).min(b);
        if luma > 0.94 {
            overexp_count += 1;
        }
        if luma < 0.14 {
            deep_shadow_count += 1;
        }
        if luma > 0.72 {
            bright_white_count += 1;
            let sat = r.max(g).max(b) - r.min(g).min(b);
            if sat < 0.12 {
                low_sat_bright += 1;
            }
        }
    }

    let mean_luma = lumas.iter().sum::<f32>() / n;
    let luma_std = (lumas
        .iter()
        .map(|&v| {
            let d = v - mean_luma;
            d * d
        })
        .sum::<f32>()
        / n)
        .sqrt();
    let mean_dark = dark_min_channel / n;
    let overexp_ratio = overexp_count as f32 / n;
    let shadow_ratio = deep_shadow_count as f32 / n;
    let paper_ratio = low_sat_bright as f32 / n;

    let mut issues = Vec::new();

    // 1. Document detection (high-contrast bright low-saturation page with dark ink edges)
    if paper_ratio > 0.52 && bright_white_count as f32 / n > 0.58 && sharpness > 0.42 {
        issues.push(PhotoIssue {
            kind: IssueKind::DocumentScan,
            label: "Scan document".into(),
            detail: "auto".into(),
        });
    }

    // 2. Horizon tilt detection via dominant near-horizontal gradient orientation
    if let Some(angle) = estimate_horizon_tilt(&lumas, w as usize, h as usize) {
        issues.push(PhotoIssue {
            kind: IssueKind::Straighten { angle_deg: angle },
            label: "Straighten".into(),
            detail: format!("{:+.1}°", angle),
        });
    }

    // 3. Atmospheric haze or window glare wash (elevated dark channel + compressed midtones)
    if mean_luma > 0.34 && mean_dark > 0.25 && luma_std < 0.20 && paper_ratio < 0.45 {
        let strength = ((mean_dark - 0.20) * 140.0).clamp(15.0, 48.0).round();
        issues.push(PhotoIssue {
            kind: IssueKind::Dehaze { strength },
            label: "Dehaze".into(),
            detail: format!("+{}", strength as i32),
        });
        if overexp_ratio > 0.04 {
            issues.push(PhotoIssue {
                kind: IssueKind::Glare,
                label: "Glare".into(),
                detail: "AI".into(),
            });
        }
    }

    // 4. Highlight recovery (bright clipped sky / specular glare > 6%)
    if overexp_ratio > 0.06 && paper_ratio < 0.45 {
        let strength = (overexp_ratio * 220.0).clamp(16.0, 55.0).round();
        issues.push(PhotoIssue {
            kind: IssueKind::RecoverHighlights { strength },
            label: "Recover sky".into(),
            detail: format!("-{}", strength as i32),
        });
    }

    // 5. Shadow lift / harsh cast shadows / underexposure
    if mean_luma < 0.24 && shadow_ratio > 0.36 {
        issues.push(PhotoIssue {
            kind: IssueKind::Underexposed,
            label: "Low light".into(),
            detail: "AI".into(),
        });
    } else if shadow_ratio > 0.20 && (0.22..0.58).contains(&mean_luma) {
        let strength = ((shadow_ratio - 0.14) * 125.0).clamp(14.0, 42.0).round();
        issues.push(PhotoIssue {
            kind: IssueKind::LiftShadows { strength },
            label: "Lift shadows".into(),
            detail: format!("+{}", strength as i32),
        });
        if luma_std > 0.27 && overexp_ratio > 0.03 {
            issues.push(PhotoIssue {
                kind: IssueKind::HarshShadows,
                label: "Harsh shadow".into(),
                detail: "AI".into(),
            });
        }
    }

    // 6. Flat-patch High-ISO noise estimator
    if mean_luma < 0.38 {
        let flat_noise = estimate_flat_patch_noise(&lumas, w as usize, h as usize);
        if flat_noise > 0.012 {
            let strength = ((flat_noise - 0.009) * 1800.0).clamp(16.0, 50.0).round();
            issues.push(PhotoIssue {
                kind: IssueKind::Denoise { strength },
                label: "Denoise".into(),
                detail: format!("{}", strength as i32),
            });
        }
    }

    // 7. Soft focus / motion blur warning
    if sharpness < 0.24 {
        issues.push(PhotoIssue {
            kind: IssueKind::SoftFocus,
            label: "Soft focus".into(),
            detail: "+28".into(),
        });
    }

    issues.truncate(4);
    issues
}

fn estimate_horizon_tilt(luma: &[f32], w: usize, h: usize) -> Option<f32> {
    // Weighted histogram of near-horizontal edge orientations (-8°..+8° in 0.25° bins)
    const BINS: usize = 65;
    let mut hist = [0.0f32; BINS];
    let mut total_horiz = 0.0f32;

    for y in (h / 5)..((h * 4) / 5) {
        for x in 2..(w - 2) {
            let gx = luma[y * w + x + 1] - luma[y * w + x - 1];
            let gy = luma[(y + 1) * w + x] - luma[(y - 1) * w + x];
            let mag = (gx * gx + gy * gy).sqrt();
            if mag < 0.12 {
                continue;
            }
            if gy.abs() > gx.abs() * 3.2 {
                let deg = (gx / gy).atan().to_degrees();
                if deg.abs() <= 8.0 {
                    let bin = ((deg + 8.0) * 4.0).round() as usize;
                    if bin < BINS {
                        hist[bin] += mag;
                        total_horiz += mag;
                    }
                }
            }
        }
    }

    if total_horiz < (w as f32 * 0.65) {
        return None;
    }

    let mut best_bin = 32usize;
    let mut best_val = 0.0f32;
    for i in 1..(BINS - 1) {
        let v = hist[i - 1] * 0.5 + hist[i] + hist[i + 1] * 0.5;
        if v > best_val {
            best_val = v;
            best_bin = i;
        }
    }

    let dominance = best_val / total_horiz.max(1e-5);
    let angle = best_bin as f32 * 0.25 - 8.0;
    if dominance > 0.22 && angle.abs() >= 0.7 && angle.abs() <= 6.5 {
        Some((-angle * 10.0).round() / 10.0)
    } else {
        None
    }
}

fn estimate_flat_patch_noise(luma: &[f32], w: usize, h: usize) -> f32 {
    let mut grads = Vec::with_capacity((w * h) / 4);
    let mut laps = Vec::with_capacity((w * h) / 4);

    for y in (1..(h - 1)).step_by(2) {
        for x in (1..(w - 1)).step_by(2) {
            let c = luma[y * w + x];
            let gx = (luma[y * w + x + 1] - luma[y * w + x - 1]).abs();
            let gy = (luma[(y + 1) * w + x] - luma[(y - 1) * w + x]).abs();
            let g = gx + gy;
            let lap = (4.0 * c
                - luma[y * w + x - 1]
                - luma[y * w + x + 1]
                - luma[(y - 1) * w + x]
                - luma[(y + 1) * w + x])
                .abs();
            grads.push(g);
            laps.push(lap);
        }
    }
    if grads.len() < 32 {
        return 0.0;
    }
    let mut sorted_g = grads.clone();
    sorted_g.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let flat_cutoff = sorted_g[(sorted_g.len() * 35) / 100];

    let mut flat_laps: Vec<f32> = grads
        .iter()
        .zip(laps.iter())
        .filter(|(g, _)| **g <= flat_cutoff)
        .map(|(_, l)| *l)
        .collect();
    if flat_laps.is_empty() {
        return 0.0;
    }
    flat_laps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    flat_laps[flat_laps.len() / 2] * 0.25
}
