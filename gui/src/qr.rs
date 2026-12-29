// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! QR code PNG for the phone camera URL.

use anyhow::{Context, Result};
use image::{ImageBuffer, Luma};

/// Encode `text` as a PNG QR code (quiet zone included).
pub fn qr_png(text: &str, scale: u32) -> Result<Vec<u8>> {
    let code = qrcode::QrCode::new(text.as_bytes()).context("QR encode")?;
    let img: ImageBuffer<Luma<u8>, Vec<u8>> = code.render::<Luma<u8>>().quiet_zone(true).module_dimensions(scale, scale).build();
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_png_has_png_magic() {
        let png = qr_png("https://192.168.8.232:8443/", 4).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(png.len() > 100);
    }
}
