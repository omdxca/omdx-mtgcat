// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Open and save mtgcat YAML lists (`- event:` items). Writing matches the
//! quoting rules of mtgcat's own YAML writer so a round-trip stays readable
//! by the same tools (`yq`, PyYAML).

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::events::{yaml_to_json, CardRow};

/// Load cards from an mtgcat YAML file (list or older `---` documents).
pub fn load_yaml(path: &Path) -> Result<Vec<CardRow>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    parse_yaml_text(&text)
}

pub fn parse_yaml_text(text: &str) -> Result<Vec<CardRow>> {
    let docs = yaml_rust2::YamlLoader::load_from_str(text).context("parse YAML")?;
    let mut cards = Vec::new();
    for doc in docs {
        match doc {
            yaml_rust2::Yaml::Array(items) => {
                for item in items {
                    if let Some(row) = CardRow::from_value(yaml_to_json(&item)) {
                        if row.event == "card" || row.event == "corrected" {
                            crate::events::apply_event(&mut cards, row);
                        } else if row.event == "price" {
                            crate::events::apply_event(&mut cards, row);
                        }
                    }
                }
            }
            other => {
                if let Some(row) = CardRow::from_value(yaml_to_json(&other)) {
                    crate::events::apply_event(&mut cards, row);
                }
            }
        }
    }
    Ok(cards)
}

/// Write the live list as one YAML sequence, the same shape as `mtgcat --format yaml`.
pub fn save_yaml(path: &Path, cards: &[CardRow]) -> Result<()> {
    let mut out = String::new();
    for card in cards {
        let mut fields = card.raw.clone();
        if let Some(obj) = fields.as_object_mut() {
            obj.insert("event".into(), Value::String(if card.event == "corrected" { "corrected".into() } else { "card".into() }));
            obj.insert("name".into(), Value::String(card.name.clone()));
            if let Some(set) = &card.set {
                obj.insert("set".into(), Value::String(set.clone()));
            }
            if let Some(n) = &card.collector_number {
                obj.insert("collector_number".into(), Value::String(n.clone()));
            }
            if let Some(c) = &card.set_confidence {
                obj.insert("set_confidence".into(), Value::String(c.clone()));
                obj.insert("set_exact".into(), Value::Bool(c == "exact"));
            }
        }
        yaml_write_item(&fields, &mut out);
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).ok();
        }
    }
    fs::write(path, out).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn yaml_plain_ok(s: &str) -> bool {
    let mut ch = s.chars();
    let Some(first) = ch.next() else { return false };
    if !first.is_ascii_alphabetic()
        || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | '-'))
        || s.ends_with(' ')
        || s.contains("  ")
    {
        return false;
    }
    !matches!(s.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n")
}

fn yaml_scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if yaml_plain_ok(s) => s.clone(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        _ => unreachable!("containers are handled by yaml_write"),
    }
}

fn yaml_write(v: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let key = yaml_scalar(&Value::String(k.clone()));
                match val {
                    Value::Object(o) if !o.is_empty() => {
                        out.push_str(&format!("{pad}{key}:\n"));
                        yaml_write(val, indent + 2, out);
                    }
                    Value::Array(a) if !a.is_empty() => {
                        out.push_str(&format!("{pad}{key}:\n"));
                        yaml_write(val, indent, out);
                    }
                    Value::Object(_) => out.push_str(&format!("{pad}{key}: {{}}\n")),
                    Value::Array(_) => out.push_str(&format!("{pad}{key}: []\n")),
                    s => out.push_str(&format!("{pad}{key}: {}\n", yaml_scalar(s))),
                }
            }
        }
        Value::Array(a) => {
            for item in a {
                match item {
                    Value::Object(o) if !o.is_empty() => {
                        let mut inner = String::new();
                        yaml_write(item, indent + 2, &mut inner);
                        out.push_str(&format!("{pad}- {}", &inner[indent + 2..]));
                    }
                    Value::Object(_) => out.push_str(&format!("{pad}- {{}}\n")),
                    Value::Array(_) => out.push_str(&format!("{pad}- {}\n", serde_json::to_string(item).unwrap_or_default())),
                    s => out.push_str(&format!("{pad}- {}\n", yaml_scalar(s))),
                }
            }
        }
        s => out.push_str(&format!("{pad}{}\n", yaml_scalar(s))),
    }
}

fn yaml_write_item(fields: &Value, out: &mut String) {
    yaml_write(&Value::Array(vec![fields.clone()]), 0, out);
}

/// Incremental YAML stdout: complete `- event:` items as they arrive.
#[derive(Default)]
pub struct YamlStream {
    buf: String,
}

impl YamlStream {
    pub fn push(&mut self, chunk: &str) -> Vec<CardRow> {
        self.buf.push_str(chunk);
        let mut rows = Vec::new();
        loop {
            let mut starts = Vec::new();
            if self.buf.starts_with("- event:") {
                starts.push(0);
            }
            for (i, _) in self.buf.match_indices("\n- event:") {
                starts.push(i + 1);
            }
            starts.sort_unstable();
            starts.dedup();
            if starts.len() < 2 {
                break;
            }
            let item = self.buf[starts[0]..starts[1]].to_string();
            self.buf = self.buf[starts[1]..].to_string();
            if let Ok(cards) = parse_yaml_text(&item) {
                rows.extend(cards);
            }
        }
        rows
    }

    pub fn finish(&mut self) -> Vec<CardRow> {
        let rest = std::mem::take(&mut self.buf);
        parse_yaml_text(&rest).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::parse_jsonl_line;

    #[test]
    fn round_trip_sample_yaml() {
        let sample = r#"- event: card
  name: Fog
  oracle_id: "abc"
  set: m10
  collector_number: "1"
  set_exact: true
  set_confidence: exact
  price:
    scope: print
    usd: 0.25
  ts: 1.0
"#;
        let cards = parse_yaml_text(sample).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name, "Fog");
        assert_eq!(cards[0].usd, Some(0.25));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cards.yaml");
        save_yaml(&path, &cards).unwrap();
        let again = load_yaml(&path).unwrap();
        assert_eq!(again[0].name, "Fog");
        assert_eq!(again[0].collector_number.as_deref(), Some("1"));
    }

    #[test]
    fn yaml_stream_emits_complete_items() {
        let mut s = YamlStream::default();
        assert!(s.push("- event: card\n  name: Fog\n").is_empty());
        let rows = s.push("- event: card\n  name: Shock\n");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Fog");
        let last = s.finish();
        assert_eq!(last[0].name, "Shock");
    }

    #[test]
    fn save_quotes_collector_numbers() {
        let row = parse_jsonl_line(r#"{"event":"card","name":"Fog","collector_number":"71","set":"mh3"}"#).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.yaml");
        save_yaml(&path, &[row]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("collector_number: \"71\""), "{text}");
    }
}
