// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Output formats (`--format txt|json|jsonl|yaml|html|csv`).
//!
//! Every event (card, corrected, price, disagree, timeout) is first a JSON object (an insertion
//! ordered map); the writers here turn it into one chunk of output:
//!
//! - json: one JSON array; each event is one compact object in it (the array is opened and closed
//!   by `output.rs`, which keeps an `-o` file a valid array after every event);
//! - jsonl: one compact object per line (what `json` was before 0.0.7);
//! - yaml: one top-level sequence; each event is one `- event: ...` item, so appending more items
//!   keeps a file valid;
//! - csv: one row per event under a header with fixed columns (RFC 4180 quoting);
//! - html: one `<tr>` per event inside a page whose header is written first and whose end is
//!   written by [`footer`] when the run ends cleanly.
//!
//! txt is handled by `output.rs` (it needs the card, not just a map).

use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Txt,
    Json,
    Jsonl,
    Yaml,
    Html,
    Csv,
}

impl Format {
    pub const NAMES: &'static str = "txt, json, jsonl, yaml, html or csv";

    pub fn parse(s: &str) -> Option<Format> {
        Some(match s.to_ascii_lowercase().as_str() {
            "txt" | "text" => Format::Txt,
            "json" => Format::Json,
            "jsonl" | "ndjson" => Format::Jsonl,
            "yaml" | "yml" => Format::Yaml,
            "html" => Format::Html,
            "csv" => Format::Csv,
            _ => return None,
        })
    }
}

/// One event for the structured writers.
pub struct Row {
    pub fields: Map<String, Value>,
    /// Text of a price answer (`$1.23 (foil $4.56)`), for the HTML price cell.
    pub price_text: Option<String>,
}

/// CSV columns, in order. Fields that are not listed here land in `detail` (as `key=value`).
pub const CSV_COLUMNS: &[&str] = &[
    "time",
    "event",
    "session",
    "name",
    "previous",
    "set",
    "collector_number",
    "set_confidence",
    "set_candidates",
    "scryfall_uri",
    "scryfall",
    "scryfall_url",
    "method",
    "reader",
    "score",
    "ocr_conf",
    "votes",
    "inliers",
    "runner_up",
    "scope",
    "usd",
    "usd_foil",
    "usd_etched",
    "eur",
    "eur_foil",
    "tix",
    "usd_min",
    "usd_max",
    "usd_foil_min",
    "usd_foil_max",
    "print_count",
    "priced_count",
    "orient",
    "source",
    "oracle_id",
    "image",
    "ts",
    "detail",
];

/// `--max-card-count K>=2` adds these after `session`.
pub const CSV_MULTI_COLUMNS: &[&str] = &["track", "bbox"];

/// The CSV columns: the default ones, with `track` and `bbox` after `session` for
/// --max-card-count K>=2.
pub fn csv_columns(multi: bool) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for c in CSV_COLUMNS {
        v.push(c.to_string());
        if multi && *c == "session" {
            v.extend(CSV_MULTI_COLUMNS.iter().map(|s| s.to_string()));
        }
    }
    v
}

/// Fields that have a column of their own (or are deliberately left out of `detail`).
fn is_listed(k: &str, cols: &[String]) -> bool {
    cols.iter().any(|c| c == k) || matches!(k, "prices" | "set_exact" | "eur_min" | "eur_max" | "eur_foil_min" | "eur_foil_max" | "tix_min" | "tix_max" | "usd_etched_min" | "usd_etched_max")
}

// ---------------------------------------------------------------------------------------------
// Time

/// `2026-12-09T20:55:01.234Z` for Unix seconds.
pub fn iso8601(ts: f64) -> String {
    let ms = (ts * 1000.0).round() as i64;
    let (secs, ms) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, sod) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z", sod / 3600, sod % 3600 / 60, sod % 60)
}

fn time_of(f: &Map<String, Value>) -> String {
    f.get("ts").and_then(Value::as_f64).map(iso8601).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// CSV

/// RFC 4180: quote a field that holds a comma, quote, CR/LF or edge whitespace; double the quotes.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(scalar).collect::<Vec<_>>().join("|"),
        other => other.to_string(),
    }
}

pub fn csv_header() -> String {
    csv_header_for(&csv_columns(false))
}

pub fn csv_header_for(cols: &[String]) -> String {
    format!("{}\n", cols.join(","))
}

#[cfg(test)]
pub fn csv_row(r: &Row) -> String {
    csv_row_for(r, &csv_columns(false))
}

/// The bounding box as `x0 y0 x1 y1`.
fn bbox_text(v: &Value) -> String {
    v.as_array().map(|a| a.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

pub fn csv_row_for(r: &Row, cols: &[String]) -> String {
    let f = &r.fields;
    let detail = f
        .iter()
        .filter(|(k, v)| !is_listed(k, cols) && ((!v.is_object() && !v.is_array()) || *k == "bbox"))
        .map(|(k, v)| format!("{k}={}", if k == "bbox" { bbox_text(v) } else { scalar(v) }))
        .collect::<Vec<_>>()
        .join("; ");
    let cells: Vec<String> = cols
        .iter()
        .map(|c| match c.as_str() {
            "time" => csv_field(&time_of(f)),
            "detail" => csv_field(&detail),
            "bbox" => csv_field(&f.get("bbox").map(bbox_text).unwrap_or_default()),
            k => f.get(k).map(|v| csv_field(&scalar(v))).unwrap_or_default(),
        })
        .collect();
    format!("{}\n", cells.join(","))
}

// ---------------------------------------------------------------------------------------------
// YAML

fn yaml_plain_ok(s: &str) -> bool {
    let mut ch = s.chars();
    let Some(first) = ch.next() else { return false };
    if !first.is_ascii_alphabetic() || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | '-')) || s.ends_with(' ') || s.contains("  ") {
        return false;
    }
    !matches!(s.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n")
}

pub fn yaml_scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if yaml_plain_ok(s) => s.clone(),
        // JSON strings are valid YAML double-quoted scalars.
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
                        // "- " replaces the first two columns of the first line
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

/// One item of the top-level YAML sequence: `- event: card` and the other keys indented by two.
pub fn yaml_item(r: &Row) -> String {
    let mut s = String::new();
    yaml_write(&Value::Array(vec![Value::Object(r.fields.clone())]), 0, &mut s);
    s
}

/// Old (before 0.0.7) multi-document YAML (`---` before every event) as one sequence: each
/// document's lines are indented by two and its first line starts with `- `. None when the text
/// has no `---` documents.
pub fn yaml_docs_to_sequence(text: &str) -> Option<String> {
    if !text.lines().any(|l| l.trim_end() == "---") {
        return None;
    }
    let mut out = String::new();
    let mut first = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim_end() == "---" {
            first = true;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if first {
            out.push_str("- ");
            first = false;
        } else {
            out.push_str("  ");
        }
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// HTML

pub fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

pub const HTML_COLUMNS: &[&str] = &["Time", "Event", "Card", "Set", "No.", "Price", "Method", "Confidence", "Image"];

pub fn html_header() -> String {
    let th: String = HTML_COLUMNS.iter().map(|c| format!("<th>{c}</th>")).collect();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>mtgcat</title>\n<style>\nbody{{font-family:sans-serif;margin:1.5em}}\ntable{{border-collapse:collapse}}\nth,td{{border:1px solid #ccc;padding:.25em .6em;text-align:left}}\nth{{background:#eee}}\ntr.corrected td,tr.price td{{color:#555}}\ntr.disagree td,tr.timeout td{{color:#a00}}\n</style>\n</head>\n<body>\n<h1>mtgcat</h1>\n<table>\n<thead><tr>{th}</tr></thead>\n<tbody>\n"
    )
}

pub fn html_footer() -> String {
    "</tbody>\n</table>\n</body>\n</html>\n".to_string()
}

fn cell(s: &str) -> String {
    format!("<td>{}</td>", html_escape(s))
}

pub fn html_row(r: &Row) -> String {
    let f = &r.fields;
    let get = |k: &str| f.get(k).map(scalar).unwrap_or_default();
    let event = get("event");
    let name = get("name");
    let uri = get("scryfall_uri");
    let card = if name.is_empty() {
        String::new()
    } else if uri.starts_with("https://") {
        format!("<td><a href=\"{}\">{}</a></td>", html_escape(&uri), html_escape(&name))
    } else {
        cell(&name)
    };
    let card = if card.is_empty() { "<td></td>".to_string() } else { card };
    // Corrected cards say what they replace; set candidates stay in the title of the set cell.
    let name_cell = match f.get("previous").and_then(Value::as_str) {
        Some(p) => format!("{} <small>(was: {})</small>", card.trim_end_matches("</td>"), html_escape(p)) + "</td>",
        None => card,
    };
    let set = get("set");
    let set_cell = if set.is_empty() {
        "<td></td>".to_string()
    } else {
        let cand = get("set_candidates");
        let title = if cand.is_empty() { String::new() } else { format!(" title=\"or: {}\"", html_escape(&cand.replace('|', ", "))) };
        let unsure = match get("set_confidence").as_str() {
            "unknown" => "?",
            "ambiguous" => " or\u{2026}",
            _ => "",
        };
        // With set info, the set links to the printing's page and shows the Scryfall search on hover.
        let url = get("scryfall_url");
        let query = get("scryfall");
        let title = if query.is_empty() { title } else if title.is_empty() { format!(" title=\"{}\"", html_escape(&query)) } else { format!(" title=\"{} | {}\"", html_escape(&query), &title[8..title.len() - 1]) };
        if url.starts_with("https://") {
            format!("<td{title}><a href=\"{}\">{}{}</a></td>", html_escape(&url), html_escape(&set), unsure)
        } else {
            format!("<td{title}>{}{}</td>", html_escape(&set), unsure)
        }
    };
    let price = r.price_text.clone().unwrap_or_default();
    let conf = match (f.get("score"), f.get("method")) {
        (Some(s), _) => scalar(s),
        _ => String::new(),
    };
    format!(
        "<tr class=\"{}\">{}{}{}{}{}{}{}{}{}</tr>\n",
        html_escape(&event.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>()),
        cell(&time_of(f)),
        cell(&event),
        name_cell,
        set_cell,
        cell(&get("collector_number")),
        cell(&price),
        cell(&get("method")),
        cell(&conf),
        image_cell(&get("image")),
    )
}

/// The saved scan image as a small thumbnail that links to the file (`file://` URL).
fn image_cell(path: &str) -> String {
    if path.is_empty() || !path.starts_with('/') {
        return "<td></td>".to_string();
    }
    // Keep the `/` separators of the path.
    let enc: String = path.split('/').map(crate::link::pct).collect::<Vec<_>>().join("/");
    let url = format!("file://{enc}");
    let url = html_escape(&url);
    format!("<td><a href=\"{url}\"><img src=\"{url}\" alt=\"scan\" height=\"96\" loading=\"lazy\"></a></td>")
}

// ---------------------------------------------------------------------------------------------

pub fn header(f: Format) -> String {
    match f {
        Format::Csv => csv_header(),
        Format::Html => html_header(),
        _ => String::new(),
    }
}

pub fn footer(f: Format) -> String {
    match f {
        Format::Html => html_footer(),
        _ => String::new(),
    }
}

/// One event as output text (always ends with a newline). Not for txt.
pub fn render(f: Format, r: &Row) -> String {
    match f {
        // The array punctuation (`[`, `,`, `]`) is written by the output, not here.
        Format::Json => Value::Object(r.fields.clone()).to_string(),
        Format::Jsonl => format!("{}\n", Value::Object(r.fields.clone())),
        Format::Yaml => yaml_item(r),
        Format::Csv => csv_row_for(r, &csv_columns(false)),
        Format::Html => html_row(r),
        Format::Txt => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(v: Value) -> Row {
        Row { fields: v.as_object().unwrap().clone(), price_text: None }
    }

    fn card() -> Row {
        row(json!({"event":"card","name":"Strix Serenade","oracle_id":"7ca3","score":0.719,"ocr_conf":0.0,"votes":1,"reader":"image","method":"image","inliers":64,"runner_up":18,
            "set":"mh3","collector_number":"71","set_exact":false,"set_confidence":"unknown","scryfall_uri":"https://scryfall.com/card/mh3/71/strix-serenade","orient":"upright","session":1,"source":"a.jpg","ts":1796849137.834}))
    }

    #[test]
    fn iso_time() {
        assert_eq!(iso8601(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1796849137.834), "2026-12-09T20:45:37.834Z");
        assert_eq!(iso8601(951782400.0), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso8601(1709164800.5), "2024-02-29T00:00:00.500Z");
    }

    #[test]
    fn csv_quoting() {
        assert_eq!(csv_field("Fog"), "Fog");
        assert_eq!(csv_field("Ach! Hans, Run!"), "\"Ach! Hans, Run!\"");
        assert_eq!(csv_field("\"Ach! Hans, Run!\""), "\"\"\"Ach! Hans, Run!\"\"\"");
        assert_eq!(csv_field("two\nlines"), "\"two\nlines\"");
        assert_eq!(csv_field(" pad"), "\" pad\"");
        assert_eq!(csv_field(""), "");
    }

    #[test]
    fn csv_rows_match_the_header() {
        let head = csv_header();
        let cols: Vec<&str> = head.trim_end().split(',').collect();
        assert_eq!(cols.len(), CSV_COLUMNS.len());
        assert_eq!(&cols[..3], ["time", "event", "session"]);
        let line = csv_row(&card());
        let cells: Vec<&str> = line.trim_end().split(',').collect();
        assert_eq!(cells.len(), cols.len(), "no stray commas in this row: {line}");
        let at = |c: &str| cells[cols.iter().position(|x| *x == c).unwrap()];
        assert_eq!(at("time"), "2026-12-09T20:45:37.834Z");
        assert_eq!((at("event"), at("name"), at("set"), at("collector_number")), ("card", "Strix Serenade", "mh3", "71"));
        assert_eq!(at("scryfall_uri"), "https://scryfall.com/card/mh3/71/strix-serenade");
        assert_eq!((at("usd"), at("method"), at("inliers"), at("set_confidence")), ("", "image", "64", "unknown"));
        // set_exact is not a column and not in detail; unlisted scalars go to detail
        assert_eq!(at("detail"), "");
    }

    #[test]
    fn csv_multi_columns() {
        let cols = csv_columns(true);
        let i = cols.iter().position(|c| c == "session").unwrap();
        assert_eq!(&cols[i + 1..i + 3], ["track", "bbox"]);
        let r = row(json!({"event":"card","name":"Fog","session":3,"track":2,"bbox":[10,20,300,400],"ts":1.0}));
        let line = csv_row_for(&r, &cols);
        assert!(line.contains(",card,3,2,10 20 300 400,Fog,"), "{line}");
        assert_eq!(line.matches(',').count(), cols.len() - 1);
        // a file with the old header: track and bbox go to detail
        let old = csv_row_for(&r, &csv_columns(false));
        assert!(old.trim_end().ends_with("track=2; bbox=10 20 300 400"), "{old}");
    }

    #[test]
    fn csv_price_row_disagree_and_escaping() {
        let p = row(json!({"event":"price","session":1,"name":"\"Ach! Hans, Run!\"","scope":"all_prints","print_count":23,"priced_count":20,"usd_min":0.25,"usd_max":14.99,"usd_foil_min":0.6,"usd_foil_max":40.0,"prices":[{"set":"x"}],"ts":1.0}));
        let line = csv_row(&p);
        assert!(line.contains("\"\"\"Ach! Hans, Run!\"\"\""), "{line}");
        assert!(line.contains(",all_prints,,,,,,,0.25,14.99,0.6,40.0,23,20,"), "{line}");
        assert!(!line.contains("prices"));
        let d = csv_row(&row(json!({"event":"disagree","session":2,"image":"Fog","text":"Frog","ts":1.0})));
        // `image` of a disagree event (the picture match's name) now has a column of its own
        assert!(d.ends_with(",Fog,1.0,text=Frog\n"), "{d}");
        let c = csv_row(&row(json!({"event":"card","name":"X","set_candidates":["mh3 #71","sld #5"],"ts":1.0})));
        assert!(c.contains("mh3 #71|sld #5"), "{c}");
    }

    #[test]
    fn yaml_items() {
        let d = yaml_item(&card());
        assert!(d.starts_with("- event: card\n  name: Strix Serenade\n"), "{d}");
        assert!(d.contains("  collector_number: \"71\"\n"), "numeric-looking strings are quoted: {d}");
        assert!(d.contains("  set: mh3\n") && d.contains("  set_exact: false\n") && d.contains("  score: 0.719\n"));
        assert!(d.contains("  scryfall_uri: \"https://scryfall.com/card/mh3/71/strix-serenade\"\n"), "{d}");
        assert!(!d.contains("---"));
        let q = yaml_item(&row(json!({"name":"Urza's Tower","previous":"yes","tricky":"a: b","empty":[],"none":null})));
        assert_eq!(q, "- name: \"Urza's Tower\"\n  previous: \"yes\"\n  tricky: \"a: b\"\n  empty: []\n  none: null\n");
        // two items one after the other are one valid sequence
        let two = format!("{d}{q}");
        let docs = yaml_rust2::YamlLoader::load_from_str(&two).unwrap();
        assert_eq!(docs.len(), 1);
        let seq = docs[0].as_vec().unwrap();
        assert_eq!(seq.len(), 2);
        assert_eq!(seq[0]["name"].as_str(), Some("Strix Serenade"));
        assert_eq!(seq[1]["previous"].as_str(), Some("yes"));
    }

    #[test]
    fn old_yaml_documents_become_a_sequence() {
        let old = "---\nevent: card\nname: Fog\n---\nevent: price\nname: Fog\nprices:\n- set: m10\n  usd: 0.1\n";
        let new = yaml_docs_to_sequence(old).unwrap();
        assert_eq!(new, "- event: card\n  name: Fog\n- event: price\n  name: Fog\n  prices:\n  - set: m10\n    usd: 0.1\n");
        let docs = yaml_rust2::YamlLoader::load_from_str(&new).unwrap();
        assert_eq!(docs[0].as_vec().unwrap().len(), 2);
        assert_eq!(docs[0][1]["prices"][0]["usd"].as_f64(), Some(0.1));
        assert!(yaml_docs_to_sequence("- event: card\n  name: Fog\n").is_none());
    }

    #[test]
    fn yaml_nested_prices() {
        let r = row(json!({"event":"price","scope":"all_prints","prices":[{"set":"mh3","collector_number":"71","usd":2.03},{"set":"pmh3","collector_number":"71p","usd_foil":5.78}],"ts":2.5}));
        assert_eq!(
            yaml_item(&r),
            "- event: price\n  scope: all_prints\n  prices:\n  - set: mh3\n    collector_number: \"71\"\n    usd: 2.03\n  - set: pmh3\n    collector_number: \"71p\"\n    usd_foil: 5.78\n  ts: 2.5\n"
        );
        let docs = yaml_rust2::YamlLoader::load_from_str(&yaml_item(&r)).unwrap();
        assert_eq!(docs[0][0]["prices"][1]["collector_number"].as_str(), Some("71p"));
    }

    #[test]
    fn html_page_pieces() {
        let h = html_header();
        assert!(h.starts_with("<!DOCTYPE html>") && h.contains("<meta charset=\"utf-8\">") && h.ends_with("<tbody>\n"));
        assert_eq!(h.matches("<th>").count(), HTML_COLUMNS.len());
        let f = html_footer();
        assert_eq!(f, "</tbody>\n</table>\n</body>\n</html>\n");
        let row = html_row(&card());
        assert!(row.starts_with("<tr class=\"card\">") && row.ends_with("</tr>\n"), "{row}");
        assert!(row.contains("<a href=\"https://scryfall.com/card/mh3/71/strix-serenade\">Strix Serenade</a>"), "{row}");
        assert!(row.contains("<td>mh3?</td>") && row.contains("<td>71</td>") && row.contains("<td>2026-12-09T20:45:37.834Z</td>"), "{row}");
        assert_eq!(row.matches("<td").count(), HTML_COLUMNS.len(), "{row}");
        // whole document is balanced
        let doc = format!("{h}{row}{f}");
        for tag in ["table", "thead", "tbody", "tr", "td", "th", "head", "body", "html"] {
            assert_eq!(doc.matches(&format!("<{tag}>")).count() + doc.matches(&format!("<{tag} ")).count(), doc.matches(&format!("</{tag}>")).count(), "{tag}");
        }
    }

    #[test]
    fn html_escapes_and_only_links_https() {
        let r = html_row(&row(json!({"event":"card","name":"<b>&\"x\"</b>","scryfall_uri":"javascript:alert(1)","ts":1.0})));
        assert!(r.contains("&lt;b&gt;&amp;&quot;x&quot;&lt;/b&gt;"), "{r}");
        assert!(!r.contains("<a ") && !r.contains("javascript"), "{r}");
        let r = html_row(&row(json!({"event":"card","name":"X","scryfall_uri":"https://a/\"onmouseover=\"x","ts":1.0})));
        assert!(r.contains("href=\"https://a/&quot;onmouseover=&quot;x\""), "{r}");
    }

    #[test]
    fn html_price_corrected_and_candidates() {
        let p = Row { fields: json!({"event":"price","name":"Fog","ts":1.0}).as_object().unwrap().clone(), price_text: Some("$0.10 (foil $0.50)".into()) };
        let r = html_row(&p);
        assert!(r.contains("<td>$0.10 (foil $0.50)</td>") && r.starts_with("<tr class=\"price\">"), "{r}");
        let c = html_row(&row(json!({"event":"corrected","name":"Fog","previous":"Frog","set":"mh3","set_confidence":"ambiguous","set_candidates":["mh3 #71","sld #5"],"ts":1.0})));
        assert!(c.contains("Fog <small>(was: Frog)</small>") && c.contains("title=\"or: mh3 #71, sld #5\""), "{c}");
    }

    #[test]
    fn json_item_and_jsonl_line() {
        let s = render(Format::Json, &card());
        assert!(s.ends_with('}') && !s.contains('\n') && s.starts_with("{\"event\":\"card\",\"name\":\"Strix Serenade\""), "{s}");
        let l = render(Format::Jsonl, &card());
        assert_eq!(l, format!("{s}\n"));
    }

    #[test]
    fn parse_names() {
        assert_eq!(Format::parse("YAML"), Some(Format::Yaml));
        assert_eq!(Format::parse("txt"), Some(Format::Txt));
        assert_eq!(Format::parse("jsonl"), Some(Format::Jsonl));
        assert_eq!(Format::parse("ndjson"), Some(Format::Jsonl));
        assert_eq!(Format::parse("mjpg"), None);
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use serde_json::json;

    const P: &str = "/home/ryanw/.local/share/mtgcat/scans/2026-12-09_212500/001-1-strix-serenade-mh3-71.jpg";

    fn card_with_image() -> Row {
        Row { fields: json!({"event":"card","name":"Strix Serenade","session":1,"image":P,"ts":1796849137.834}).as_object().unwrap().clone(), price_text: None }
    }

    #[test]
    fn image_path_in_json_jsonl_yaml_csv_and_html() {
        let r = card_with_image();
        let j = render(Format::Json, &r);
        let v: Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["image"].as_str(), Some(P));
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys[keys.len() - 2..], ["image", "ts"], "image just before ts");
        assert!(render(Format::Jsonl, &r).contains(&format!("\"image\":\"{P}\"")));
        let y = render(Format::Yaml, &r);
        let docs = yaml_rust2::YamlLoader::load_from_str(&y).unwrap();
        assert_eq!(docs[0][0]["image"].as_str(), Some(P));
        let head = csv_header();
        let cols: Vec<&str> = head.trim_end().split(',').collect();
        let i = cols.iter().position(|c| *c == "image").unwrap();
        assert_eq!(cols[i + 1], "ts");
        let row_s = csv_row(&r);
        let cells: Vec<&str> = row_s.trim_end().split(',').collect();
        assert_eq!(cells[i], P);
        let h = render(Format::Html, &r);
        assert!(html_header().contains("<th>Image</th>"));
        assert!(h.contains("<a href=\"file:///home/ryanw/.local/share/mtgcat/scans/2026-12-09_212500/001-1-strix-serenade-mh3-71.jpg\"><img src=\"file:///home/ryanw/.local/share/mtgcat/scans/2026-12-09_212500/001-1-strix-serenade-mh3-71.jpg\" alt=\"scan\" height=\"96\""), "{h}");
        // no image: empty cell
        let none = Row { fields: json!({"event":"card","name":"X","ts":1.0}).as_object().unwrap().clone(), price_text: None };
        assert!(render(Format::Html, &none).ends_with("<td></td></tr>\n"));
    }

    #[test]
    fn file_url_escapes_special_characters_but_keeps_slashes() {
        let h = image_cell("/tmp/a b/c#d.jpg");
        assert!(h.contains("file:///tmp/a%20b/c%23d.jpg"), "{h}");
    }
}
