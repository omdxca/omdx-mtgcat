//! Title readers: tesseract (primary, local process) and an optional vision
//! LLM behind an OpenAI-compatible endpoint (fallback).

pub mod tesseract;
pub mod vlm;

#[derive(Debug, Clone, PartialEq)]
pub struct RawRead {
    pub text: String,
    /// 0..100. Tesseract mean word confidence; the VLM reports a fixed value.
    pub confidence: f32,
    pub reader: &'static str,
    pub millis: u128,
}
