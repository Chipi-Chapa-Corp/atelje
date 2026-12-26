use image::RgbImage;

use crate::library::PhotoItem;

pub const DESCRIPTOR_DIM: usize = 96;

#[derive(Debug, Clone)]
pub struct PhotoStack {
    pub id: usize,
    pub photo_indices: Vec<usize>,
    pub best_idx: usize,
}

impl PhotoStack {
    pub fn len(&self) -> usize {
        self.photo_indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.photo_indices.is_empty()
    }

    pub fn is_burst(&self) -> bool {
        self.photo_indices.len() > 1
    }
}

#[derive(Debug, Clone)]
pub struct PhotoAnalysis {
    pub descriptor: [f32; DESCRIPTOR_DIM],
    pub sharpness: f32,
    pub quality_score: f32,
    pub focus_point: (f32, f32),
}

pub fn analyze_thumbnail(thumb: &RgbImage) -> PhotoAnalysis {
    let w = thumb.width().max(1);
    let h = thumb.height().max(1);
    let mut desc = [0.0f32; DESCRIPTOR_DIM];

    // 1. 8x8 spatial luminance grid (64 dims) — robust structural similarity
    for gy in 0..8usize {
        for gx in 0..8usize {
            let x0 = (gx as u32 * w) / 8;
            let x1 = (((gx + 1) as u32 * w) / 8).max(x0 + 1).min(w);
            let y0 = (gy as u32 * h) / 8;
            let y1 = (((gy + 1) as u32 * h) / 8).max(y0 + 1).min(h);
            let mut sum = 0.0f32;
            let mut cnt = 0.0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = thumb.get_pixel(x, y);
                    let luma = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
                    sum += luma;
                    cnt += 1.0;
                }
            }
            desc[gy * 8 + gx] = sum / cnt.max(1.0);
        }
    }

    // Mean-center structural luminance so lighting shifts don't break duplicate matching
    let mean_l: f32 = desc[..64].iter().sum::<f32>() / 64.0;
    for v in &mut desc[..64] {
        *v -= mean_l;
    }

    // 2. 4x4 chromaticity grid (16 R-G + 16 B-Y = 32 dims)
    for gy in 0..4usize {
        for gx in 0..4usize {
            let x0 = (gx as u32 * w) / 4;
            let x1 = (((gx + 1) as u32 * w) / 4).max(x0 + 1).min(w);
            let y0 = (gy as u32 * h) / 4;
            let y1 = (((gy + 1) as u32 * h) / 4).max(y0 + 1).min(h);
            let mut rg = 0.0f32;
            let mut by = 0.0f32;
            let mut cnt = 0.0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = thumb.get_pixel(x, y);
                    let r = p[0] as f32 / 255.0;
                    let g = p[1] as f32 / 255.0;
                    let b = p[2] as f32 / 255.0;
                    rg += r - g;
                    by += b - 0.5 * (r + g);
                    cnt += 1.0;
                }
            }
            let idx = gy * 4 + gx;
            desc[64 + idx] = (rg / cnt.max(1.0)) * 0.7;
            desc[80 + idx] = (by / cnt.max(1.0)) * 0.7;
        }
    }

    // L2 normalize descriptor
    let norm = desc.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
    for v in &mut desc {
        *v /= norm;
    }

    // 3. Sharpness (Laplacian variance) + auto focus-point grid (6x6)
    let mut cell_energy = [0.0f32; 36];
    let mut total_lap = 0.0f32;
    let mut total_lap_sq = 0.0f32;
    let mut lap_cnt = 0.0f32;
    let mut lum_sum = 0.0f32;
    let mut lum_sq_sum = 0.0f32;
    let mut clipped = 0.0f32;

    if w >= 3 && h >= 3 {
        let luma_at = |x: u32, y: u32| -> f32 {
            let p = thumb.get_pixel(x, y);
            0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
        };
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let c = luma_at(x, y);
                let lap = (4.0 * c
                    - luma_at(x - 1, y)
                    - luma_at(x + 1, y)
                    - luma_at(x, y - 1)
                    - luma_at(x, y + 1))
                .abs();
                total_lap += lap;
                total_lap_sq += lap * lap;
                lap_cnt += 1.0;

                let l01 = c / 255.0;
                lum_sum += l01;
                lum_sq_sum += l01 * l01;
                if l01 > 0.97 || l01 < 0.02 {
                    clipped += 1.0;
                }

                let gx = ((x * 6) / w).min(5) as usize;
                let gy = ((y * 6) / h).min(5) as usize;
                cell_energy[gy * 6 + gx] += lap;
            }
        }
    }

    let mean_lap = total_lap / lap_cnt.max(1.0);
    let lap_var = (total_lap_sq / lap_cnt.max(1.0) - mean_lap * mean_lap).max(0.0);
    let sharpness = (lap_var.sqrt() / 28.0).clamp(0.0, 1.5);

    let mean_luma = lum_sum / lap_cnt.max(1.0);
    let contrast = (lum_sq_sum / lap_cnt.max(1.0) - mean_luma * mean_luma)
        .max(0.0)
        .sqrt();
    let clip_ratio = clipped / lap_cnt.max(1.0);

    // Weighted focus point: Gaussian prior around upper-center subject area
    let mut best_cell = 8usize;
    let mut best_score = -1.0f32;
    for gy in 0..6usize {
        for gx in 0..6usize {
            let cx = (gx as f32 + 0.5) / 6.0;
            let cy = (gy as f32 + 0.5) / 6.0;
            let d2 = (cx - 0.5).powi(2) + (cy - 0.34).powi(2);
            let center_bias = (-d2 / 0.14).exp();
            let score = cell_energy[gy * 6 + gx] * center_bias;
            if score > best_score {
                best_score = score;
                best_cell = gy * 6 + gx;
            }
        }
    }
    let focus_point = (
        ((best_cell % 6) as f32 + 0.5) / 6.0,
        ((best_cell / 6) as f32 + 0.5) / 6.0,
    );

    let exposure_penalty = (mean_luma - 0.48).abs() * 0.65 + clip_ratio * 0.9;
    let quality_score = (sharpness * 0.62 + (contrast * 1.4).min(0.45) - exposure_penalty * 0.4)
        .clamp(0.05, 1.0);

    PhotoAnalysis {
        descriptor: desc,
        sharpness,
        quality_score,
        focus_point,
    }
}

pub fn cosine_sim(a: &[f32; DESCRIPTOR_DIM], b: &[f32; DESCRIPTOR_DIM]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

/// Shift-tolerant similarity allowing ±1 cell (±12.5% frame pan/tilt) on the 8×8 structural grid.
/// Recovers handheld burst shots where the camera shifted or the subject hopped slightly.
pub fn shift_tolerant_sim(a: &[f32; DESCRIPTOR_DIM], b: &[f32; DESCRIPTOR_DIM]) -> f32 {
    let mut best = cosine_sim(a, b);
    let mut cdot = 0.0f32;
    let mut cna = 0.0f32;
    let mut cnb = 0.0f32;
    for k in 64..DESCRIPTOR_DIM {
        cdot += a[k] * b[k];
        cna += a[k] * a[k];
        cnb += b[k] * b[k];
    }
    let c_sim = cdot / (cna * cnb).sqrt().max(1e-6);

    for dy in -1isize..=1 {
        for dx in -1isize..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let mut dot = 0.0f32;
            let mut na = 0.0f32;
            let mut nb = 0.0f32;
            for y in 0..8isize {
                let yy = y + dy;
                if !(0..8).contains(&yy) {
                    continue;
                }
                for x in 0..8isize {
                    let xx = x + dx;
                    if !(0..8).contains(&xx) {
                        continue;
                    }
                    let va = a[(y * 8 + x) as usize];
                    let vb = b[(yy * 8 + xx) as usize];
                    dot += va * vb;
                    na += va * va;
                    nb += vb * vb;
                }
            }
            let l_sim = dot / (na * nb).sqrt().max(1e-6);
            let combined = 0.80 * l_sim + 0.20 * c_sim;
            if combined > best {
                best = combined;
            }
        }
    }
    best
}

pub fn build_stacks(
    photos: &mut [PhotoItem],
    descriptors: &[[f32; DESCRIPTOR_DIM]],
    threshold: f32,
) -> Vec<PhotoStack> {
    let n = photos.len();
    if n == 0 {
        return Vec::new();
    }

    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn union(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    }

    // Compare each photo with neighbors inside a sliding window + global high-similarity check
    for i in 0..n {
        let window_end = (i + 24).min(n);
        for j in (i + 1)..window_end {
            let aspect_diff = (photos[i].aspect - photos[j].aspect).abs();
            if aspect_diff > 0.25 {
                continue;
            }
            let dt = photos[i].modified_secs.abs_diff(photos[j].modified_secs);
            let sim = if dt <= 30 {
                shift_tolerant_sim(&descriptors[i], &descriptors[j])
            } else {
                cosine_sim(&descriptors[i], &descriptors[j])
            };
            let effective_thresh = if dt <= 4 {
                (threshold - 0.10).max(0.76)
            } else if dt <= 20 {
                (threshold - 0.06).max(0.79)
            } else {
                threshold
            };
            if sim >= effective_thresh {
                union(&mut parent, i, j);
            }
        }
    }

    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        groups.entry(root).or_default().push(i);
    }

    let mut stacks = Vec::with_capacity(groups.len());
    for (stack_id, mut indices) in groups.into_values().enumerate() {
        indices.sort_by(|&a, &b| {
            photos[b]
                .quality_score
                .partial_cmp(&photos[a].quality_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let best_idx = indices[0];
        for &idx in &indices {
            photos[idx].stack_id = stack_id;
        }
        stacks.push(PhotoStack {
            id: stack_id,
            photo_indices: indices,
            best_idx,
        });
    }

    stacks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::PhotoDecision;
    use crate::pipeline::EditRecipe;
    use std::path::PathBuf;

    fn dummy_photo(id: usize, ts: u64, score: f32) -> PhotoItem {
        PhotoItem {
            id,
            path: PathBuf::from(format!("p{id}.jpg")),
            remote_url: None,
            file_name: format!("p{id}.jpg"),
            width: 1200,
            height: 900,
            aspect: 1.333,
            modified_secs: ts,
            file_size: 1000,
            decision: PhotoDecision::Undecided,
            quality_score: score,
            sharpness: score,
            focus_point: (0.5, 0.4),
            issues: vec![],
            recipe: EditRecipe::default(),
            stack_id: id,
        }
    }

    #[test]
    fn clusters_burst_duplicates_and_ranks_sharpest_first() {
        let mut img_a = RgbImage::new(64, 48);
        let mut img_b = RgbImage::new(64, 48);
        for y in 0..48 {
            for x in 0..64 {
                let v = ((x * 4) ^ (y * 3)) as u8;
                img_a.put_pixel(x, y, image::Rgb([v, v.saturating_add(20), 90]));
                img_b.put_pixel(x, y, image::Rgb([200, 40, (y * 5) as u8]));
            }
        }
        let d_a = analyze_thumbnail(&img_a).descriptor;
        let d_b = analyze_thumbnail(&img_b).descriptor;

        let mut photos = vec![
            dummy_photo(0, 100, 0.4),
            dummy_photo(1, 102, 0.9),
            dummy_photo(2, 200, 0.7),
        ];
        let stacks = build_stacks(&mut photos, &[d_a, d_a, d_b], 0.87);
        assert_eq!(stacks.len(), 2);
        assert_eq!(stacks[0].photo_indices, vec![1, 0]);
        assert_eq!(stacks[0].best_idx, 1);
        assert_eq!(stacks[1].photo_indices, vec![2]);
    }

    #[test]
    fn shift_tolerant_sim_groups_handheld_panned_burst() {
        // High-contrast snow mound (bottom) + dark pavement (top) shifted vertically by ~12%
        let make_scene = |horizon_y: u32, bird_x: u32| -> RgbImage {
            let mut img = RgbImage::new(64, 64);
            for y in 0..64u32 {
                for x in 0..64u32 {
                    let is_bird = x.abs_diff(bird_x) < 5 && y.abs_diff(horizon_y + 10) < 4;
                    let px = if is_bird {
                        image::Rgb([20, 22, 26])
                    } else if y < horizon_y {
                        image::Rgb([70, 62, 54])
                    } else {
                        image::Rgb([238, 240, 244])
                    };
                    img.put_pixel(x, y, px);
                }
            }
            img
        };
        let d0 = analyze_thumbnail(&make_scene(24, 30)).descriptor;
        let d1 = analyze_thumbnail(&make_scene(32, 34)).descriptor;
        let sh = shift_tolerant_sim(&d0, &d1);
        assert!(sh > 0.85, "panned burst similarity too low: {sh:.3}");
        let mut photos = vec![dummy_photo(0, 100, 0.7), dummy_photo(1, 102, 0.8)];
        let stacks = build_stacks(&mut photos, &[d0, d1], 0.87);
        assert_eq!(stacks.len(), 1, "panned 2-sec burst must cluster into 1 stack");
    }
}
