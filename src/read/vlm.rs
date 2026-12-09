// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Optional fallback: ask a local vision model (OpenAI-compatible
//! /v1/chat/completions, e.g. `models serve qwen2.5-vl-3b-instruct --port 8081`)
//! to transcribe the title. Its answer goes through the same matcher and
//! confidence rule as tesseract output, so a hallucinated name that is not a
//! real card is discarded.

use super::RawRead;
use anyhow::{Context, Result};
use base64::Engine;
use image::RgbImage;
use std::io::Cursor;
use std::time::{Duration, Instant};

pub struct Vlm {
    endpoint: String,
    model: String,
    agent: ureq::Agent,
}

/// Confidence assigned to a VLM answer (it reports none).
pub const VLM_CONFIDENCE: f32 = 80.0;

impl Vlm {
    pub fn new(endpoint: &str, model: &str, timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into();
        Vlm { endpoint: endpoint.trim_end_matches('/').to_string(), model: model.to_string(), agent }
    }

    /// Quick reachability check (GET /models with a short timeout).
    pub fn reachable(&self) -> bool {
        let a: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(700))).build().into();
        a.get(&format!("{}/models", self.endpoint)).call().is_ok()
    }

    pub fn read(&self, img: &RgbImage) -> Result<RawRead> {
        let t0 = Instant::now();
        let mut jpg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg)?;
        let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&jpg));
        let body = serde_json::json!({
            "model": self.model,
            "temperature": 0,
            "max_tokens": 32,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": url}},
                    {"type": "text", "text": "This is the top of a Magic: The Gathering card. Reply with the card name printed in its title bar, exactly as printed, and nothing else. If no title bar with a name is clearly visible, reply NONE. Do not guess from the artwork."}
                ]
            }]
        });
        let v: serde_json::Value = self
            .agent
            .post(&format!("{}/chat/completions", self.endpoint))
            .send_json(&body)
            .context("VLM request")?
            .body_mut()
            .read_json()?;
        let mut text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").lines().next().unwrap_or("").trim().trim_matches('"').to_string();
        if text.eq_ignore_ascii_case("none") || text.eq_ignore_ascii_case("none.") {
            text.clear();
        }
        Ok(RawRead { lines: vec![(text.clone(), VLM_CONFIDENCE)], text, confidence: VLM_CONFIDENCE, reader: "vlm", millis: t0.elapsed().as_millis() })
    }
}

/// One vision-model request in flight at a time, on its own thread, so the
/// camera loop and tesseract keep running while the model thinks.
pub struct VlmWorker {
    tx: std::sync::mpsc::Sender<Job>,
    rx: std::sync::Mutex<std::sync::mpsc::Receiver<Done>>,
    busy: bool,
    pub last_start: Option<Instant>,
}

pub struct Job {
    pub strip: RgbImage,
    /// Caller's tag (card session); returned with the answer.
    pub tag: u64,
    pub orient: crate::vision::warp::Orient,
    pub crop: usize,
}

pub struct Done {
    pub tag: u64,
    pub orient: crate::vision::warp::Orient,
    pub crop: usize,
    pub res: std::result::Result<RawRead, String>,
}

/// Tag of the start-up warm-up request (its answer is dropped).
pub const WARMUP_TAG: u64 = u64::MAX;

/// Shrink a strip so it is at most `max_w` pixels wide (fewer image tokens, faster).
pub fn shrink(img: &RgbImage, max_w: u32) -> RgbImage {
    if max_w == 0 || img.width() <= max_w {
        return img.clone();
    }
    let h = ((img.height() as f32 * max_w as f32 / img.width() as f32).round() as u32).max(1);
    image::imageops::resize(img, max_w, h, image::imageops::FilterType::Triangle)
}

impl VlmWorker {
    /// Start the thread. `warm_up`: send a small request right away so the
    /// model and the image encoder are loaded before the first card.
    pub fn spawn(vlm: Vlm, max_w: u32, warm_up: bool) -> VlmWorker {
        let (tx, jobs) = std::sync::mpsc::channel::<Job>();
        let (done, rx) = std::sync::mpsc::channel::<Done>();
        std::thread::spawn(move || {
            for j in jobs {
                let res = vlm.read(&shrink(&j.strip, max_w)).map_err(|e| format!("{e:#}"));
                if done.send(Done { tag: j.tag, orient: j.orient, crop: j.crop, res }).is_err() {
                    break;
                }
            }
        });
        let mut w = VlmWorker { tx, rx: std::sync::Mutex::new(rx), busy: false, last_start: None };
        if warm_up {
            let strip = RgbImage::from_pixel(max_w.clamp(64, 448), 64, image::Rgb([200, 200, 200]));
            w.submit(Job { strip, tag: WARMUP_TAG, orient: crate::vision::warp::Orient::Upright, crop: 0 });
        }
        w
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn submit(&mut self, j: Job) {
        if self.tx.send(j).is_ok() {
            self.busy = true;
            self.last_start = Some(Instant::now());
        }
    }

    /// A finished request, if any (non-blocking, or waiting when `wait`).
    pub fn poll(&mut self, wait: bool) -> Option<Done> {
        loop {
            let rx = self.rx.lock().unwrap();
            let d = if wait && self.busy { rx.recv().ok() } else { rx.try_recv().ok() };
            drop(rx);
            let d = d?;
            self.busy = false;
            if d.tag == WARMUP_TAG {
                if wait {
                    continue;
                }
                return None;
            }
            return Some(d);
        }
    }
}
