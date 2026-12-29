// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Parse mtgcat JSONL / YAML events into the live card list.

use serde_json::{Map, Value};

/// One scanned card as the GUI shows it.
#[derive(Clone, Debug, Default)]
pub struct CardRow {
    pub event: String,
    pub name: String,
    pub previous: Option<String>,
    pub set: Option<String>,
    pub collector_number: Option<String>,
    pub set_confidence: Option<String>,
    pub set_candidates: Vec<String>,
    pub session: Option<u64>,
    pub price_text: String,
    pub usd: Option<f64>,
    pub raw: Value,
}

impl CardRow {
    pub fn from_value(v: Value) -> Option<Self> {
        let event = v.get("event")?.as_str()?.to_string();
        if event != "card" && event != "corrected" && event != "price" {
            return None;
        }
        let name = v
            .get("name")
            .and_then(|x| x.as_str())
            .or_else(|| v.get("card").and_then(|x| x.as_str()))
            .unwrap_or("")
            .to_string();
        let mut row = CardRow {
            event: event.clone(),
            name,
            previous: v.get("previous").and_then(|x| x.as_str()).map(str::to_string),
            set: v.get("set").and_then(|x| x.as_str()).map(str::to_string),
            collector_number: v.get("collector_number").and_then(json_str),
            set_confidence: v.get("set_confidence").and_then(|x| x.as_str()).map(str::to_string),
            set_candidates: v
                .get("set_candidates")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            session: v.get("session").and_then(|x| x.as_u64()),
            raw: v.clone(),
            ..Default::default()
        };
        if let Some(price) = v.get("price") {
            row.apply_price(price);
        } else if event == "price" {
            row.apply_price(&v);
        }
        Some(row)
    }

    fn apply_price(&mut self, price: &Value) {
        self.usd = price_usd(price);
        self.price_text = price_label(price);
    }

    pub fn is_ambiguous(&self) -> bool {
        self.set_confidence.as_deref() == Some("ambiguous") && self.set_candidates.len() > 1
    }

    pub fn set_label(&self) -> String {
        match (&self.set, &self.collector_number) {
            (Some(s), Some(n)) => {
                let mark = match self.set_confidence.as_deref() {
                    Some("ambiguous") => " ?",
                    Some("unknown") => "?",
                    _ => "",
                };
                format!("{s} #{n}{mark}")
            }
            _ => String::new(),
        }
    }
}

fn json_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// USD used for the running total: printing `usd`, else the low end of a spread.
pub fn price_usd(price: &Value) -> Option<f64> {
    if let Some(n) = price.get("usd").and_then(as_f64) {
        return Some(n);
    }
    price.get("usd_min").and_then(as_f64)
}

pub fn price_label(price: &Value) -> String {
    if let Some(usd) = price.get("usd").and_then(as_f64) {
        let mut s = format!("${usd:.2}");
        if let Some(foil) = price.get("usd_foil").and_then(as_f64) {
            s.push_str(&format!(" (foil ${foil:.2})"));
        }
        return s;
    }
    match (price.get("usd_min").and_then(as_f64), price.get("usd_max").and_then(as_f64)) {
        (Some(a), Some(b)) => format!("${a:.2}–${b:.2}"),
        (Some(a), None) => format!("${a:.2}"),
        _ => String::new(),
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Parse one JSONL line from `mtgcat --format jsonl`.
pub fn parse_jsonl_line(line: &str) -> Option<CardRow> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    CardRow::from_value(v)
}

/// Apply a parsed event to the live list (corrections replace, prices fold in).
pub fn apply_event(cards: &mut Vec<CardRow>, row: CardRow) {
    if row.event == "price" {
        if let Some(existing) = cards.iter_mut().rev().find(|c| {
            c.name == row.name && (row.session.is_none() || c.session == row.session)
        }) {
            existing.usd = row.usd.or(existing.usd);
            if !row.price_text.is_empty() {
                existing.price_text = row.price_text;
            }
            if let (Some(obj), Some(price)) = (existing.raw.as_object_mut(), row.raw.get("price").cloned().or(Some(row.raw.clone()))) {
                obj.insert("price".into(), price);
            }
        }
        return;
    }
    if row.event == "corrected" {
        if let Some(existing) = cards.iter_mut().rev().find(|c| c.session == row.session) {
            *existing = row;
            return;
        }
    }
    cards.push(row);
}

/// Running total of known USD prices.
pub fn running_total(cards: &[CardRow]) -> f64 {
    cards.iter().filter_map(|c| c.usd).sum()
}

/// `"mh3 #71"` -> (`mh3`, `71`).
pub fn parse_candidate(s: &str) -> Option<(String, String)> {
    let s = s.trim();
    let (set, num) = s.split_once(" #")?;
    let set = set.trim();
    let num = num.trim();
    if set.is_empty() || num.is_empty() {
        return None;
    }
    Some((set.to_string(), num.to_string()))
}

/// Resolve an ambiguous set on a card event (same fields mtgcat writes for an exact set).
pub fn resolve_set(row: &mut CardRow, candidate: &str) -> bool {
    let Some((set, num)) = parse_candidate(candidate) else {
        return false;
    };
    row.set = Some(set.clone());
    row.collector_number = Some(num.clone());
    row.set_confidence = Some("exact".into());
    if let Some(obj) = row.raw.as_object_mut() {
        obj.insert("set".into(), Value::String(set.clone()));
        obj.insert("collector_number".into(), Value::String(num.clone()));
        obj.insert("set_exact".into(), Value::Bool(true));
        obj.insert("set_confidence".into(), Value::String("exact".into()));
        obj.insert("set_resolved_by".into(), Value::String("user".into()));
        let name = row.name.clone();
        obj.insert(
            "scryfall".into(),
            Value::String(format!("!\"{}\" s:{set} cn:\"{num}\"", name.replace('"', "\\\""))),
        );
        obj.insert(
            "scryfall_url".into(),
            Value::String(format!("https://scryfall.com/card/{set}/{num}")),
        );
    }
    true
}

/// Convert a YAML mapping to JSON so the same card parser can read opened files.
pub fn yaml_to_json(y: &yaml_rust2::Yaml) -> Value {
    match y {
        yaml_rust2::Yaml::Real(s) | yaml_rust2::Yaml::String(s) => {
            if let Ok(n) = s.parse::<i64>() {
                if !s.contains('.') {
                    return Value::from(n);
                }
            }
            if let Ok(n) = s.parse::<f64>() {
                if s.contains('.') {
                    return Value::from(n);
                }
            }
            Value::String(s.clone())
        }
        yaml_rust2::Yaml::Integer(n) => Value::from(*n),
        yaml_rust2::Yaml::Boolean(b) => Value::Bool(*b),
        yaml_rust2::Yaml::Null | yaml_rust2::Yaml::BadValue => Value::Null,
        yaml_rust2::Yaml::Array(a) => Value::Array(a.iter().map(yaml_to_json).collect()),
        yaml_rust2::Yaml::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let key = match k {
                    yaml_rust2::Yaml::String(s) => s.clone(),
                    other => format!("{other:?}"),
                };
                m.insert(key, yaml_to_json(v));
            }
            Value::Object(m)
        }
        yaml_rust2::Yaml::Alias(_) => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jsonl_card_with_folded_price() {
        let line = r#"{"event":"card","name":"Fog","session":1,"set":"m10","collector_number":"1","set_confidence":"exact","price":{"scope":"print","usd":0.25,"usd_foil":0.40}}"#;
        let row = parse_jsonl_line(line).unwrap();
        assert_eq!(row.name, "Fog");
        assert_eq!(row.usd, Some(0.25));
        assert!(row.price_text.contains("$0.25"));
        assert!(!row.is_ambiguous());
    }

    #[test]
    fn spread_price_uses_usd_min_for_the_total() {
        let price = json!({"scope":"all_prints","usd_min":1.85,"usd_max":4.77});
        assert_eq!(price_usd(&price), Some(1.85));
        assert_eq!(price_label(&price), "$1.85–$4.77");
    }

    #[test]
    fn correction_replaces_the_session_row() {
        let mut cards = Vec::new();
        apply_event(&mut cards, parse_jsonl_line(r#"{"event":"card","name":"Fog","session":2}"#).unwrap());
        apply_event(
            &mut cards,
            parse_jsonl_line(r#"{"event":"corrected","name":"Doom Blade","previous":"Fog","session":2}"#).unwrap(),
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name, "Doom Blade");
    }

    #[test]
    fn resolve_ambiguous_candidate() {
        let mut row = parse_jsonl_line(
            r#"{"event":"card","name":"Strix Serenade","set":"mh3","collector_number":"71","set_confidence":"ambiguous","set_candidates":["mh3 #71","sld #5"]}"#,
        )
        .unwrap();
        assert!(row.is_ambiguous());
        assert!(resolve_set(&mut row, "sld #5"));
        assert_eq!(row.set.as_deref(), Some("sld"));
        assert_eq!(row.collector_number.as_deref(), Some("5"));
        assert_eq!(row.set_confidence.as_deref(), Some("exact"));
        assert!(!row.is_ambiguous());
    }

    #[test]
    fn parse_candidate_keeps_special_numbers() {
        assert_eq!(parse_candidate("plst #MH3-71"), Some(("plst".into(), "MH3-71".into())));
        assert_eq!(parse_candidate("nph #1"), Some(("nph".into(), "1".into())));
        assert!(parse_candidate("nope").is_none());
    }
}
