// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Runs the `tesseract` CLI on a PNG of the title strip (single line mode)
//! and parses its TSV output for text and confidence. Uses the program from
//! the `tesseract-ocr` package; no libtesseract headers needed at build time.

use super::RawRead;
use anyhow::{bail, Context, Result};
use image::GrayImage;
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};
use std::time::Instant;

pub fn available() -> bool {
    Command::new("tesseract").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Parse tesseract TSV into lines of (text, confidence). Level 5 rows are
/// words; columns 2-4 identify the line, 10 is conf, 11 text.
pub fn parse_tsv_lines(tsv: &str) -> Vec<(String, f32)> {
    let mut out: Vec<((String, String, String), Vec<String>, f32, f32)> = Vec::new();
    for line in tsv.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let conf: f32 = cols[10].parse().unwrap_or(-1.0);
        let text = cols[11].trim();
        if conf < 0.0 || !text.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        let key = (cols[2].to_string(), cols[3].to_string(), cols[4].to_string());
        let w = text.chars().count() as f32;
        match out.iter_mut().find(|e| e.0 == key) {
            Some(e) => {
                e.1.push(text.to_string());
                e.2 += conf * w;
                e.3 += w;
            }
            None => out.push((key, vec![text.to_string()], conf * w, w)),
        }
    }
    out.into_iter().map(|(_, words, cs, w)| (words.join(" "), if w > 0.0 { cs / w } else { 0.0 })).collect()
}

/// Whole output as one line (used for single-line mode).
pub fn parse_tsv(tsv: &str) -> (String, f32) {
    let mut words = Vec::new();
    let mut conf_sum = 0f32;
    let mut weight = 0f32;
    for line in tsv.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let conf: f32 = cols[10].parse().unwrap_or(-1.0);
        let text = cols[11].trim();
        // Frame edges and mana symbols come out as punctuation-only "words";
        // they would drag the confidence down without being part of the name.
        if conf < 0.0 || !text.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        let w = text.chars().count() as f32;
        conf_sum += conf * w;
        weight += w;
        words.push(text.to_string());
    }
    let conf = if weight > 0.0 { conf_sum / weight } else { 0.0 };
    (words.join(" "), conf)
}

pub fn read(strip: &GrayImage, psm: u32) -> Result<RawRead> {
    let t0 = Instant::now();
    let mut png = Vec::new();
    strip.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", "eng", "--psm", &psm.to_string(), "--dpi", "300", "tsv"])
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn tesseract (install the tesseract-ocr package)")?;
    child.stdin.take().unwrap().write_all(&png)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("tesseract failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let tsv = String::from_utf8_lossy(&out.stdout);
    let (text, confidence) = parse_tsv(&tsv);
    let lines = if psm == 7 { vec![(text.clone(), confidence)] } else { parse_tsv_lines(&tsv) };
    Ok(RawRead { text, confidence, lines, reader: "tesseract", millis: t0.elapsed().as_millis() })
}

/// Plain text of an image (lines separated by newlines), optionally limited to `whitelist`
/// characters. For small fixed-format text such as a card's collector line.
pub fn read_with(img: &GrayImage, psm: u32, whitelist: Option<&str>) -> Result<String> {
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    let mut cmd = Command::new("tesseract");
    cmd.args(["stdin", "stdout", "-l", "eng", "--psm", &psm.to_string(), "--dpi", "300"]);
    if let Some(w) = whitelist {
        cmd.args(["-c", &format!("tessedit_char_whitelist={w}")]);
    }
    let mut child = cmd
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn tesseract (install the tesseract-ocr package)")?;
    child.stdin.take().unwrap().write_all(&png)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("tesseract failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tsv_parsing() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
1\t1\t0\t0\t0\t0\t0\t0\t100\t20\t-1\t\n\
5\t1\t1\t1\t1\t1\t0\t0\t50\t20\t90.0\tStrix\n\
5\t1\t1\t1\t1\t2\t60\t0\t50\t20\t70.0\tSerenade\n\
5\t1\t1\t1\t1\t3\t60\t0\t50\t20\t5.0\t(\n";
        let (t, c) = parse_tsv(tsv);
        assert_eq!(t, "Strix Serenade");
        assert!((c - (90.0 * 5.0 + 70.0 * 8.0) / 13.0).abs() < 0.01);
        assert_eq!(parse_tsv("header\n"), (String::new(), 0.0));
        let two = "h\n5\t1\t1\t1\t1\t1\t0\t0\t5\t5\t80\tFog\n5\t1\t1\t1\t2\t1\t0\t9\t5\t5\t40\tInstant\n";
        assert_eq!(parse_tsv_lines(two), vec![("Fog".to_string(), 80.0), ("Instant".to_string(), 40.0)]);
    }
}
