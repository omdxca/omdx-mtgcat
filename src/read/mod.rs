// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Title readers: tesseract (primary, local process) and an optional vision
//! LLM behind an OpenAI-compatible endpoint (fallback).

pub mod tesseract;
pub mod vlm;

#[derive(Debug, Clone, PartialEq)]
pub struct RawRead {
    /// Best line (filled in by the caller after matching) or the only line.
    pub text: String,
    /// All text lines with their confidence (one for single-line reads).
    pub lines: Vec<(String, f32)>,
    /// 0..100. Tesseract mean word confidence; the VLM reports a fixed value.
    pub confidence: f32,
    pub reader: &'static str,
    pub millis: u128,
}
