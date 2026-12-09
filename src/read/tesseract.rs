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

/// Parse tesseract TSV: level 5 rows are words; column 10 is conf, 11 text.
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
        if conf < 0.0 || text.is_empty() {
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

pub fn read(strip: &GrayImage) -> Result<RawRead> {
    let t0 = Instant::now();
    let mut png = Vec::new();
    strip.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", "eng", "--psm", "7", "--dpi", "300", "tsv"])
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
    let (text, confidence) = parse_tsv(&String::from_utf8_lossy(&out.stdout));
    Ok(RawRead { text, confidence, reader: "tesseract", millis: t0.elapsed().as_millis() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tsv_parsing() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
1\t1\t0\t0\t0\t0\t0\t0\t100\t20\t-1\t\n\
5\t1\t1\t1\t1\t1\t0\t0\t50\t20\t90.0\tStrix\n\
5\t1\t1\t1\t1\t2\t60\t0\t50\t20\t70.0\tSerenade\n";
        let (t, c) = parse_tsv(tsv);
        assert_eq!(t, "Strix Serenade");
        assert!((c - (90.0 * 5.0 + 70.0 * 8.0) / 13.0).abs() < 0.01);
        assert_eq!(parse_tsv("header\n"), (String::new(), 0.0));
    }
}
