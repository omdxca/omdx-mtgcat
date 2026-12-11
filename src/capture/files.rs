// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

use super::{Frame, FrameSource, HiresSwitch};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub struct FileSource {
    files: Vec<PathBuf>,
    pos: usize,
    /// Simulated time between files (sequence mode).
    pub step: f64,
    /// Replay of `--hires-still` (testing): `MTGCAT_HIRES_REPLAY=DIR` gives DIR's images, in turn,
    /// as the frames of each hi-res still. (files, next index, size, active)
    hires: Option<(Vec<PathBuf>, usize, (u32, u32), bool)>,
}

/// Environment variable naming a directory of still frames that `--input` hands out as the
/// camera's hi-res stills (`--hires-still` replay, for testing).
pub const HIRES_REPLAY_ENV: &str = "MTGCAT_HIRES_REPLAY";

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
        let hires = match std::env::var_os(HIRES_REPLAY_ENV) {
            Some(d) => {
                let files = list_images(Path::new(&d))?;
                let first = files.first().with_context(|| format!("{HIRES_REPLAY_ENV}: no images in {}", Path::new(&d).display()))?;
                let size = image::image_dimensions(first).with_context(|| format!("read {}", first.display()))?;
                Some((files, 0, size, false))
            }
            None => None,
        };
        Ok(FileSource { files: list_images(p)?, pos: 0, step, hires })
    }
}

impl FrameSource for FileSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        if let Some((files, next, _, true)) = self.hires.as_mut() {
            let p = files[*next % files.len()].clone();
            *next += 1;
            let img = image::open(&p).with_context(|| format!("read {}", p.display()))?.to_rgb8();
            let t = self.pos as f64 * self.step;
            return Ok(Some(Frame { img, t, label: format!("hires:{}", p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()) }));
        }
        let Some(p) = self.files.get(self.pos) else { return Ok(None) };
        let t = self.pos as f64 * self.step;
        self.pos += 1;
        let img = image::open(p).with_context(|| format!("read {}", p.display()))?.to_rgb8();
        Ok(Some(Frame { img, t, label: p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }))
    }

    fn hires_mode(&self) -> Option<(u32, u32)> {
        self.hires.as_ref().map(|h| h.2)
    }

    fn hires_begin(&mut self) -> Result<Option<HiresSwitch>> {
        Ok(self.hires.as_mut().map(|h| {
            h.3 = true;
            HiresSwitch { width: h.2 .0, height: h.2 .1, ..Default::default() }
        }))
    }

    fn hires_end(&mut self) -> Result<HiresSwitch> {
        if let Some(h) = self.hires.as_mut() {
            h.3 = false;
        }
        Ok(HiresSwitch::default())
    }
}
