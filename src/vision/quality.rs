// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Sharpness and exposure gate for the title strip. Frames that fail are never
//! sent to OCR (so a blurry frame can't produce a confident wrong read).

use image::{imageops, GrayImage, RgbImage};

#[derive(Debug, Clone, Copy)]
pub struct QualityConfig {
    /// Minimum variance of the Laplacian on the normalized strip.
    pub min_sharpness: f32,
    /// Max fraction of near-white (>= 250) pixels.
    pub max_glare: f32,
    pub min_brightness: f32,
    pub max_brightness: f32,
    pub min_contrast: f32,
}

impl Default for QualityConfig {
    fn default() -> Self {
        QualityConfig { min_sharpness: 20.0, max_glare: 0.08, min_brightness: 35.0, max_brightness: 235.0, min_contrast: 18.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    pub sharpness: f32,
    pub glare: f32,
    pub brightness: f32,
    pub contrast: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    Blurry,
    Glare,
    TooDark,
    TooBright,
    LowContrast,
}

impl Reject {
    pub fn as_str(self) -> &'static str {
        match self {
            Reject::Blurry => "blurry",
            Reject::Glare => "glare",
            Reject::TooDark => "too dark",
            Reject::TooBright => "too bright",
            Reject::LowContrast => "low contrast",
        }
    }
}

/// Strips are resized to this width before measuring, so the score does not
/// depend on how far the card is from the camera.
pub const NORM_W: u32 = 400;

pub fn laplacian_variance(g: &GrayImage) -> f32 {
    let (w, h) = g.dimensions();
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut sum = 0f64;
    let mut sum2 = 0f64;
    let mut n = 0f64;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let c = g.get_pixel(x, y).0[0] as f64;
            let l = g.get_pixel(x - 1, y).0[0] as f64
                + g.get_pixel(x + 1, y).0[0] as f64
                + g.get_pixel(x, y - 1).0[0] as f64
                + g.get_pixel(x, y + 1).0[0] as f64
                - 4.0 * c;
            sum += l;
            sum2 += l * l;
            n += 1.0;
        }
    }
    let mean = sum / n;
    (sum2 / n - mean * mean) as f32
}

pub fn measure(strip: &RgbImage) -> Quality {
    let g = imageops::grayscale(strip);
    let h = ((g.height() as f32) * NORM_W as f32 / g.width().max(1) as f32).round().max(3.0) as u32;
    let g = imageops::resize(&g, NORM_W, h, imageops::FilterType::Triangle);
    let n = (g.width() * g.height()) as f32;
    let mut s = 0f32;
    let mut s2 = 0f32;
    let mut white = 0u32;
    for p in g.pixels() {
        let v = p.0[0] as f32;
        s += v;
        s2 += v * v;
        if p.0[0] >= 250 {
            white += 1;
        }
    }
    let mean = s / n;
    Quality {
        sharpness: laplacian_variance(&g),
        glare: white as f32 / n,
        brightness: mean,
        contrast: (s2 / n - mean * mean).max(0.0).sqrt(),
    }
}

pub fn check(q: &Quality, cfg: &QualityConfig) -> Result<(), Reject> {
    if q.brightness < cfg.min_brightness {
        return Err(Reject::TooDark);
    }
    if q.brightness > cfg.max_brightness {
        return Err(Reject::TooBright);
    }
    if q.glare > cfg.max_glare {
        return Err(Reject::Glare);
    }
    if q.contrast < cfg.min_contrast {
        return Err(Reject::LowContrast);
    }
    if q.sharpness < cfg.min_sharpness {
        return Err(Reject::Blurry);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    /// A strip with crisp dark "letters" (vertical bars) on a light background.
    fn text_strip() -> RgbImage {
        let mut img = RgbImage::from_pixel(400, 40, Rgb([215, 210, 200]));
        for x in 0..400 {
            if (x / 4) % 3 == 0 && x > 20 && x < 300 {
                for y in 10..30 {
                    img.put_pixel(x, y, Rgb([25, 25, 25]));
                }
            }
        }
        img
    }

    #[test]
    fn sharp_strip_passes() {
        let q = measure(&text_strip());
        assert_eq!(check(&q, &QualityConfig::default()), Ok(()), "{q:?}");
    }

    #[test]
    fn blurred_strip_is_rejected() {
        let blurred = imageproc::filter::gaussian_blur_f32(&text_strip(), 4.0);
        let (s, b) = (measure(&text_strip()).sharpness, measure(&blurred).sharpness);
        assert!(b < s / 5.0, "sharp {s} blurred {b}");
        assert_eq!(check(&measure(&blurred), &QualityConfig::default()), Err(Reject::Blurry));
    }

    #[test]
    fn glare_is_rejected() {
        let mut img = text_strip();
        for y in 0..40 {
            for x in 150..300 {
                img.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
        assert_eq!(check(&measure(&img), &QualityConfig::default()), Err(Reject::Glare));
    }

    #[test]
    fn dark_and_flat_frames_rejected() {
        let dark = RgbImage::from_pixel(400, 40, Rgb([10, 10, 10]));
        assert_eq!(check(&measure(&dark), &QualityConfig::default()), Err(Reject::TooDark));
        let flat = RgbImage::from_pixel(400, 40, Rgb([128, 128, 128]));
        assert_eq!(check(&measure(&flat), &QualityConfig::default()), Err(Reject::LowContrast));
    }
}
