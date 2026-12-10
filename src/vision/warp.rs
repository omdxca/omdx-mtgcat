// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Perspective-correct the card and cut out the regions we read.

use super::Quad;
use image::{imageops, GrayImage, Luma, RgbImage};
use imageproc::geometric_transformations::{warp_into, Border, Interpolation, Projection};

pub const CARD_W: u32 = 630;
pub const CARD_H: u32 = 880;

/// Warp the quad to a flat 630x880 card (10 px per mm).
pub fn warp_card(frame: &RgbImage, q: &Quad) -> Option<RgbImage> {
    warp_card_sized(frame, q, CARD_W, CARD_H)
}
/// Warp the quad to a flat `w`x`h` card (saved scan images: the card's size in the frame).
pub fn warp_card_sized(frame: &RgbImage, q: &Quad, w: u32, h: u32) -> Option<RgbImage> {
    let to = [(0.0, 0.0), (w as f32, 0.0), (w as f32, h as f32), (0.0, h as f32)];
    // Forward map frame quad -> flat card; warp_into inverts it per output pixel.
    let p = Projection::from_control_points(*q, to)?;
    let mut out = RgbImage::new(w, h);
    warp_into(frame, p, Interpolation::Bilinear, Border::Constant(image::Rgb([0, 0, 0])), &mut out);
    Some(out)
}

/// How the warped card is oriented before cropping the title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orient {
    Upright,
    Rot180,
    MirrorH,
    MirrorV,
}

impl Orient {
    pub fn apply(self, card: &RgbImage) -> RgbImage {
        match self {
            Orient::Upright => card.clone(),
            Orient::Rot180 => imageops::rotate180(card),
            Orient::MirrorH => imageops::flip_horizontal(card),
            Orient::MirrorV => imageops::flip_vertical(card),
        }
    }
    /// The orientation with this `name()` (upright for anything else).
    pub fn from_name(s: &str) -> Orient {
        match s {
            "rot180" => Orient::Rot180,
            "mirror-h" => Orient::MirrorH,
            "mirror-v" => Orient::MirrorV,
            _ => Orient::Upright,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Orient::Upright => "upright",
            Orient::Rot180 => "rot180",
            Orient::MirrorH => "mirror-h",
            Orient::MirrorV => "mirror-v",
        }
    }
}

/// Title strip region as fractions of the card (x0, y0, x1, y1), for a quad on
/// the card's outer (black) border.
pub const TITLE_BOX: (f32, f32, f32, f32) = (0.068, 0.038, 0.84, 0.102);
/// The same strip when the detector locked onto the inner frame edge instead
/// (common when the black border blends into a dark background).
pub const TITLE_BOX_INNER: (f32, f32, f32, f32) = (0.03, 0.008, 0.83, 0.078);
/// Read regions tried for every frame.
#[derive(Debug, Clone, Copy)]
pub struct TitleCrop {
    pub rect: (f32, f32, f32, f32),
    /// Upscale factor before OCR.
    pub scale: u32,
    /// tesseract page segmentation mode: 7 = one line, 6 = block (several lines).
    pub psm: u32,
}

pub const TITLE_CROPS: [TitleCrop; 4] = [
    TitleCrop { rect: TITLE_BOX, scale: 2, psm: 7 },
    // Block mode and a bigger upscale: old-frame titles (light text on a dark
    // border, mana symbols on the same line) come out as one line plus junk.
    TitleCrop { rect: TITLE_BOX_INNER, scale: 3, psm: 6 },
    // Whole top band as a block: tesseract finds the title line itself, which
    // works when the quad is a little off; each line is matched separately.
    TitleCrop { rect: (0.0, 0.0, 0.88, 0.2), scale: 1, psm: 6 },
    // The outer strip a little lower: the outline ran a few pixels past the
    // card's top edge (snapped onto something touching it).
    TitleCrop { rect: (0.068, 0.062, 0.84, 0.128), scale: 2, psm: 7 },
];
/// Art box, used for the swap hash (and later for v0.0.2 art matching).
pub const ART_BOX: (f32, f32, f32, f32) = (0.10, 0.13, 0.90, 0.53);

pub fn crop_frac(img: &RgbImage, b: (f32, f32, f32, f32)) -> RgbImage {
    let (w, h) = img.dimensions();
    let x0 = (b.0 * w as f32) as u32;
    let y0 = (b.1 * h as f32) as u32;
    let x1 = ((b.2 * w as f32) as u32).min(w);
    let y1 = ((b.3 * h as f32) as u32).min(h);
    imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image()
}

/// Gray title strip ready for OCR: upscaled so text is ~40-50 px tall, contrast
/// stretched, dark text on light background (inverted if the strip is dark).
pub fn prepare_title(card: &RgbImage, c: &TitleCrop) -> GrayImage {
    let strip = crop_frac(card, c.rect);
    let g = imageops::grayscale(&strip);
    let g = if c.scale > 1 { imageops::resize(&g, g.width() * c.scale, g.height() * c.scale, imageops::FilterType::CatmullRom) } else { g };
    let mut hist = [0u32; 256];
    for p in g.pixels() {
        hist[p.0[0] as usize] += 1;
    }
    let n = (g.width() * g.height()) as f32;
    let pct = |f: f32| {
        let mut acc = 0u32;
        for (i, c) in hist.iter().enumerate() {
            acc += c;
            if acc as f32 >= f * n {
                return i as f32;
            }
        }
        255.0
    };
    let (lo, hi) = (pct(0.02), pct(0.98));
    let span = (hi - lo).max(1.0);
    let median = pct(0.5);
    let invert = median < (lo + hi) / 2.0 - 10.0;
    let g = stretched(&g, lo, span, invert);
    // Pad with white: tesseract does badly on text touching the image edge.
    const PAD: u32 = 24;
    let mut out = GrayImage::from_pixel(g.width() + 2 * PAD, g.height() + 2 * PAD, Luma([255]));
    for (x, y, p) in g.enumerate_pixels() {
        out.put_pixel(x + PAD, y + PAD, *p);
    }
    out
}

fn stretched(g: &GrayImage, lo: f32, span: f32, invert: bool) -> GrayImage {
    let mut out = GrayImage::new(g.width(), g.height());
    for (x, y, p) in g.enumerate_pixels() {
        let mut v = ((p.0[0] as f32 - lo) / span * 255.0).clamp(0.0, 255.0);
        if invert {
            v = 255.0 - v;
        }
        out.put_pixel(x, y, Luma([v as u8]));
    }
    out
}

