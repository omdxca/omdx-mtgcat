// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Cheap JPEG checks for incoming frames: SOI/EOI markers and the frame size
//! from the SOF header, without decoding the image.

/// Why a frame was rejected.
#[derive(Debug, PartialEq, Eq)]
pub enum JpegError {
    TooShort,
    NoSoi,
    NoEoi,
    NoSof,
    Truncated,
    ZeroSize,
}

impl std::fmt::Display for JpegError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            JpegError::TooShort => "too short to be a JPEG",
            JpegError::NoSoi => "missing JPEG start marker (FFD8)",
            JpegError::NoEoi => "missing JPEG end marker (FFD9)",
            JpegError::NoSof => "no SOF header (frame size) found",
            JpegError::Truncated => "truncated JPEG segment",
            JpegError::ZeroSize => "JPEG says 0x0",
        };
        f.write_str(s)
    }
}

impl std::error::Error for JpegError {}

/// Width and height of a baseline/progressive JPEG, read from its SOF marker.
pub fn dimensions(data: &[u8]) -> Result<(u32, u32), JpegError> {
    if data.len() < 4 {
        return Err(JpegError::TooShort);
    }
    if data[0] != 0xFF || data[1] != 0xD8 {
        return Err(JpegError::NoSoi);
    }
    // Encoders may pad after EOI; accept FFD9 within the last 32 bytes.
    let tail = &data[data.len().saturating_sub(32)..];
    if !tail.windows(2).any(|w| w == [0xFF, 0xD9]) {
        return Err(JpegError::NoEoi);
    }
    let mut i = 2;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        match marker {
            0xFF => {
                i += 1;
                continue;
            }
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => {
                i += 2;
                continue;
            }
            0xD9 | 0xDA => break, // EOI or start of scan before any SOF
            _ => {}
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if len < 2 {
            return Err(JpegError::Truncated);
        }
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            if i + 9 > data.len() {
                return Err(JpegError::Truncated);
            }
            let h = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            let w = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
            if w == 0 || h == 0 {
                return Err(JpegError::ZeroSize);
            }
            return Ok((w, h));
        }
        i += 2 + len;
    }
    Err(JpegError::NoSof)
}

/// Encode a solid-colour JPEG (used as the "no phone connected" frame).
pub fn solid(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(width, height, image::Rgb(rgb));
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70);
    enc.encode_image(&img).expect("in-memory JPEG encode");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_size_of_real_jpeg() {
        let j = solid(1920, 1080, [10, 20, 30]);
        assert_eq!(dimensions(&j), Ok((1920, 1080)));
        let j = solid(37, 5, [0, 0, 0]);
        assert_eq!(dimensions(&j), Ok((37, 5)));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(dimensions(b""), Err(JpegError::TooShort));
        assert_eq!(dimensions(b"\x89PNG\r\n\x1a\n...."), Err(JpegError::NoSoi));
        let mut j = solid(64, 48, [1, 2, 3]);
        j.truncate(j.len() / 2);
        assert_eq!(dimensions(&j), Err(JpegError::NoEoi));
        // SOI + EOI, nothing in between.
        assert_eq!(dimensions(&[0xFF, 0xD8, 0xFF, 0xD9]), Err(JpegError::NoSof));
    }

    #[test]
    fn handles_padding_after_eoi() {
        let mut j = solid(16, 16, [0, 0, 0]);
        j.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(dimensions(&j), Ok((16, 16)));
    }
}
