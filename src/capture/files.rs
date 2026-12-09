// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

use super::{Frame, FrameSource};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub struct FileSource {
    files: Vec<PathBuf>,
    pos: usize,
    /// Simulated time between files (sequence mode).
    pub step: f64,
}

pub fn list_images(p: &Path) -> Result<Vec<PathBuf>> {
    if p.is_file() {
        return Ok(vec![p.to_path_buf()]);
    }
    if !p.is_dir() {
        bail!("{} is not a file or directory", p.display());
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("jpg" | "jpeg" | "png"))
        })
        .collect();
    v.sort();
    Ok(v)
}

impl FileSource {
    pub fn new(p: &Path, step: f64) -> Result<Self> {
        Ok(FileSource { files: list_images(p)?, pos: 0, step })
    }
}

impl FrameSource for FileSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        let Some(p) = self.files.get(self.pos) else { return Ok(None) };
        let t = self.pos as f64 * self.step;
        self.pos += 1;
        let img = image::open(p).with_context(|| format!("read {}", p.display()))?.to_rgb8();
        Ok(Some(Frame { img, t, label: p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }))
    }
}
