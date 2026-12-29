// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Scanner settings mapped onto existing `mtgcat` CLI flags.

use std::path::PathBuf;

/// Main `mtgcat` run options the GUI exposes.
#[derive(Clone, Debug)]
pub struct ScanSettings {
    pub device: String,
    pub focus: String,
    pub exposure: String,
    pub method: String,
    pub reader: String,
    pub set: bool,
    pub link: bool,
    pub price: bool,
    pub unique: bool,
    pub unique_reset: bool,
    pub max_card_count: u32,
    pub size: String,
    pub pixel_format: String,
    pub preview_fps: f32,
    pub preview_width: u32,
    pub include_price_preview: bool,
    pub no_save_scans: bool,
    pub hires_still: String,
    pub price_source: String,
    pub flip: String,
    pub votes: u32,
    pub min_score: f32,
    pub timeout: f64,
    pub once: bool,
    pub data_dir: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub verbose: bool,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            device: String::new(),
            focus: "sweep".into(),
            exposure: "auto".into(),
            method: "text".into(),
            reader: "auto".into(),
            set: true,
            link: true,
            price: true,
            unique: true,
            unique_reset: false,
            max_card_count: 1,
            size: "1920x1080".into(),
            pixel_format: "auto".into(),
            preview_fps: 10.0,
            preview_width: 960,
            include_price_preview: true,
            no_save_scans: false,
            hires_still: "auto".into(),
            price_source: "auto".into(),
            flip: "auto".into(),
            votes: 3,
            min_score: 0.85,
            timeout: 0.0,
            once: false,
            data_dir: None,
            output: Some(PathBuf::from("cards.yaml")),
            verbose: false,
        }
    }
}

impl ScanSettings {
    /// CLI arguments for `mtgcat` (JSONL on stdout, YAML written by the GUI).
    pub fn mtgcat_args(&self, preview_addr: &str) -> Vec<String> {
        let mut a = vec![
            "--format".into(),
            "jsonl".into(),
            "--preview".into(),
            preview_addr.into(),
            "--preview-fps".into(),
            format!("{}", self.preview_fps),
            "--preview-width".into(),
            format!("{}", self.preview_width),
            "-d".into(),
            self.device.clone(),
            "--focus".into(),
            self.focus.clone(),
            "--exposure".into(),
            self.exposure.clone(),
            "--method".into(),
            self.method.clone(),
            "--reader".into(),
            self.reader.clone(),
            "--max-card-count".into(),
            format!("{}", self.max_card_count.max(1)),
            "--size".into(),
            self.size.clone(),
            "--pixel-format".into(),
            self.pixel_format.clone(),
            "--hires-still".into(),
            self.hires_still.clone(),
            "--price-source".into(),
            self.price_source.clone(),
            "--flip".into(),
            self.flip.clone(),
            "--votes".into(),
            format!("{}", self.votes),
            "--min-score".into(),
            format!("{}", self.min_score),
        ];
        if self.set {
            a.push("--set".into());
        }
        if self.link {
            a.push("--link".into());
        }
        if self.price {
            a.push("--price".into());
        }
        if self.unique {
            a.push("--unique".into());
            if self.unique_reset {
                a.push("--unique-reset".into());
            }
        }
        if self.include_price_preview {
            a.push("--include-price-preview".into());
        }
        if self.no_save_scans {
            a.push("--no-save-scans".into());
        }
        if self.once {
            a.push("--once".into());
        }
        if self.timeout > 0.0 {
            a.push("--timeout".into());
            a.push(format!("{}", self.timeout));
        }
        if let Some(d) = &self.data_dir {
            a.push("--data-dir".into());
            a.push(d.display().to_string());
        }
        if self.verbose {
            a.push("-v".into());
        }
        // Phone loopback has no useful autofocus sweep.
        if self.device == crate::devices::VIDEO10 && self.focus == "sweep" {
            if let Some(i) = a.iter().position(|x| x == "--focus") {
                a[i + 1] = "auto".into();
            }
        }
        a
    }
}

/// Focus combo values: auto, sweep, or a number.
pub fn focus_cli(mode: &str, value: i64) -> String {
    match mode {
        "auto" => "auto".into(),
        "sweep" => "sweep".into(),
        _ => value.clamp(0, 250).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_include_preview_jsonl_and_main_flags() {
        let s = ScanSettings { device: "/dev/video0".into(), ..Default::default() };
        let a = s.mtgcat_args("127.0.0.1:18090");
        let joined = a.join(" ");
        assert!(joined.contains("--format jsonl"));
        assert!(joined.contains("--preview 127.0.0.1:18090"));
        assert!(joined.contains("--price"));
        assert!(joined.contains("--set"));
        assert!(joined.contains("-d /dev/video0"));
        assert!(!joined.contains(" -o "), "GUI writes YAML itself so stdout stays JSONL");
    }

    #[test]
    fn video10_sweep_becomes_auto() {
        let s = ScanSettings { device: "/dev/video10".into(), focus: "sweep".into(), ..Default::default() };
        let a = s.mtgcat_args("127.0.0.1:9");
        let i = a.iter().position(|x| x == "--focus").unwrap();
        assert_eq!(a[i + 1], "auto");
    }

    #[test]
    fn focus_cli_values() {
        assert_eq!(focus_cli("auto", 30), "auto");
        assert_eq!(focus_cli("sweep", 30), "sweep");
        assert_eq!(focus_cli("fixed", 30), "30");
        assert_eq!(focus_cli("fixed", 999), "250");
    }
}
