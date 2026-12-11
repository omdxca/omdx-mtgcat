// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Frame sources: a V4L2 camera or image files.

pub mod controls;
pub mod files;
pub mod v4l;

use anyhow::Result;
use image::RgbImage;

pub struct Frame {
    pub img: RgbImage,
    /// Seconds since the source started.
    pub t: f64,
    /// File name or "camera".
    pub label: String,
}

/// A switch to the camera's largest still mode or back (`--hires-still`), see
/// `CameraSource::hires_begin`.
#[derive(Debug, Clone, Default)]
pub struct HiresSwitch {
    /// Size of the frames now delivered.
    pub width: u32,
    pub height: u32,
    /// Frames that arrive sooner than this after the switch are not used (exposure and focus
    /// settle after a stream restart).
    pub settle: std::time::Duration,
    /// How long the switch took (stream stop, restart, first frame, controls put back).
    pub switch: std::time::Duration,
    /// Camera controls the restart changed and that were put back ("focus_absolute 0 -> 135").
    pub notes: Vec<String>,
}

pub trait FrameSource {
    /// Next frame, or None at end of input.
    fn next_frame(&mut self) -> Result<Option<Frame>>;
    /// The largest mode this source can switch to, when it is bigger than the current one.
    fn hires_mode(&self) -> Option<(u32, u32)> {
        None
    }
    /// Switch to `hires_mode` until `hires_end`; next_frame then delivers its frames.
    /// Ok(None): not available.
    fn hires_begin(&mut self) -> Result<Option<HiresSwitch>> {
        Ok(None)
    }
    /// Back to the normal mode (and its camera control values).
    fn hires_end(&mut self) -> Result<HiresSwitch> {
        Ok(HiresSwitch::default())
    }
}
