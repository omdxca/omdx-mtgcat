// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! stdout (and optional --output file) printer. One line per event, flushed
//! immediately so pipes (`| tee`, `| while read`) see each card as it happens.

use crate::catalog::CardIdentity;
use anyhow::{Context, Result};
use serde::Serialize;
use std::fs::File;
use std::io::Write;
use std::path::Path;

#[derive(Serialize, Debug)]
pub struct Record<'a> {
    pub event: &'a str,
    #[serde(flatten)]
    pub id: &'a CardIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<&'a str>,
    pub score: f32,
    pub ocr_conf: f32,
    pub votes: u32,
    pub reader: &'a str,
    pub orient: &'a str,
    pub session: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'a str>,
    pub ts: f64,
}

pub struct Output {
    json: bool,
    file: Option<File>,
}

impl Output {
    pub fn new(json: bool, path: Option<&Path>) -> Result<Self> {
        let file = match path {
            Some(p) => Some(std::fs::OpenOptions::new().create(true).append(true).open(p).with_context(|| format!("open {}", p.display()))?),
            None => None,
        };
        Ok(Output { json, file })
    }

    pub fn line(&self, r: &Record) -> String {
        if self.json {
            serde_json::to_string(r).unwrap_or_default()
        } else {
            match r.previous {
                Some(p) => format!("{} (corrected, was: {p})", r.id.name),
                None => r.id.name.clone(),
            }
        }
    }

    pub fn emit(&mut self, r: &Record) -> Result<()> {
        let line = self.line(r);
        let mut so = std::io::stdout().lock();
        // A closed pipe (e.g. `| head -1`) ends the program quietly.
        if writeln!(so, "{line}").and_then(|_| so.flush()).is_err() {
            std::process::exit(0);
        }
        if let Some(f) = &mut self.file {
            writeln!(f, "{line}")?;
            f.flush()?;
        }
        Ok(())
    }
}

pub fn now_ts() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_json_lines() {
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let r = Record { event: "corrected", id: &id, previous: Some("Frog"), score: 0.9, ocr_conf: 80.0, votes: 5, reader: "tesseract", orient: "upright", session: 2, source: None, ts: 1.0 };
        assert_eq!(Output { json: false, file: None }.line(&r), "Fog (corrected, was: Frog)");
        let j: serde_json::Value = serde_json::from_str(&Output { json: true, file: None }.line(&r)).unwrap();
        assert_eq!(j["event"], "corrected");
        assert_eq!(j["name"], "Fog");
        assert_eq!(j["previous"], "Frog");
        assert!(j.get("set").is_none());
    }
    #[test]
    fn appends_to_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cards.txt");
        std::fs::write(&p, "Old\n").unwrap();
        let mut o = Output::new(false, Some(&p)).unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let r = Record { event: "card", id: &id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", orient: "upright", session: 1, source: None, ts: 1.0 };
        o.emit(&r).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "Old\nFog\n");
    }
}
