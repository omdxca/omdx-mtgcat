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

pub trait FrameSource {
    /// Next frame, or None at end of input.
    fn next_frame(&mut self) -> Result<Option<Frame>>;
}
