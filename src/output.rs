// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! stdout (and optional --output file) printer. Each event is flushed immediately so pipes
//! (`| tee`, `| while read`) see each card as it happens.
//!
//! `--format json` is one array. On stdout `[` comes first, items are separated by `,\n` and `]`
//! closes it when the run ends cleanly. An `-o` file is a valid array after every item: the item
//! is written over the closing `]`, which is written again after it (so a killed run leaves a
//! valid file). An existing file must be an array (else nothing is written to it).
//! `--format yaml` is one top-level sequence; an old (`---` documents) file is converted first.

use crate::catalog::CardIdentity;
use crate::format::{self, Format, Row};
use anyhow::{Context, Result};
use serde::Serialize;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

#[derive(Serialize, Debug)]
pub struct Record<'a> {
    pub event: &'a str,
    #[serde(flatten)]
    pub id: &'a CardIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<&'a str>,
    pub score: f64,
    pub ocr_conf: f64,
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
    /// --multiple-cards: the card's number while it stays in view (#1, #2, ... on the preview).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<u32>,
    /// --multiple-cards: where the card is, x0,y0,x1,y1 in frame pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[i32; 4]>,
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
    format: Format,
    file: Option<File>,
    /// Name on the most recent text card line (a price line names its card only when another card came since).
    last_card: Option<String>,
    finished: bool,
    /// json: items written to stdout so far (for the `,` separators).
    stdout_items: usize,
    /// json -o file: where the closing `\n]\n` starts, and whether the array has items.
    json_file: Option<(u64, bool)>,
    /// csv: the columns (an existing file's header decides).
    csv_cols: Vec<String>,
}

/// An existing json `-o` file: (offset after the last item, or after `[`; has items).
/// Empty or blank: None (a new array is started). Not an array: an error, nothing written.
fn json_array_end(text: &str, path: &Path) -> Result<Option<(u64, bool)>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(a)) => {
            let close = text.trim_end().len() - 1; // the final `]`
            let end = text[..close].trim_end().len();
            Ok(Some((end as u64, !a.is_empty())))
        }
        _ => anyhow::bail!(
            "{}: not a JSON array (JSON lines from mtgcat before 0.0.7?). --format json now writes one array; use --format jsonl to add lines to this file, or -o a new file",
            path.display()
        ),
    }
}

impl Output {
    /// Opens `path` (txt, json, yaml and csv append to it; an html page is written fresh, since a
    /// second page appended to the first would not be a valid document) and writes the format's
    /// header (csv column names, the start of the html page) to stdout and the file. A csv file that
    /// already has content keeps its header.
    #[cfg(test)]
    pub fn new(format: Format, path: Option<&Path>) -> Result<Self> {
        Self::open(format, path, false)
    }

    /// `multi`: --multiple-cards (csv gets track and bbox columns, unless an existing file's
    /// header has none).
    pub fn open(format: Format, path: Option<&Path>, multi: bool) -> Result<Self> {
        let mut file_has_header = false;
        let mut csv_cols = format::csv_columns(multi);
        let mut json_file = None;
        let file = match path {
            Some(p) if format == Format::Json => {
                let existing = match std::fs::read_to_string(p) {
                    Ok(t) => Some(t),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e).with_context(|| format!("read {}", p.display())),
                };
                let end = match existing.as_deref() {
                    Some(t) => json_array_end(t, p)?,
                    None => None,
                };
                let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(p).with_context(|| format!("open {}", p.display()))?;
                json_file = Some(match end {
                    Some(e) => e,
                    None => {
                        // new (or blank) file: an empty array
                        f.set_len(0)?;
                        f.write_all(b"[\n]\n")?;
                        f.flush()?;
                        (1, false)
                    }
                });
                Some(f)
            }
            Some(p) => {
                if format == Format::Yaml {
                    convert_old_yaml(p)?;
                }
                let mut o = std::fs::OpenOptions::new();
                o.create(true);
                if format == Format::Html {
                    o.write(true).truncate(true);
                } else {
                    o.append(true);
                }
                let mut f = o.open(p).with_context(|| format!("open {}", p.display()))?;
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                file_has_header = format == Format::Csv && len > 0;
                if file_has_header {
                    let head = std::fs::read_to_string(p).ok().and_then(|t| t.lines().next().map(str::to_string)).unwrap_or_default();
                    let cols: Vec<String> = head.split(',').map(str::to_string).collect();
                    if cols.iter().any(|c| c == "event") && cols.iter().any(|c| c == "name") {
                        if multi && !cols.iter().any(|c| c == "track") {
                            eprintln!("mtgcat: note: {} has no track/bbox columns (written without --multiple-cards); they go in the detail column", p.display());
                        }
                        csv_cols = cols;
                    }
                }
                if format == Format::Yaml && len > 0 && !std::fs::read(p).map(|b| b.ends_with(b"\n")).unwrap_or(true) {
                    f.write_all(b"\n")?; // a last line without its newline
                }
                Some(f)
            }
            None => None,
        };
        let mut out = Output { format, file, last_card: None, finished: false, stdout_items: 0, json_file, csv_cols };
        if format == Format::Json {
            out.write_stdout("[\n");
        }
        let h = if format == Format::Csv { format::csv_header_for(&out.csv_cols) } else { format::header(format) };
        if !h.is_empty() {
            out.write(&h, !file_has_header)?;
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn plain(json: bool) -> Self {
        Output { format: if json { Format::Jsonl } else { Format::Txt }, file: None, last_card: None, finished: false, stdout_items: 0, json_file: None, csv_cols: Vec::new() }
    }

    /// One text (or, for --format json/jsonl, JSON) line of a card event.
    pub fn line(&self, r: &Record) -> String {
        if matches!(self.format, Format::Json | Format::Jsonl) {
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
        self.last_card = Some(r.id.name.clone());
        if self.format == Format::Txt {
            let line = self.line(r);
            return self.write(&format!("{line}\n"), true);
        }
        let fields = match serde_json::to_value(r)? {
            serde_json::Value::Object(m) => m,
            _ => Default::default(),
        };
        self.structured(Row { fields, price_text: None })
    }

    /// Text of a price line: indented under the card's line; with the card's name when another
    /// card was printed since (prices arrive after the names, so they can interleave).
    pub fn price_line(&self, p: &PriceEvent) -> String {
        if matches!(self.format, Format::Json | Format::Jsonl) {
            serde_json::to_string(p).unwrap_or_default()
        } else if self.last_card.as_deref() == Some(p.name) {
            format!("\t{}", p.text)
        } else {
            format!("\t{}: {}", p.name, p.text)
        }
    }

    pub fn emit_price(&mut self, p: &PriceEvent) -> Result<()> {
        if self.format == Format::Txt {
            let line = self.price_line(p);
            return self.write(&format!("{line}\n"), true);
        }
        let fields = match serde_json::to_value(p)? {
            serde_json::Value::Object(m) => m,
            _ => Default::default(),
        };
        self.structured(Row { fields, price_text: Some(p.text.to_string()) })
    }

    /// Any other event (`disagree`, `timeout`): written in the structured formats, not in txt
    /// (where it is already reported on stderr).
    pub fn emit_event(&mut self, fields: serde_json::Map<String, serde_json::Value>) -> Result<()> {
        if self.format == Format::Txt {
            return Ok(());
        }
        self.structured(Row { fields, price_text: None })
    }

    fn structured(&mut self, row: Row) -> Result<()> {
        let chunk = if self.format == Format::Csv { format::csv_row_for(&row, &self.csv_cols) } else { format::render(self.format, &row) };
        if self.format == Format::Json {
            let sep = if self.stdout_items == 0 { "" } else { ",\n" };
            self.stdout_items += 1;
            self.write_stdout(&format!("{sep}{chunk}"));
            return self.json_file_item(&chunk);
        }
        self.write(&chunk, true)
    }

    /// json -o file: write the item over the closing bracket, then close the array again, so the
    /// file is a valid array after every item.
    fn json_file_item(&mut self, item: &str) -> Result<()> {
        let (Some(f), Some((end, has))) = (self.file.as_mut(), self.json_file.as_mut()) else { return Ok(()) };
        let text = format!("{}{item}", if *has { ",\n" } else { "\n" });
        f.seek(SeekFrom::Start(*end))?;
        f.write_all(text.as_bytes())?;
        *end += text.len() as u64;
        *has = true;
        f.write_all(b"\n]\n")?;
        f.set_len(*end + 3)?;
        f.flush()?;
        Ok(())
    }

    fn write_stdout(&mut self, text: &str) {
        let mut so = std::io::stdout().lock();
        // A closed pipe (e.g. `| head -1`) ends the program quietly; the file page is still closed.
        if so.write_all(text.as_bytes()).and_then(|_| so.flush()).is_err() {
            drop(so);
            self.close_file();
            std::process::exit(0);
        }
    }

    /// Write `text` to stdout and the file (`to_file` false: stdout only).
    fn write(&mut self, text: &str, to_file: bool) -> Result<()> {
        self.write_stdout(text);
        if to_file {
            if let Some(f) = &mut self.file {
                f.write_all(text.as_bytes())?;
                f.flush()?;
            }
        }
        Ok(())
    }

    fn close_file(&mut self) {
        if !self.finished {
            self.finished = true;
            let f = format::footer(self.format);
            if let (false, Some(file)) = (f.is_empty(), &mut self.file) {
                let _ = file.write_all(f.as_bytes());
                let _ = file.flush();
            }
        }
    }

    /// End of the run: an html page gets its closing tags (stdout and file). Safe to call twice.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        let f = match self.format {
            // the -o file is closed after every item already
            Format::Json if self.stdout_items == 0 => "]\n".to_string(),
            Format::Json => "\n]\n".to_string(),
            f => format::footer(f),
        };
        if !f.is_empty() {
            let mut so = std::io::stdout().lock();
            let _ = so.write_all(f.as_bytes()).and_then(|_| so.flush());
        }
        self.close_file();
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An `-o` yaml file in the old form (one `---` document per event, before 0.0.7) is turned into
/// one sequence before more items are appended; the old file is kept as FILE.bak.
fn convert_old_yaml(p: &Path) -> Result<()> {
    let Ok(text) = std::fs::read_to_string(p) else { return Ok(()) };
    let Some(seq) = format::yaml_docs_to_sequence(&text) else { return Ok(()) };
    let bak = std::path::PathBuf::from(format!("{}.bak", p.display()));
    std::fs::copy(p, &bak).with_context(|| format!("back up {}", p.display()))?;
    let tmp = std::path::PathBuf::from(format!("{}.tmp", p.display()));
    std::fs::write(&tmp, seq).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, p).with_context(|| format!("replace {}", p.display()))?;
    eprintln!("mtgcat: warning: {} had YAML documents (---, from mtgcat before 0.0.7); converted it to one list (old file: {})", p.display(), bak.display());
    Ok(())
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
        let r = Record { event: "corrected", id: &id, previous: Some("Frog"), score: 0.9, ocr_conf: 80.0, votes: 5, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 2, track: None, bbox: None, source: None, ts: 1.0 };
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
        let mut r = Record { event: "card", id: &id, previous: None, score: 0.9, ocr_conf: 0.0, votes: 2, reader: "image", method: "image", inliers: Some(150), runner_up: Some(12), set: None, scryfall_uri: None, orient: "upright", session: 1, track: None, bbox: None, source: None, ts: 1.0 };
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
        let mut r = Record { event: "card", id: &id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, track: None, bbox: None, source: None, ts: 1.0 };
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
        let rec = |i| Record { event: "card", id: i, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, track: None, bbox: None, source: None, ts: 1.0 };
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
        let mut o = Output::new(Format::Txt, Some(&p)).unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let r = Record { event: "card", id: &id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: None, orient: "upright", session: 1, track: None, bbox: None, source: None, ts: 1.0 };
        o.emit(&r).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "Old\nFog\n");
    }

    fn sample<'a>(id: &'a CardIdentity) -> Record<'a> {
        Record { event: "card", id, previous: None, score: 1.0, ocr_conf: 90.0, votes: 3, reader: "tesseract", method: "text", inliers: None, runner_up: None, set: None, scryfall_uri: Some("https://scryfall.com/card/m10/1/fog".into()), orient: "upright", session: 1, track: None, bbox: None, source: None, ts: 1796849137.834 }
    }

    #[test]
    fn html_file_is_a_complete_page_and_rewritten() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cards.html");
        std::fs::write(&p, "old content").unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let mut o = Output::new(Format::Html, Some(&p)).unwrap();
        o.emit(&sample(&id)).unwrap();
        // before the end the page is open
        let mid = std::fs::read_to_string(&p).unwrap();
        assert!(mid.starts_with("<!DOCTYPE html>") && !mid.contains("</html>") && mid.contains(">Fog</a>"), "{mid}");
        o.finish();
        o.finish();
        let page = std::fs::read_to_string(&p).unwrap();
        assert!(page.ends_with("</tbody>\n</table>\n</body>\n</html>\n") && !page.contains("old content"), "{page}");
        assert_eq!(page.matches("</html>").count(), 1, "finish is idempotent");
    }

    #[test]
    fn html_page_is_closed_when_the_output_is_dropped() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.html");
        {
            let _o = Output::new(Format::Html, Some(&p)).unwrap();
        }
        assert!(std::fs::read_to_string(&p).unwrap().ends_with("</html>\n"));
    }

    #[test]
    fn csv_file_gets_one_header_and_appends() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.csv");
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        for _ in 0..2 {
            let mut o = Output::new(Format::Csv, Some(&p)).unwrap();
            o.emit(&sample(&id)).unwrap();
            o.finish();
        }
        let t = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 3, "{t}");
        assert!(lines[0].starts_with("time,event,session,name"));
        assert!(lines[1].starts_with("2026-12-09T20:45:37.834Z,card,1,Fog,") && lines[1] == lines[2]);
    }

    fn json_array(p: &Path) -> Vec<serde_json::Value> {
        let t = std::fs::read_to_string(p).unwrap();
        match serde_json::from_str::<serde_json::Value>(&t) {
            Ok(serde_json::Value::Array(a)) => a,
            other => panic!("not a JSON array ({other:?}):\n{t}"),
        }
    }

    fn yaml_list(p: &Path) -> Vec<yaml_rust2::Yaml> {
        let t = std::fs::read_to_string(p).unwrap();
        let docs = yaml_rust2::YamlLoader::load_from_str(&t).unwrap_or_else(|e| panic!("invalid YAML ({e}):\n{t}"));
        assert!(docs.len() <= 1, "one document only:\n{t}");
        docs.first().map(|d| d.as_vec().unwrap_or_else(|| panic!("not a list:\n{t}")).clone()).unwrap_or_default()
    }

    #[test]
    fn json_and_yaml_files_stay_valid_after_every_item_and_across_runs() {
        let d = tempfile::tempdir().unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let (y, j) = (d.path().join("c.yaml"), d.path().join("c.json"));
        let mut n = 0;
        for _run in 0..3 {
            let mut oy = Output::new(Format::Yaml, Some(&y)).unwrap();
            let mut oj = Output::new(Format::Json, Some(&j)).unwrap();
            assert_eq!(json_array(&j).len(), n, "valid before the first item of a run");
            for _ in 0..2 {
                oy.emit(&sample(&id)).unwrap();
                oj.emit(&sample(&id)).unwrap();
                let mut m = serde_json::Map::new();
                m.insert("event".into(), "timeout".into());
                oj.emit_event(m.clone()).unwrap();
                oy.emit_event(m).unwrap();
                n += 2;
                assert_eq!(json_array(&j).len(), n);
                assert_eq!(yaml_list(&y).len(), n);
            }
            oy.finish();
            oj.finish();
        }
        let a = json_array(&j);
        assert_eq!(a[0]["scryfall_uri"], "https://scryfall.com/card/m10/1/fog");
        assert_eq!(a[1]["event"], "timeout");
        let yl = yaml_list(&y);
        assert_eq!(yl[0]["name"].as_str(), Some("Fog"));
        assert_eq!(yl[5]["event"].as_str(), Some("timeout"));
        let yt = std::fs::read_to_string(&y).unwrap();
        assert!(!yt.contains("---") && yt.starts_with("- event: card\n  name: Fog\n"), "{yt}");
        let jt = std::fs::read_to_string(&j).unwrap();
        assert!(jt.starts_with("[\n{\"event\":\"card\"") && jt.ends_with("}\n]\n") && jt.contains("},\n{"), "{jt}");
    }

    #[test]
    fn a_killed_run_leaves_valid_files() {
        let d = tempfile::tempdir().unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let (y, j) = (d.path().join("c.yaml"), d.path().join("c.json"));
        for _ in 0..2 {
            let mut oy = Output::new(Format::Yaml, Some(&y)).unwrap();
            let mut oj = Output::new(Format::Json, Some(&j)).unwrap();
            oy.emit(&sample(&id)).unwrap();
            oj.emit(&sample(&id)).unwrap();
            // killed: no finish, no drop
            std::mem::forget(oy);
            std::mem::forget(oj);
        }
        assert_eq!(json_array(&j).len(), 2);
        assert_eq!(yaml_list(&y).len(), 2);
    }

    #[test]
    fn empty_and_hand_edited_existing_files() {
        let d = tempfile::tempdir().unwrap();
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        for (name, before) in [("empty.json", ""), ("blank.json", " \n\n"), ("arr.json", "[]"), ("pretty.json", "[\n  {\"event\": \"card\", \"name\": \"Opt\"}\n]  \n\n")] {
            let p = d.path().join(name);
            std::fs::write(&p, before).unwrap();
            let mut o = Output::new(Format::Json, Some(&p)).unwrap();
            o.emit(&sample(&id)).unwrap();
            o.finish();
            let a = json_array(&p);
            assert_eq!(a.len(), if name == "pretty.json" { 2 } else { 1 }, "{name}");
            assert_eq!(a.last().unwrap()["name"], "Fog");
        }
        // a run with no events still leaves a valid (empty) array
        let p = d.path().join("none.json");
        drop(Output::new(Format::Json, Some(&p)).unwrap());
        assert!(json_array(&p).is_empty());
        for (name, before) in [("empty.yaml", ""), ("nonl.yaml", "- event: card\n  name: Opt")] {
            let p = d.path().join(name);
            std::fs::write(&p, before).unwrap();
            let mut o = Output::new(Format::Yaml, Some(&p)).unwrap();
            o.emit(&sample(&id)).unwrap();
            o.finish();
            assert_eq!(yaml_list(&p).len(), if before.is_empty() { 1 } else { 2 }, "{name}");
        }
    }

    #[test]
    fn json_refuses_a_file_that_is_not_an_array() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.json");
        let old = "{\"event\":\"card\",\"name\":\"Fog\"}\n{\"event\":\"card\",\"name\":\"Opt\"}\n";
        std::fs::write(&p, old).unwrap();
        let e = Output::new(Format::Json, Some(&p)).err().expect("refused");
        assert!(e.to_string().contains("--format jsonl"), "{e}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), old, "file untouched");
        // jsonl appends lines to it, as json did before
        let id = CardIdentity { name: "Fog".into(), oracle_id: "x".into(), face: None, set: None };
        let mut o = Output::new(Format::Jsonl, Some(&p)).unwrap();
        o.emit(&sample(&id)).unwrap();
        o.finish();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t.lines().count(), 3);
        assert!(t.lines().all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok()));
    }

    #[test]
    fn old_yaml_documents_are_converted_then_appended() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.yaml");
        let old = "---\nevent: card\nname: Fog\n---\nevent: price\nname: Fog\nprices:\n- set: m10\n  usd: 0.1\n";
        std::fs::write(&p, old).unwrap();
        let id = CardIdentity { name: "Opt".into(), oracle_id: "x".into(), face: None, set: None };
        let mut o = Output::new(Format::Yaml, Some(&p)).unwrap();
        o.emit(&sample(&id)).unwrap();
        o.finish();
        let l = yaml_list(&p);
        assert_eq!(l.len(), 3);
        assert_eq!(l[1]["prices"][0]["set"].as_str(), Some("m10"));
        assert_eq!(l[2]["name"].as_str(), Some("Opt"));
        assert_eq!(std::fs::read_to_string(d.path().join("old.yaml.bak")).unwrap(), old);
    }

    #[test]
    fn structured_formats_carry_price_and_other_events() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.csv");
        let mut o = Output::new(Format::Csv, Some(&p)).unwrap();
        let mut f = serde_json::Map::new();
        f.insert("scope".into(), "print".into());
        f.insert("usd".into(), 1.23.into());
        o.emit_price(&PriceEvent { event: "price", session: 1, name: "Fog", oracle_id: "x", scryfall_uri: None, fields: f, source: None, ts: 2.0, text: "$1.23" }).unwrap();
        let mut m = serde_json::Map::new();
        m.insert("event".into(), "timeout".into());
        m.insert("frames".into(), 10.into());
        o.emit_event(m).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains(",price,1,Fog,") && t.contains(",print,1.23,"), "{t}");
        assert!(t.contains("frames=10"), "{t}");
        let mut txt = Output::plain(false);
        assert!(txt.emit_event(serde_json::Map::new()).is_ok(), "txt ignores other events");
    }
}
