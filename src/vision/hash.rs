// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! 64-bit difference hash (dHash) of the art box: cheap, robust to small
//! lighting changes, changes a lot when a different card is shown.

use image::{imageops, RgbImage};

pub fn dhash(img: &RgbImage) -> u64 {
    let g = imageops::grayscale(img);
    let g = imageops::resize(&g, 9, 8, imageops::FilterType::Triangle);
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h <<= 1;
            if g.get_pixel(x, y).0[0] < g.get_pixel(x + 1, y).0[0] {
                h |= 1;
            }
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    #[test]
    fn similar_images_similar_hash() {
        let a = RgbImage::from_fn(90, 80, |x, y| Rgb([(x * 2) as u8, (y * 3) as u8, 50]));
        let b = RgbImage::from_fn(90, 80, |x, y| Rgb([(x * 2 + 10) as u8, (y * 3 + 5) as u8, 60]));
        let c = RgbImage::from_fn(90, 80, |x, y| Rgb([(255 - x * 2) as u8, ((y * 7) % 200) as u8, 50]));
        let d_ab = crate::tracker::hamming(dhash(&a), dhash(&b));
        let d_ac = crate::tracker::hamming(dhash(&a), dhash(&c));
        assert!(d_ab < 8, "{d_ab}");
        assert!(d_ac > 30, "{d_ac}");
    }
}
