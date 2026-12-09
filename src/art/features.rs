// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Coarse picture features of a whole, upright card (port of the prototype in
//! scratch/image-match-test/common.py): 256-bit pHash and dHash of the art box,
//! an HSV colour histogram and a standardised 8x8 Lab thumbnail of the art.
//! All of them are computed on the card shrunk to Scryfall's small size
//! (146x204), so a camera card and an index image go through the same steps.

use image::{imageops, imageops::FilterType, GrayImage, RgbImage};

/// Scryfall "small" image size; every card is brought to this size first.
pub const STD_W: u32 = 146;
pub const STD_H: u32 = 204;
/// Art box (x0, y0, x1, y1) as fractions of the card; conservative, inside
/// both old and modern frames (same as vision::warp::ART_BOX).
pub const ART: (f32, f32, f32, f32) = (0.10, 0.13, 0.90, 0.53);
pub const HIST_LEN: usize = 12 * 4 * 4;
pub const TINY_LEN: usize = 8 * 8 * 3;
/// Quantisation of the stored features (the index keeps bytes, not floats).
const HIST_Q: f32 = 255.0;
const TINY_Q: f32 = 31.0;

/// Coarse features of one card image (448 bytes).
#[derive(Clone, Debug, PartialEq)]
pub struct Coarse {
    pub phash: [u64; 4],
    pub dhash: [u64; 4],
    /// sqrt of the L1-normalised 12x4x4 HSV histogram, x255.
    pub hist: [u8; HIST_LEN],
    /// Per-channel standardised Lab values, x31, clamped to i8.
    pub tiny: [i8; TINY_LEN],
}

pub const COARSE_BYTES: usize = 64 + HIST_LEN + TINY_LEN;

impl Coarse {
    pub fn to_bytes(&self, out: &mut Vec<u8>) {
        for w in self.phash.iter().chain(self.dhash.iter()) {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&self.hist);
        out.extend(self.tiny.iter().map(|&v| v as u8));
    }
    pub fn from_bytes(b: &[u8]) -> Coarse {
        let w = |i: usize| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
        let mut hist = [0u8; HIST_LEN];
        hist.copy_from_slice(&b[64..64 + HIST_LEN]);
        let mut tiny = [0i8; TINY_LEN];
        for (t, &v) in tiny.iter_mut().zip(&b[64 + HIST_LEN..COARSE_BYTES]) {
            *t = v as i8;
        }
        Coarse { phash: [w(0), w(1), w(2), w(3)], dhash: [w(4), w(5), w(6), w(7)], hist, tiny }
    }
}

/// Combined coarse distance (lower = more alike): mean normalised Hamming
/// distance of the two hashes + 0.5 x histogram distance + 0.5 x thumbnail
/// distance, each in roughly 0..1 ("hash+hist+tiny" in the prototype).
pub fn distance(a: &Coarse, b: &Coarse) -> f32 {
    let mut ham = 0u32;
    for i in 0..4 {
        ham += (a.phash[i] ^ b.phash[i]).count_ones() + (a.dhash[i] ^ b.dhash[i]).count_ones();
    }
    let pd = ham as f32 / 512.0;
    let mut h2 = 0i32;
    for i in 0..HIST_LEN {
        let d = a.hist[i] as i32 - b.hist[i] as i32;
        h2 += d * d;
    }
    let mut t2 = 0i32;
    for i in 0..TINY_LEN {
        let d = a.tiny[i] as i32 - b.tiny[i] as i32;
        t2 += d * d;
    }
    let h = (h2 as f32).sqrt() / HIST_Q / std::f32::consts::SQRT_2;
    let t = (t2 as f32).sqrt() / TINY_Q / (TINY_LEN as f32).sqrt();
    pd + 0.5 * h + 0.5 * t
}

/// Shrink a whole-card image (any size) to 146x204.
pub fn standardize(card: &RgbImage) -> RgbImage {
    if card.dimensions() == (STD_W, STD_H) {
        return card.clone();
    }
    imageops::resize(card, STD_W, STD_H, FilterType::Triangle)
}

pub fn crop_frac(img: &RgbImage, b: (f32, f32, f32, f32)) -> RgbImage {
    let (w, h) = img.dimensions();
    let x0 = (b.0 * w as f32) as u32;
    let y0 = (b.1 * h as f32) as u32;
    let x1 = ((b.2 * w as f32) as u32).min(w);
    let y1 = ((b.3 * h as f32) as u32).min(h);
    imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image()
}

/// Coarse features of a standardised (146x204) card.
pub fn coarse(std: &RgbImage) -> Coarse {
    let art = crop_frac(std, ART);
    let ag: GrayImage = imageops::resize(&imageops::grayscale(&art), 64, 64, FilterType::Triangle);
    let ac = imageops::resize(&art, 32, 32, FilterType::Triangle);
    Coarse { phash: phash256(&ag), dhash: dhash256(&ag), hist: hist(&ac), tiny: tiny(&ac) }
}

fn pack(bits: impl Iterator<Item = bool>) -> [u64; 4] {
    let mut out = [0u64; 4];
    for (i, b) in bits.enumerate().take(256) {
        if b {
            out[i / 64] |= 1 << (63 - i % 64);
        }
    }
    out
}

/// 256-bit perceptual hash: 16x16 low-frequency block of the 2-D DCT of the
/// 64x64 gray art, thresholded at its median.
pub fn phash256(g64: &GrayImage) -> [u64; 4] {
    const N: usize = 64;
    const K: usize = 16;
    let g64 = if g64.dimensions() != (N as u32, N as u32) { imageops::resize(g64, N as u32, N as u32, FilterType::Triangle) } else { g64.clone() };
    // Orthonormal DCT-II basis, first K rows only.
    let mut basis = [[0f32; N]; K];
    for (k, row) in basis.iter_mut().enumerate() {
        let a = if k == 0 { (1.0 / N as f32).sqrt() } else { (2.0 / N as f32).sqrt() };
        for (n, v) in row.iter_mut().enumerate() {
            *v = a * (std::f32::consts::PI * (2 * n + 1) as f32 * k as f32 / (2 * N) as f32).cos();
        }
    }
    let px = g64.as_raw();
    // rows: tmp[y][k] = sum_x px[y][x] basis[k][x]
    let mut tmp = vec![[0f32; K]; N];
    for y in 0..N {
        for k in 0..K {
            let mut s = 0.0;
            for x in 0..N {
                s += px[y * N + x] as f32 * basis[k][x];
            }
            tmp[y][k] = s;
        }
    }
    let mut d = [0f32; K * K];
    for v in 0..K {
        for u in 0..K {
            let mut s = 0.0;
            for y in 0..N {
                s += tmp[y][u] * basis[v][y];
            }
            d[v * K + u] = s;
        }
    }
    let mut sorted = d;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = (sorted[K * K / 2 - 1] + sorted[K * K / 2]) / 2.0;
    pack(d.iter().map(|&v| v > med))
}

/// 256-bit difference hash: 17x16 gray, each pixel against its left neighbour.
pub fn dhash256(g: &GrayImage) -> [u64; 4] {
    let t = imageops::resize(g, 17, 16, FilterType::Triangle);
    pack((0..16).flat_map(|y| (0..16).map(move |x| (x, y))).map(|(x, y)| t.get_pixel(x + 1, y).0[0] > t.get_pixel(x, y).0[0]))
}

/// OpenCV-style 8-bit HSV (H 0..180, S and V 0..255).
fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32, g as f32, b as f32);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let s = if max > 0.0 { d / max * 255.0 } else { 0.0 };
    let mut h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (g - b) / d
    } else if max == g {
        120.0 + 60.0 * (b - r) / d
    } else {
        240.0 + 60.0 * (r - g) / d
    };
    if h < 0.0 {
        h += 360.0;
    }
    (h / 2.0, s, max)
}

/// 12x4x4 HSV histogram, L1-normalised, square-rooted (Hellinger), quantised.
pub fn hist(ac: &RgbImage) -> [u8; HIST_LEN] {
    let mut h = [0f32; HIST_LEN];
    for p in ac.pixels() {
        let (hh, s, v) = hsv(p.0[0], p.0[1], p.0[2]);
        let hb = ((hh / 15.0) as usize).min(11);
        let sb = ((s / 64.0) as usize).min(3);
        let vb = ((v / 64.0) as usize).min(3);
        h[hb * 16 + sb * 4 + vb] += 1.0;
    }
    let n: f32 = h.iter().sum::<f32>() + 1e-9;
    let mut out = [0u8; HIST_LEN];
    for (o, v) in out.iter_mut().zip(h) {
        *o = ((v / n).sqrt() * HIST_Q).round() as u8;
    }
    out
}

fn srgb_to_lab(r: u8, g: u8, b: u8) -> [f32; 3] {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let x = (0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456;
    let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
    let z = (0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// 8x8 Lab thumbnail of the art, each channel standardised (removes global
/// brightness, contrast and colour cast), quantised.
pub fn tiny(ac: &RgbImage) -> [i8; TINY_LEN] {
    let t = imageops::resize(ac, 8, 8, FilterType::Triangle);
    let lab: Vec<[f32; 3]> = t.pixels().map(|p| srgb_to_lab(p.0[0], p.0[1], p.0[2])).collect();
    let mut out = [0i8; TINY_LEN];
    for c in 0..3 {
        let mean = lab.iter().map(|v| v[c]).sum::<f32>() / 64.0;
        let var = lab.iter().map(|v| (v[c] - mean).powi(2)).sum::<f32>() / 64.0;
        let sd = var.sqrt() + 1e-3;
        for (i, v) in lab.iter().enumerate() {
            out[i * 3 + c] = ((v[c] - mean) / sd * TINY_Q).round().clamp(-127.0, 127.0) as i8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    pub fn test_card(seed: u32) -> RgbImage {
        // A deterministic "card" with structure in the art box.
        RgbImage::from_fn(STD_W, STD_H, |x, y| {
            let v = (x.wrapping_mul(7 + seed) ^ y.wrapping_mul(13 + 2 * seed)).wrapping_add(seed * 31);
            let r = ((x as f32 / 9.0 + seed as f32).sin() * 120.0 + 128.0) as u8;
            let g = ((y as f32 / (5.0 + seed as f32)).cos() * 120.0 + 128.0) as u8;
            Rgb([r, g, (v % 256) as u8])
        })
    }

    #[test]
    fn identical_images_have_zero_distance() {
        let a = coarse(&test_card(1));
        assert_eq!(distance(&a, &a), 0.0);
    }

    #[test]
    fn bytes_roundtrip() {
        let a = coarse(&test_card(3));
        let mut b = Vec::new();
        a.to_bytes(&mut b);
        assert_eq!(b.len(), COARSE_BYTES);
        assert_eq!(Coarse::from_bytes(&b), a);
    }

    #[test]
    fn brightness_change_is_closer_than_another_card() {
        let a = test_card(1);
        let bright = RgbImage::from_fn(STD_W, STD_H, |x, y| {
            let p = a.get_pixel(x, y).0;
            Rgb(p.map(|c| (c as f32 * 0.8 + 30.0) as u8))
        });
        let fa = coarse(&a);
        assert!(distance(&fa, &coarse(&bright)) < distance(&fa, &coarse(&test_card(5))));
    }

    #[test]
    fn hashes_have_half_bits_set() {
        let f = coarse(&test_card(2));
        let ones: u32 = f.phash.iter().map(|w| w.count_ones()).sum();
        assert!((100..=156).contains(&ones), "{ones}");
    }

    #[test]
    fn hist_is_normalised() {
        let h = hist(&RgbImage::from_pixel(32, 32, Rgb([200, 30, 30])));
        assert_eq!(h.iter().filter(|&&v| v > 0).count(), 1);
        assert_eq!(*h.iter().max().unwrap(), 255);
    }
}
