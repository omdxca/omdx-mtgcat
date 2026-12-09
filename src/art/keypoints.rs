// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Keypoints for the re-rank step: an ORB-style detector/descriptor written
//! for upright, size-normalised cards. FAST-9 corners (imageproc) on a small
//! 2-level pyramid, ranked by Harris response with a spatial cap so glare or
//! one busy area cannot take every slot, and 256-bit BRIEF descriptors on a
//! 7x7 box-smoothed image. No orientation: both images are warped upright, so
//! un-steered BRIEF is faster and more distinctive; a 180-degree card is
//! handled by querying the turned image.
//!
//! Matching: Hamming nearest neighbour with Lowe's ratio test (0.85), one query
//! point per index point, then RANSAC on a similarity transform limited to
//! near-identity (scale 0.6-1.6, rotation within 25 degrees). The score is
//! the number of RANSAC inliers.

use image::{imageops, imageops::FilterType, GrayImage, Luma};
use std::sync::OnceLock;

/// Keypoint image size: the 146x204 card upscaled x2 (as in the prototype).
pub const KP_W: u32 = 292;
pub const KP_H: u32 = 408;
const LEVELS: [f32; 2] = [1.0, 1.25];
const FAST_THRESHOLD: i16 = 12;
const PATCH: i32 = 15;
const RATIO: f32 = 0.85;
const MAX_DIST: u32 = 128;
pub const RANSAC_THRESHOLD: f32 = 8.0;
const RANSAC_ITERS: usize = 400;
/// Bytes per stored keypoint: x, y (u16, 1/64 px) + 32-byte descriptor.
pub const KP_BYTES: usize = 36;

pub type Desc = [u64; 4];

/// Tunables (the defaults are what the index is built with).
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub fast_threshold: i16,
    pub ratio: f32,
    pub max_dist: u32,
    pub ransac_threshold: f32,
    pub blur: u32,
    /// Only keep keypoints inside this part of the card (x0, y0, x1, y1 fractions).
    pub region: (f32, f32, f32, f32),
}

impl Default for Params {
    fn default() -> Self {
        Params { fast_threshold: FAST_THRESHOLD, ratio: RATIO, max_dist: MAX_DIST, ransac_threshold: RANSAC_THRESHOLD, blur: 3, region: (0.0, 0.0, 1.0, 1.0) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keypoints {
    /// Positions in KP_W x KP_H pixels.
    pub pts: Vec<(f32, f32)>,
    pub desc: Vec<Desc>,
}

impl Keypoints {
    pub fn len(&self) -> usize {
        self.pts.len()
    }
    pub fn to_bytes(&self, out: &mut Vec<u8>) {
        for (p, d) in self.pts.iter().zip(&self.desc) {
            out.extend_from_slice(&((p.0 * 64.0).round().clamp(0.0, 65535.0) as u16).to_le_bytes());
            out.extend_from_slice(&((p.1 * 64.0).round().clamp(0.0, 65535.0) as u16).to_le_bytes());
            for w in d {
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
    }
    pub fn from_bytes(b: &[u8]) -> Keypoints {
        let mut k = Keypoints::default();
        for r in b.chunks_exact(KP_BYTES) {
            let x = u16::from_le_bytes([r[0], r[1]]) as f32 / 64.0;
            let y = u16::from_le_bytes([r[2], r[3]]) as f32 / 64.0;
            let w = |i: usize| u64::from_le_bytes(r[4 + i * 8..12 + i * 8].try_into().unwrap());
            k.pts.push((x, y));
            k.desc.push([w(0), w(1), w(2), w(3)]);
        }
        k
    }
}

/// Gray 146x204 card -> 292x408, contrast-limited adaptive equalisation.
pub fn prepare(std_gray: &GrayImage) -> GrayImage {
    let up = imageops::resize(std_gray, KP_W, KP_H, FilterType::CatmullRom);
    clahe(&up, 4, 4, 2.0)
}

/// CLAHE (tiles x tiles, clip limit as in OpenCV) with bilinear blending of tile maps.
pub fn clahe(img: &GrayImage, tx: u32, ty: u32, clip: f32) -> GrayImage {
    let (w, h) = img.dimensions();
    let (tw, th) = (w.div_ceil(tx), h.div_ceil(ty));
    let mut luts = vec![[0u8; 256]; (tx * ty) as usize];
    for j in 0..ty {
        for i in 0..tx {
            let mut hist = [0u32; 256];
            let (x0, y0) = (i * tw, j * th);
            let (x1, y1) = (((i + 1) * tw).min(w), ((j + 1) * th).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    hist[img.get_pixel(x, y).0[0] as usize] += 1;
                }
            }
            let area = ((x1 - x0) * (y1 - y0)).max(1);
            let limit = ((clip * area as f32 / 256.0) as u32).max(1);
            let mut excess = 0u32;
            for c in hist.iter_mut() {
                if *c > limit {
                    excess += *c - limit;
                    *c = limit;
                }
            }
            let (add, rest) = (excess / 256, (excess % 256) as usize);
            for (k, c) in hist.iter_mut().enumerate() {
                *c += add + u32::from(k < rest);
            }
            let mut acc = 0u32;
            let lut = &mut luts[(j * tx + i) as usize];
            for (k, c) in hist.iter().enumerate() {
                acc += c;
                lut[k] = ((acc as f32 * 255.0 / area as f32).round()).min(255.0) as u8;
            }
        }
    }
    let mut out = GrayImage::new(w, h);
    for y in 0..h {
        let fy = (y as f32 + 0.5) / th as f32 - 0.5;
        let j0 = fy.floor().clamp(0.0, (ty - 1) as f32) as u32;
        let j1 = (j0 + 1).min(ty - 1);
        let wy = (fy - j0 as f32).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = (x as f32 + 0.5) / tw as f32 - 0.5;
            let i0 = fx.floor().clamp(0.0, (tx - 1) as f32) as u32;
            let i1 = (i0 + 1).min(tx - 1);
            let wx = (fx - i0 as f32).clamp(0.0, 1.0);
            let v = img.get_pixel(x, y).0[0] as usize;
            let l = |i: u32, j: u32| luts[(j * tx + i) as usize][v] as f32;
            let top = l(i0, j0) * (1.0 - wx) + l(i1, j0) * wx;
            let bot = l(i0, j1) * (1.0 - wx) + l(i1, j1) * wx;
            out.put_pixel(x, y, Luma([(top * (1.0 - wy) + bot * wy).round() as u8]));
        }
    }
    out
}

fn pattern() -> &'static [(i8, i8, i8, i8); 256] {
    static P: OnceLock<[(i8, i8, i8, i8); 256]> = OnceLock::new();
    P.get_or_init(|| {
        // Fixed seed: the index and every query must use the same pairs.
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut uni = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let sigma = (2 * PATCH + 1) as f64 / 5.0;
        let mut gauss = || {
            let (u, v) = (uni(), uni());
            let g = (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos() * sigma;
            g.round().clamp(-(PATCH as f64 - 2.0), PATCH as f64 - 2.0) as i8
        };
        let mut p = [(0i8, 0i8, 0i8, 0i8); 256];
        for e in p.iter_mut() {
            *e = (gauss(), gauss(), gauss(), gauss());
        }
        p
    })
}

fn harris(gx: &[i16], gy: &[i16], w: usize, x: usize, y: usize) -> f32 {
    let (mut a, mut b, mut c) = (0f32, 0f32, 0f32);
    for yy in y - 3..=y + 3 {
        for xx in x - 3..=x + 3 {
            let (dx, dy) = (gx[yy * w + xx] as f32, gy[yy * w + xx] as f32);
            a += dx * dx;
            b += dy * dy;
            c += dx * dy;
        }
    }
    a * b - c * c - 0.04 * (a + b) * (a + b)
}

fn sobel(img: &GrayImage) -> (Vec<i16>, Vec<i16>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let p = img.as_raw();
    let mut gx = vec![0i16; w * h];
    let mut gy = vec![0i16; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let v = |dx: isize, dy: isize| p[(y as isize + dy) as usize * w + (x as isize + dx) as usize] as i16;
            gx[y * w + x] = (v(1, -1) + 2 * v(1, 0) + v(1, 1) - v(-1, -1) - 2 * v(-1, 0) - v(-1, 1)) / 4;
            gy[y * w + x] = (v(-1, 1) + 2 * v(0, 1) + v(1, 1) - v(-1, -1) - 2 * v(0, -1) - v(1, -1)) / 4;
        }
    }
    (gx, gy)
}

const CIRCLE: [(i32, i32); 16] = [(0, -3), (1, -3), (2, -2), (3, -1), (3, 0), (3, 1), (2, 2), (1, 3), (0, 3), (-1, 3), (-2, 2), (-3, 1), (-3, 0), (-3, -1), (-2, -2), (-1, -3)];

/// True when the 16-bit circular mask has 9 contiguous set bits.
#[inline]
fn arc9(m: u32) -> bool {
    let mut x = m | (m << 16);
    for k in 1..9 {
        x &= (m | (m << 16)) >> k;
    }
    x != 0
}

/// FAST-9 corners at least `margin` px from the border, with 3x3
/// non-maximum suppression on the FAST score (sum of excess contrast on the arc).
pub fn fast9(img: &GrayImage, t: i16, margin: u32) -> Vec<(u32, u32)> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let p = img.as_raw();
    let m = margin.max(3) as usize;
    if w <= 2 * m || h <= 2 * m {
        return Vec::new();
    }
    let off: Vec<isize> = CIRCLE.iter().map(|&(dx, dy)| dy as isize * w as isize + dx as isize).collect();
    let mut score = vec![0u16; w * h];
    let mut found = Vec::new();
    for y in m..h - m {
        for x in m..w - m {
            let i = y * w + x;
            let c = p[i] as i16;
            let at = |k: usize| p[(i as isize + off[k]) as usize] as i16;
            let (hi, lo) = (c + t, c - t);
            let q = [at(0), at(4), at(8), at(12)];
            let nb = q.iter().filter(|&&v| v > hi).count();
            let nd = q.iter().filter(|&&v| v < lo).count();
            if nb < 2 && nd < 2 {
                continue;
            }
            let (mut mb, mut md, mut sb, mut sd) = (0u32, 0u32, 0i32, 0i32);
            for k in 0..16 {
                let v = at(k);
                if v > hi {
                    mb |= 1 << k;
                    sb += (v - hi) as i32;
                } else if v < lo {
                    md |= 1 << k;
                    sd += (lo - v) as i32;
                }
            }
            let s = if nb >= 2 && arc9(mb) { sb } else { 0 }.max(if nd >= 2 && arc9(md) { sd } else { 0 });
            if s > 0 {
                score[i] = (s as u16).max(1);
                found.push((x, y));
            }
        }
    }
    found
        .into_iter()
        .filter(|&(x, y)| {
            let s = score[y * w + x];
            (-1isize..=1).all(|dy| (-1isize..=1).all(|dx| (dx == 0 && dy == 0) || {
                let n = score[(y as isize + dy) as usize * w + (x as isize + dx) as usize];
                // ties: keep the first in scan order
                n < s || (n == s && (dy > 0 || (dy == 0 && dx > 0)))
            }))
        })
        .map(|(x, y)| (x as u32, y as u32))
        .collect()
}

struct Cand {
    x: f32,
    y: f32,
    level: usize,
    lx: u32,
    ly: u32,
    response: f32,
}

/// Detect up to `max` keypoints on a prepared (292x408) gray card and describe them.
pub fn extract(prepared: &GrayImage, max: usize) -> Keypoints {
    extract_p(prepared, max, &Params::default())
}

pub fn extract_p(prepared: &GrayImage, max: usize, pr: &Params) -> Keypoints {
    let mut levels = Vec::new();
    let mut cands: Vec<Cand> = Vec::new();
    for (li, &sc) in LEVELS.iter().enumerate() {
        let img = if sc == 1.0 {
            prepared.clone()
        } else {
            imageops::resize(prepared, (KP_W as f32 / sc).round() as u32, (KP_H as f32 / sc).round() as u32, FilterType::Triangle)
        };
        let (w, h) = img.dimensions();
        let (gx, gy) = sobel(&img);
        let margin = (PATCH + 2) as u32;
        let mut cs: Vec<Cand> = fast9(&img, pr.fast_threshold, margin)
            .into_iter()
            .map(|(x, y)| Cand { x: x as f32 * sc, y: y as f32 * sc, level: li, lx: x, ly: y, response: harris(&gx, &gy, w as usize, x as usize, y as usize) })
            .collect();
        // Non-maximum suppression within 3 px (level pixels).
        cs.sort_by(|a, b| b.response.partial_cmp(&a.response).unwrap());
        let cell = 3u32;
        let (gw, gh) = (w / cell + 1, h / cell + 1);
        let mut taken = vec![false; (gw * gh) as usize];
        for c in cs {
            let (cx, cy) = (c.lx / cell, c.ly / cell);
            let mut free = true;
            'n: for yy in cy.saturating_sub(1)..=(cy + 1).min(gh - 1) {
                for xx in cx.saturating_sub(1)..=(cx + 1).min(gw - 1) {
                    if taken[(yy * gw + xx) as usize] {
                        free = false;
                        break 'n;
                    }
                }
            }
            if free {
                taken[(cy * gw + cx) as usize] = true;
                cands.push(c);
            }
        }
        // ORB-style smoothing: box mean (7x7 by default).
        levels.push(imageproc::filter::box_filter(&img, pr.blur, pr.blur));
    }
    // Strongest first, at most a few times the even share per 6x8 cell.
    cands.sort_by(|a, b| b.response.partial_cmp(&a.response).unwrap());
    const GX: usize = 6;
    const GY: usize = 8;
    let cap = (max * 3).div_ceil(GX * GY).max(1);
    let mut per = [0usize; GX * GY];
    let mut kp = Keypoints::default();
    let pat = pattern();
    let (rx0, ry0, rx1, ry1) = (pr.region.0 * KP_W as f32, pr.region.1 * KP_H as f32, pr.region.2 * KP_W as f32, pr.region.3 * KP_H as f32);
    for c in cands {
        if kp.len() >= max {
            break;
        }
        if c.x < rx0 || c.x > rx1 || c.y < ry0 || c.y > ry1 {
            continue;
        }
        let ci = ((c.y / KP_H as f32 * GY as f32) as usize).min(GY - 1) * GX + ((c.x / KP_W as f32 * GX as f32) as usize).min(GX - 1);
        if per[ci] >= cap {
            continue;
        }
        per[ci] += 1;
        let b = &levels[c.level];
        let at = |dx: i8, dy: i8| b.get_pixel((c.lx as i32 + dx as i32) as u32, (c.ly as i32 + dy as i32) as u32).0[0];
        let mut d = [0u64; 4];
        for (i, &(x1, y1, x2, y2)) in pat.iter().enumerate() {
            if at(x1, y1) < at(x2, y2) {
                d[i / 64] |= 1 << (i % 64);
            }
        }
        kp.pts.push((c.x, c.y));
        kp.desc.push(d);
    }
    kp
}

#[inline]
fn hamming(a: &Desc, b: &Desc) -> u32 {
    (a[0] ^ b[0]).count_ones() + (a[1] ^ b[1]).count_ones() + (a[2] ^ b[2]).count_ones() + (a[3] ^ b[3]).count_ones()
}

/// Ratio-test matches query -> index, at most one query point per index point.
pub fn match_points(q: &Keypoints, c: &Keypoints, pr: &Params) -> Vec<(usize, usize)> {
    if c.len() < 2 {
        return Vec::new();
    }
    let mut best_for: Vec<Option<(u32, usize)>> = vec![None; c.len()];
    for (qi, qd) in q.desc.iter().enumerate() {
        let (mut b1, mut b2, mut bi) = (u32::MAX, u32::MAX, 0usize);
        for (ci, cd) in c.desc.iter().enumerate() {
            let d = hamming(qd, cd);
            if d < b1 {
                b2 = b1;
                b1 = d;
                bi = ci;
            } else if d < b2 {
                b2 = d;
            }
        }
        if b1 <= pr.max_dist && (b1 as f32) < pr.ratio * b2 as f32 && best_for[bi].map_or(true, |(d, _)| b1 < d) {
            best_for[bi] = Some((b1, qi));
        }
    }
    best_for.iter().enumerate().filter_map(|(ci, m)| m.map(|(_, qi)| (qi, ci))).collect()
}

/// Largest set of matches consistent with one near-identity similarity transform.
pub fn ransac_inliers(q: &Keypoints, c: &Keypoints, m: &[(usize, usize)], thr: f32) -> u32 {
    let n = m.len();
    if n < 3 {
        return 0;
    }
    let a: Vec<(f32, f32)> = m.iter().map(|&(qi, _)| q.pts[qi]).collect();
    let b: Vec<(f32, f32)> = m.iter().map(|&(_, ci)| c.pts[ci]).collect();
    let t2 = thr * thr;
    let mut s: u64 = 0x2545_F491_4F6C_DD1D ^ n as u64;
    let mut rnd = |k: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % k as u64) as usize
    };
    let mut best = 0u32;
    for _ in 0..RANSAC_ITERS {
        let i = rnd(n);
        let j = rnd(n);
        if i == j {
            continue;
        }
        // b = s * a + t with s complex (scale + rotation).
        let (dax, day) = (a[j].0 - a[i].0, a[j].1 - a[i].1);
        let (dbx, dby) = (b[j].0 - b[i].0, b[j].1 - b[i].1);
        let den = dax * dax + day * day;
        if den < 100.0 {
            continue;
        }
        let sr = (dbx * dax + dby * day) / den;
        let si = (dby * dax - dbx * day) / den;
        let scale = (sr * sr + si * si).sqrt();
        if !(0.6..=1.6).contains(&scale) || si.atan2(sr).abs() > 25f32.to_radians() {
            continue;
        }
        let tx = b[i].0 - (sr * a[i].0 - si * a[i].1);
        let ty = b[i].1 - (si * a[i].0 + sr * a[i].1);
        let mut cnt = 0u32;
        for k in 0..n {
            let px = sr * a[k].0 - si * a[k].1 + tx - b[k].0;
            let py = si * a[k].0 + sr * a[k].1 + ty - b[k].1;
            if px * px + py * py <= t2 {
                cnt += 1;
            }
        }
        if cnt > best {
            best = cnt;
            if best as usize == n {
                break;
            }
        }
    }
    best
}

pub fn inliers(q: &Keypoints, c: &Keypoints) -> u32 {
    inliers_p(q, c, &Params::default())
}

pub fn inliers_p(q: &Keypoints, c: &Keypoints, pr: &Params) -> u32 {
    ransac_inliers(q, c, &match_points(q, c, pr), pr.ransac_threshold)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textured(seed: u32) -> GrayImage {
        GrayImage::from_fn(146, 204, |x, y| {
            let v = ((x as f32 / (3.0 + seed as f32 * 0.7)).sin() * (y as f32 / 4.3).cos() * 90.0 + 128.0) as i32;
            let n = ((x * 7919 + y * 104729 + seed * 1299709) % 97) as i32;
            Luma([(v + n - 48).clamp(0, 255) as u8])
        })
    }

    #[test]
    fn keypoints_roundtrip() {
        let k = extract(&prepare(&textured(1)), 50);
        assert!(k.len() > 20, "{}", k.len());
        let mut b = Vec::new();
        k.to_bytes(&mut b);
        assert_eq!(b.len(), k.len() * KP_BYTES);
        let r = Keypoints::from_bytes(&b);
        assert_eq!(r.desc, k.desc);
        assert!(r.pts.iter().zip(&k.pts).all(|(a, b)| (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02));
    }

    #[test]
    fn same_image_matches_itself_more_than_another() {
        let a = extract(&prepare(&textured(1)), 300);
        let a2 = extract(&prepare(&imageops::brighten(&textured(1), 25)), 300);
        let b = extract(&prepare(&textured(4)), 300);
        let same = inliers(&a2, &a);
        let other = inliers(&a2, &b);
        assert!(same >= 30 && same > 3 * other.max(1), "same {same} other {other}");
    }

    #[test]
    fn ransac_counts_a_shifted_set() {
        let q = Keypoints { pts: (0..40).map(|i| ((i * 7 % 290) as f32, (i * 13 % 400) as f32)).collect(), desc: vec![[0; 4]; 40] };
        let c = Keypoints { pts: q.pts.iter().map(|p| (p.0 + 5.0, p.1 - 3.0)).collect(), desc: vec![[0; 4]; 40] };
        let m: Vec<(usize, usize)> = (0..40).map(|i| (i, if i < 30 { i } else { (i * 17) % 40 })).collect();
        let n = ransac_inliers(&q, &c, &m, RANSAC_THRESHOLD);
        assert!((30..=32).contains(&n), "{n}");
    }

    #[test]
    fn fast_finds_a_square_corner() {
        let mut img = GrayImage::from_pixel(40, 40, Luma([30]));
        for y in 20..40 {
            for x in 20..40 {
                img.put_pixel(x, y, Luma([220]));
            }
        }
        let c = fast9(&img, 20, 4);
        assert!(c.iter().any(|&(x, y)| (19..=21).contains(&x) && (19..=21).contains(&y)), "{c:?}");
        assert!(c.len() <= 4, "{c:?}");
        assert!(fast9(&GrayImage::from_pixel(40, 40, Luma([90])), 10, 4).is_empty());
    }

    #[test]
    fn arc_needs_nine_in_a_row() {
        assert!(arc9(0b1_1111_1111));
        assert!(arc9(0xF000 | 0b1_1111), "wraps around");
        assert!(!arc9(0b1111_1111));
        assert!(!arc9(0b0101_0101_0101_0101));
    }

    #[test]
    fn clahe_keeps_size_and_spreads_contrast() {
        let low = GrayImage::from_fn(100, 100, |x, _| Luma([100 + (x / 10) as u8]));
        let o = clahe(&low, 4, 4, 2.0);
        assert_eq!(o.dimensions(), (100, 100));
        let (mn, mx) = o.pixels().fold((255, 0), |(a, b), p| (a.min(p.0[0]), b.max(p.0[0])));
        assert!(mx - mn >= 9, "{mn}..{mx}");
    }
}
