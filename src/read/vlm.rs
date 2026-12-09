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
