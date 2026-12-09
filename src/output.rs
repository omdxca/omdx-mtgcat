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
    /// "text" (title read) or "image" (picture match).
    pub method: &'a str,
    /// Picture matches: keypoint inliers of the best picture and of the best different card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inliers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner_up: Option<u32>,
    /// Only with --set (and a picture match): set, collector_number, set_exact,
    /// set_confidence, set_candidates.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub set: Option<&'a crate::art::SetInfo>,
    /// Only with --link: Scryfall page (utm parameters removed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scryfall_uri: Option<String>,
    pub orient: &'a str,
    pub session: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'a str>,
    pub ts: f64,
}

/// A price answer for a card that was printed earlier (`--price`).
#[derive(Serialize, Debug)]
pub struct PriceEvent<'a> {
    pub event: &'a str,
    pub session: u64,
    pub name: &'a str,
    pub oracle_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scryfall_uri: Option<&'a str>,
    #[serde(flatten)]
    pub fields: serde_json::Map<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'a str>,
    pub ts: f64,
    /// Text form of the price (not part of the JSON).
    #[serde(skip)]
    pub text: &'a str,
}

pub struct Output {
    json: bool,
    file: Option<File>,
    /// Name on the most recent text card line (a price line names its card only when another card came since).
    last_card: Option<String>,
}

impl Output {
    pub fn new(json: bool, path: Option<&Path>) -> Result<Self> {
        let file = match path {
            Some(p) => Some(std::fs::OpenOptions::new().create(true).append(true).open(p).with_context(|| format!("open {}", p.display()))?),
            None => None,
        };
        Ok(Output { json, file, last_card: None })
    }

    #[cfg(test)]
    pub fn plain(json: bool) -> Self {
        Output { json, file: None, last_card: None }
    }

    pub fn line(&self, r: &Record) -> String {
        if self.json {
            serde_json::to_string(r).unwrap_or_default()
        } else {
            let set = r.set.map_or(String::new(), |s| s.suffix());
            let link = r.scryfall_uri.as_deref().map_or(String::new(), |u| format!(" {u}"));
            match r.previous {
                Some(p) => format!("{}{set} (corrected, was: {p}){link}", r.id.name),
                None => format!("{}{set}{link}", r.id.name),
            }
        }
    }

    pub fn emit(&mut self, r: &Record) -> Result<()> {
        let line = self.line(r);
        self.last_card = Some(r.id.name.clone());
        self.emit_line(&line)
    }

    /// Text of a price line: indented under the card's line; with the card's name when another
    /// card was printed since (prices arrive after the names, so they can interleave).
    pub fn price_line(&self, p: &PriceEvent) -> String {
        if self.json {
            serde_json::to_string(p).unwrap_or_default()
        } else if self.last_card.as_deref() == Some(p.name) {
            format!("\t{}", p.text)
        } else {
            format!("\t{}: {}", p.name, p.text)
        }
    }

    pub fn emit_price(&mut self, p: &PriceEvent) -> Result<()> {
        let line = self.price_line(p);
        self.emit_line(&line)
    }

    pub fn is_json(&self) -> bool {
        self.json
    }

    /// Write one already formatted line (e.g. a JSON event) to stdout and the file.
    pub fn emit_line(&mut self, line: &str) -> Result<()> {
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
        let r = Record { event: "corrected", id: &id, previous: Some("Frog"), score: 0.9, ocr_conf: 80.0, votes: 5, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 2, source: None, ts: 1.0 };
        assert_eq!(Output::plain(false).line(&r), "Fog (corrected, was: Frog)");
        let j: serde_json::Value = serde_json::from_str(&Output::plain(true).line(&r)).unwrap();
        assert_eq!(j["event"], "corrected");
        assert_eq!(j["name"], "Fog");
        assert_eq!(j["previous"], "Frog");
        assert!(j.get("set").is_none());
    }
    #[test]
    fn set_fields_only_when_given() {
        let id = CardIdentity { name: "Strix Serenade".into(), oracle_id: "x".into(), face: None, set: None };
        let si = crate::art::SetInfo { set: "mh3".into(), collector_number: "71".into(), set_exact: true, set_confidence: "exact", set_candidates: vec![] };
        let mut r = Record { event: "card", id: &id, previous: None, score: 0.9, ocr_conf: 0.0, votes: 2, reader: "image", method: "image", inliers: Some(150), runner_up: Some(12), set: None, scryfall_uri: None, orient: "upright", session: 1, source: None, ts: 1.0 };
        let text = Output::plain(false);
        let json = Output::plain(true);
        assert_eq!(text.line(&r), "Strix Serenade");
        let j: serde_json::Value = serde_json::from_str(&json.line(&r)).unwrap();
        assert!(j.get("set").is_none() && j.get("collector_number").is_none());
        assert_eq!(j["method"], "image");
        assert_eq!(j["inliers"], 150);
        r.set = Some(&si);
        assert_eq!(text.line(&r), "Strix Serenade (mh3 #71)");
        let j: serde_json::Value = serde_json::from_str(&json.line(&r)).unwrap();
        assert_eq!(j["set"], "mh3");
        assert_eq!(j["collector_number"], "71");
        assert_eq!(j["set_exact"], true);
        assert_eq!(j["set_confidence"], "exact");
        assert!(j.get("set_candidates").is_none());
    }

    #[test]
    fn link_is_appended_and_in_json() {
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let mut r = Record { event: "card", id: &id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, source: None, ts: 1.0 };
        let (text, json) = (Output::plain(false), Output::plain(true));
        assert!(serde_json::from_str::<serde_json::Value>(&json.line(&r)).unwrap().get("scryfall_uri").is_none(), "no link without --link");
        r.scryfall_uri = Some("https://scryfall.com/card/m10/1/fog".into());
        assert_eq!(text.line(&r), "Fog https://scryfall.com/card/m10/1/fog");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&json.line(&r)).unwrap()["scryfall_uri"], "https://scryfall.com/card/m10/1/fog");
        let si = crate::art::SetInfo { set: "m10".into(), collector_number: "1".into(), set_exact: true, set_confidence: "exact", set_candidates: vec![] };
        r.set = Some(&si);
        r.previous = Some("Frog");
        assert_eq!(text.line(&r), "Fog (m10 #1) (corrected, was: Frog) https://scryfall.com/card/m10/1/fog");
    }

    #[test]
    fn price_line_names_the_card_only_after_another_card() {
        let id = |n: &str| CardIdentity { name: n.into(), oracle_id: "x".into(), face: None, set: None };
        let rec = |i| Record { event: "card", id: i, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, source: None, ts: 1.0 };
        let mut o = Output::plain(false);
        let (fog, bolt) = (id("Fog"), id("Lightning Bolt"));
        let price = |name| PriceEvent { event: "price", session: 1, name, oracle_id: "x", scryfall_uri: None, fields: serde_json::Map::new(), source: None, ts: 2.0, text: "$1.23 (foil $4.56)" };
        o.last_card = Some(rec(&fog).id.name.clone());
        assert_eq!(o.price_line(&price("Fog")), "\t$1.23 (foil $4.56)");
        o.last_card = Some(rec(&bolt).id.name.clone());
        assert_eq!(o.price_line(&price("Fog")), "\tFog: $1.23 (foil $4.56)");
        let mut f = serde_json::Map::new();
        f.insert("scope".into(), "print".into());
        f.insert("usd".into(), 1.23.into());
        let j = Output::plain(true).price_line(&PriceEvent { fields: f, scryfall_uri: Some("https://scryfall.com/x"), ..price("Fog") });
        assert_eq!(j, r#"{"event":"price","session":1,"name":"Fog","oracle_id":"x","scryfall_uri":"https://scryfall.com/x","scope":"print","usd":1.23,"ts":2.0}"#);
    }

    #[test]
    fn appends_to_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cards.txt");
        std::fs::write(&p, "Old\n").unwrap();
        let mut o = Output::new(false, Some(&p)).unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let r = Record { event: "card", id: &id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, source: None, ts: 1.0 };
        o.emit(&r).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "Old\nFog\n");
    }
}
