// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! `--unique`: print each card only the first time it is seen.
//!
//! Keys:
//! - without `--set`: the canonical card name;
//! - with `--set`: (name, set, collector number) when the picture match knows the printing
//!   exactly (`set_confidence` "exact"); when the set is ambiguous or unknown, or there is no
//!   set (a title read), the name alone.
//!
//! A name-only key covers every printing of that card: it is a repeat when the name was seen
//! under any key, and once recorded it makes every later sighting of that name a repeat.
//!
//! `-o FILE` (txt, json, jsonl, yaml, csv; html is rewritten each run): the cards already in the
//! file are loaded first, so a list built over several runs stays unique (`--unique-reset` skips
//! that). json files may be an array (0.0.7) or JSON lines (older); yaml files a list (0.0.7) or
//! `---` documents (older).

use crate::art::SetInfo;
use crate::catalog::normalize::normalize;
use crate::format::Format;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// What `--unique` counts as "the same card".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// The card, whatever the printing.
    Name(String),
    /// One printing (normalized name, set code, collector number).
    Print(String, String, String),
}

impl Key {
    #[cfg(test)]
    fn describe(&self) -> String {
        match self {
            Key::Name(n) => n.clone(),
            Key::Print(n, s, c) => format!("{n} ({s} #{c})"),
        }
    }

    fn name(&self) -> &str {
        match self {
            Key::Name(n) | Key::Print(n, _, _) => n,
        }
    }
}

/// The key for a card. `by_set` is `--set`; `set` is the printing info of the event, if any.
pub fn key_for(name: &str, by_set: bool, set: Option<(&str, &str, &str)>) -> Key {
    let n = normalize(name);
    match set {
        Some((s, c, conf)) if by_set && conf == "exact" && !s.is_empty() => Key::Print(n, s.to_ascii_lowercase(), c.to_ascii_lowercase()),
        _ => Key::Name(n),
    }
}

pub fn key_of(name: &str, by_set: bool, set: Option<&SetInfo>) -> Key {
    key_for(name, by_set, set.map(|s| (s.set.as_str(), s.collector_number.as_str(), s.set_confidence)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Read from the -o file.
    File,
    /// Printed by this run; the value counts the sessions that printed it.
    Run(u32),
}

impl Origin {
    fn removable(self) -> bool {
        matches!(self, Origin::Run(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Write the event.
    Emit,
    /// A repeat: write nothing (and look up no price).
    Suppress,
}

pub struct Unique {
    by_set: bool,
    seen: HashMap<Key, Origin>,
    /// Names with at least one seen key (for name-only lookups).
    names: HashSet<String>,
    /// The key this run printed for each card session in view (one with a single card; one per
    /// tracked card with --max-card-count K>=2); missing when that session printed nothing.
    session_keys: HashMap<u64, Key>,
    pub suppressed: u64,
    pub preloaded: usize,
}

impl Unique {
    pub fn new(by_set: bool) -> Self {
        Unique { by_set, seen: HashMap::new(), names: HashSet::new(), session_keys: HashMap::new(), suppressed: 0, preloaded: 0 }
    }

    fn is_seen(&self, k: &Key) -> bool {
        match k {
            Key::Name(n) => self.names.contains(n),
            Key::Print(..) => self.seen.contains_key(k) || self.seen.contains_key(&Key::Name(k.name().to_string())),
        }
    }

    fn insert(&mut self, k: Key, o: Origin) {
        self.names.insert(k.name().to_string());
        self.seen.entry(k).or_insert(o);
    }

    fn remove(&mut self, k: &Key) {
        if self.seen.remove(k).is_some() {
            let n = k.name().to_string();
            if !self.seen.keys().any(|x| x.name() == n) {
                self.names.remove(&n);
            }
        }
    }

    pub fn by_set(&self) -> bool {
        self.by_set
    }

    /// A new card session starts (card placed, or swapped in), or the card left (single card:
    /// forgets every session).
    pub fn new_session(&mut self) {
        self.session_keys.clear();
    }

    /// One tracked card's session ended (--max-card-count K>=2).
    pub fn end_session(&mut self, session: u64) {
        self.session_keys.remove(&session);
    }

    /// A `card` event for the (single) session in view.
    #[cfg(test)]
    pub fn card(&mut self, k: Key) -> Decision {
        self.card_in(0, k)
    }

    /// A `card` event for card session `session`.
    pub fn card_in(&mut self, session: u64, k: Key) -> Decision {
        if self.is_seen(&k) {
            self.suppressed += 1;
            return Decision::Suppress;
        }
        self.insert(k.clone(), Origin::Run(1));
        self.session_keys.insert(session, k);
        Decision::Emit
    }

    #[cfg(test)]
    pub fn corrected(&mut self, k: Key, previous: &str) -> Decision {
        self.corrected_in(0, k, previous)
    }

    /// A `corrected` event for the session in view: the card printed (or suppressed) for this
    /// session turned out to be another card.
    /// - If this session printed its first name, the correction is always written, even when the
    ///   corrected-to card was seen before, so the record of what is on the table stays right.
    /// - If this session's first name was a suppressed repeat, the correction is written only when
    ///   the corrected-to card is new.
    /// The corrected-to card counts as seen. The wrong card is forgotten when it was printed only
    /// by this session in this run (not loaded from the -o file), so it can print if it really
    /// appears later.
    pub fn corrected_in(&mut self, session: u64, k: Key, previous: &str) -> Decision {
        let printed_here = self.session_keys.contains_key(&session);
        if !printed_here && self.is_seen(&k) {
            self.suppressed += 1;
            return Decision::Suppress;
        }
        let prev = normalize(previous);
        if let Some(old) = self.session_keys.get(&session).cloned() {
            if old.name() == prev && old != k {
                if let Some(o) = self.seen.get_mut(&old) {
                    match o {
                        Origin::Run(n) if *n > 1 => *n -= 1,
                        o if o.removable() => self.remove(&old),
                        _ => {}
                    }
                }
            }
        }
        match self.seen.get_mut(&k) {
            Some(Origin::Run(n)) => *n += 1,
            Some(Origin::File) => {}
            None => self.insert(k.clone(), Origin::Run(1)),
        }
        self.session_keys.insert(session, k);
        Decision::Emit
    }

    /// Load the cards already in an `-o` file. Returns warnings about lines that were skipped.
    /// Every card and corrected line counts as seen, also a name that a later correction replaced
    /// (it is still in the file).
    pub fn preload(&mut self, path: &Path, format: Format) -> std::io::Result<Vec<String>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let (events, warnings) = parse_events(&text, format);
        for ev in events {
            let k = key_for(&ev.name, self.by_set, ev.set.as_ref().map(|s| (s.0.as_str(), s.1.as_str(), s.2.as_str())));
            // Every card line in the file counts, also a name that a later correction replaced:
            // it is in the file, so printing it again would duplicate it there.
            if !self.seen.contains_key(&k) {
                self.preloaded += 1;
            }
            self.names.insert(k.name().to_string());
            self.seen.insert(k.clone(), Origin::File);
        }
        Ok(warnings)
    }

    #[cfg(test)]
    fn seen_keys(&self) -> Vec<String> {
        let mut v: Vec<String> = self.seen.keys().map(Key::describe).collect();
        v.sort();
        v
    }
}

/// The preview's "Unique: N": distinct cards printed (written to the output) by this run of the
/// program. Same keys and same correction handling as `--unique`, but it is always kept, whether or
/// not `--unique` is on, and never loads an `-o` file: only events this run wrote count.
pub struct SessionCount {
    run: Unique,
}

impl SessionCount {
    pub fn new(by_set: bool) -> Self {
        SessionCount { run: Unique::new(by_set) }
    }

    /// A `card` event was written.
    pub fn printed_card(&mut self, session: u64, k: Key) {
        self.run.card_in(session, k);
    }

    /// A `corrected` event was written (the session's printed card turned out to be another card).
    pub fn printed_correction(&mut self, session: u64, k: Key, previous: &str) {
        self.run.corrected_in(session, k, previous);
    }

    /// Distinct cards printed so far this run.
    pub fn count(&self) -> usize {
        self.run.seen.len()
    }
}

/// One card or corrected event read back from an output file.
#[derive(Debug, Default, Clone, PartialEq)]
struct FileEvent {
    name: String,
    /// (set, collector_number, set_confidence)
    set: Option<(String, String, String)>,
}

fn warn(w: &mut Vec<String>, what: &str, n: usize, line: &str) {
    let short: String = line.chars().take(80).collect();
    w.push(format!("--unique: {what} {n} skipped: {short:?}"));
}

fn parse_events(text: &str, format: Format) -> (Vec<FileEvent>, Vec<String>) {
    match format {
        Format::Txt => parse_txt(text),
        Format::Json | Format::Jsonl => parse_json(text),
        Format::Yaml => parse_yaml(text),
        Format::Csv => parse_csv(text),
        Format::Html => (Vec::new(), Vec::new()),
    }
}

// --- txt -----------------------------------------------------------------------------------

/// Split off a trailing set suffix: ` (mh3 #71)`, ` (mh3 #71?)`, ` (cmr #395 or: plst #CMR-395)`.
/// Returns (rest, set, collector number, exact).
fn strip_set_suffix(s: &str) -> (&str, Option<(String, String, bool)>) {
    let Some(t) = s.strip_suffix(')') else { return (s, None) };
    let Some(open) = t.rfind(" (") else { return (s, None) };
    let inner = &t[open + 2..];
    let Some((set, rest)) = inner.split_once(" #") else { return (s, None) };
    if set.is_empty() || !set.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return (s, None);
    }
    let (num, tail) = match rest.split_once(' ') {
        Some((n, tail)) => (n, Some(tail)),
        None => (rest, None),
    };
    let (num, unknown) = match num.strip_suffix('?') {
        Some(n) => (n, true),
        None => (num, false),
    };
    let ambiguous = tail.is_some_and(|t| t.starts_with("or: "));
    if tail.is_some() && !ambiguous || num.is_empty() {
        return (s, None);
    }
    (&s[..open], Some((set.to_string(), num.to_string(), !unknown && !ambiguous)))
}

fn parse_txt(text: &str) -> (Vec<FileEvent>, Vec<String>) {
    let mut out = Vec::new();
    let mut warns = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('\t') || line.starts_with("    ") {
            continue; // blank, or an indented price line
        }
        // trailing link
        let mut s = line;
        if let Some(p) = s.rfind(" https://").or_else(|| s.rfind(" http://")) {
            s = &s[..p];
        }
        if let Some(p) = s.rfind(" (corrected, was: ") {
            if s.ends_with(')') {
                s = &s[..p];
            }
        }
        let (name, set) = strip_set_suffix(s);
        let name = name.trim();
        if name.is_empty() {
            warn(&mut warns, "txt line", i + 1, line);
            continue;
        }
        out.push(FileEvent {
            name: name.to_string(),
            set: set.map(|(a, b, exact)| (a, b, if exact { "exact".to_string() } else { "ambiguous".to_string() })),
        });
    }
    (out, warns)
}

// --- json ----------------------------------------------------------------------------------

fn event_from_map(m: &serde_json::Map<String, serde_json::Value>) -> Option<FileEvent> {
    let event = m.get("event").and_then(|v| v.as_str())?;
    if event != "card" && event != "corrected" {
        return None;
    }
    let name = m.get("name").and_then(|v| v.as_str())?.to_string();
    if name.trim().is_empty() {
        return None;
    }
    let s = |k: &str| m.get(k).and_then(|v| v.as_str()).map(str::to_string).or_else(|| m.get(k).and_then(|v| v.as_u64()).map(|n| n.to_string()));
    let set = s("set").filter(|x| !x.is_empty()).map(|set| {
        let conf = s("set_confidence").unwrap_or_else(|| match m.get("set_exact").and_then(|v| v.as_bool()) {
            Some(true) => "exact".into(),
            _ => "unknown".into(),
        });
        (set, s("collector_number").unwrap_or_default(), conf)
    });
    Some(FileEvent {
        name,
        set,
    })
}

fn parse_json(text: &str) -> (Vec<FileEvent>, Vec<String>) {
    let mut out = Vec::new();
    let mut warns = Vec::new();
    let take = |v: serde_json::Value, what: &str, n: usize, src: &str, out: &mut Vec<FileEvent>, warns: &mut Vec<String>| match v {
        serde_json::Value::Object(m) => {
            let is_card = matches!(m.get("event").and_then(|v| v.as_str()), Some("card" | "corrected"));
            match event_from_map(&m) {
                Some(e) => out.push(e),
                None if is_card => warn(warns, &format!("json card {what} without a name"), n, src),
                None => {}
            }
        }
        _ => warn(warns, &format!("json {what} (not an object)"), n, src),
    };
    // 0.0.7 and later: one array
    if text.trim_start().starts_with('[') {
        if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(text) {
            for (i, v) in items.into_iter().enumerate() {
                let src = v.to_string();
                take(v, "item", i + 1, &src, &mut out, &mut warns);
            }
            return (out, warns);
        }
        // a damaged array (e.g. cut off): read it item by item, one per line, as mtgcat writes it
    }
    for (i, line) in text.lines().enumerate() {
        let t = line.trim().trim_start_matches('[').trim_start_matches(',').trim_end_matches(']').trim_end_matches(',').trim();
        if t.is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(t) {
            Ok(v) => take(v, "line", i + 1, line, &mut out, &mut warns),
            Err(_) => warn(&mut warns, "malformed json line", i + 1, line),
        }
    }
    (out, warns)
}

// --- yaml ----------------------------------------------------------------------------------

fn yaml_unquote(v: &str) -> String {
    let v = v.trim();
    if v.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(v) {
            return s;
        }
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_string()
}

/// Reads the events mtgcat writes: one list of `- event: ...` items (0.0.7 and later) or `---`
/// separated documents (older). Only the top-level `key: value` pairs of each event are read;
/// nested lists (the prices) are skipped.
fn parse_yaml(text: &str) -> (Vec<FileEvent>, Vec<String>) {
    let mut out = Vec::new();
    let mut warns = Vec::new();
    let documents = text.lines().any(|l| l.trim_end() == "---");
    let mut docs: Vec<(usize, serde_json::Map<String, serde_json::Value>)> = vec![(0, Default::default())];
    let put = |docs: &mut Vec<(usize, serde_json::Map<String, serde_json::Value>)>, kv: &str| {
        if let Some((k, v)) = kv.split_once(':') {
            if !k.contains(' ') || (k.starts_with('"') && k.ends_with('"')) {
                docs.last_mut().unwrap().1.insert(k.trim_matches('"').to_string(), serde_json::Value::String(yaml_unquote(v)));
            }
        }
    };
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim() == "---" || line.trim() == "..." {
            docs.push((i + 1, Default::default()));
            continue;
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if documents {
            // a document: top-level keys start in column 0
            if !(line.starts_with(' ') || line.starts_with('\t') || line.starts_with('-')) {
                put(&mut docs, line);
            }
        } else if let Some(rest) = line.strip_prefix("- ") {
            // a list item starts: its first key is on this line
            docs.push((i + 1, Default::default()));
            put(&mut docs, rest);
        } else if let Some(rest) = line.strip_prefix("  ") {
            if !rest.starts_with(' ') && !rest.starts_with('-') {
                put(&mut docs, rest);
            }
        }
    }
    for (n, m) in docs {
        let is_card = matches!(m.get("event").and_then(|v| v.as_str()), Some("card" | "corrected"));
        match event_from_map(&m) {
            Some(e) => out.push(e),
            None if is_card => warns.push(format!("--unique: yaml event at line {} skipped: card without a name", n + 1)),
            None => {}
        }
    }
    (out, warns)
}

// --- csv -----------------------------------------------------------------------------------

/// RFC 4180 records (quoted fields may hold commas, quotes and newlines).
fn csv_records(text: &str) -> Vec<(usize, Result<Vec<String>, ()>)> {
    let mut out = Vec::new();
    let mut rec: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_q = false;
    let mut chars = text.chars().peekable();
    let mut line = 1;
    let mut start_line = 1;
    let mut bad = false;
    while let Some(c) = chars.next() {
        if in_q {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => in_q = false,
                _ => {
                    if c == '\n' {
                        line += 1;
                    }
                    field.push(c);
                }
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => in_q = true,
            '"' => {
                bad = true;
                field.push(c);
            }
            ',' => rec.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                rec.push(std::mem::take(&mut field));
                out.push((start_line, if bad { Err(()) } else { Ok(std::mem::take(&mut rec)) }));
                rec.clear();
                bad = false;
                line += 1;
                start_line = line;
            }
            _ => field.push(c),
        }
    }
    if in_q {
        bad = true;
    }
    if !field.is_empty() || !rec.is_empty() {
        rec.push(field);
        out.push((start_line, if bad { Err(()) } else { Ok(rec) }));
    }
    out
}

fn parse_csv(text: &str) -> (Vec<FileEvent>, Vec<String>) {
    let mut out = Vec::new();
    let mut warns = Vec::new();
    let mut header: Option<Vec<String>> = None;
    for (n, rec) in csv_records(text) {
        let Ok(rec) = rec else {
            warns.push(format!("--unique: malformed csv record at line {n} skipped"));
            continue;
        };
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let Some(h) = &header else {
            if rec.iter().any(|f| f == "event") && rec.iter().any(|f| f == "name") {
                header = Some(rec);
            } else {
                warns.push(format!("--unique: csv line {n} skipped: no header row with event and name columns yet"));
            }
            continue;
        };
        let get = |k: &str| h.iter().position(|c| c == k).and_then(|i| rec.get(i)).map(|s| s.as_str()).unwrap_or("");
        if rec == *h {
            continue; // a repeated header
        }
        let event = get("event");
        if event != "card" && event != "corrected" {
            continue;
        }
        let name = get("name");
        if name.trim().is_empty() {
            warns.push(format!("--unique: csv line {n} skipped: card without a name"));
            continue;
        }
        let set = Some(get("set").to_string()).filter(|s| !s.is_empty()).map(|set| {
            let conf = get("set_confidence");
            (set, get("collector_number").to_string(), if conf.is_empty() { "unknown".to_string() } else { conf.to_string() })
        });
        out.push(FileEvent {
            name: name.to_string(),
            set,
        });
    }
    (out, warns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> Key {
        Key::Name(normalize(n))
    }
    fn pr(n: &str, s: &str, c: &str) -> Key {
        Key::Print(normalize(n), s.into(), c.into())
    }

    #[test]
    fn keys_without_and_with_set() {
        assert_eq!(key_for("Lim-Dûl's Vault", false, Some(("ice", "1", "exact"))), name("Lim-Dul's Vault"));
        assert_eq!(key_for("Fog", true, Some(("M10", "1", "exact"))), pr("Fog", "m10", "1"));
        // ambiguous / unknown set, or no set (title read): the name alone
        assert_eq!(key_for("Fog", true, Some(("m10", "1", "ambiguous"))), name("Fog"));
        assert_eq!(key_for("Fog", true, Some(("m10", "1", "unknown"))), name("Fog"));
        assert_eq!(key_for("Fog", true, None), name("Fog"));
    }

    #[test]
    fn repeats_are_suppressed_across_sessions() {
        let mut u = Unique::new(false);
        assert_eq!(u.card(name("Counterspell")), Decision::Emit);
        u.new_session();
        assert_eq!(u.card(name("Llanowar Elves")), Decision::Emit);
        u.new_session();
        assert_eq!(u.card(name("Counterspell")), Decision::Suppress);
        assert_eq!(u.suppressed, 1);
    }

    #[test]
    fn set_keys_separate_printings_but_unsure_sets_use_the_name() {
        let mut u = Unique::new(true);
        assert_eq!(u.card(pr("Fog", "m10", "1")), Decision::Emit);
        u.new_session();
        assert_eq!(u.card(pr("Fog", "7ed", "2")), Decision::Emit, "another exact printing is another key");
        u.new_session();
        assert_eq!(u.card(pr("Fog", "m10", "1")), Decision::Suppress);
        u.new_session();
        // ambiguous: name only -> covered by the exact printings already seen
        assert_eq!(u.card(name("Fog")), Decision::Suppress);
        // an unsure sighting recorded first covers later exact printings
        let mut u = Unique::new(true);
        assert_eq!(u.card(name("Shock")), Decision::Emit);
        u.new_session();
        assert_eq!(u.card(pr("Shock", "m21", "159")), Decision::Suppress);
    }

    #[test]
    fn correction_of_a_printed_card_is_emitted_and_unmarks_the_wrong_card() {
        let mut u = Unique::new(false);
        assert_eq!(u.card(name("Lightning Helix")), Decision::Emit);
        assert_eq!(u.corrected(name("Lightning Bolt"), "Lightning Helix"), Decision::Emit);
        assert_eq!(u.seen_keys(), vec!["lightning bolt"]);
        u.new_session();
        assert_eq!(u.card(name("Lightning Helix")), Decision::Emit, "the wrong card can print if it really appears");
        u.new_session();
        assert_eq!(u.card(name("Lightning Bolt")), Decision::Suppress);
    }

    #[test]
    fn correction_to_an_already_seen_card_is_still_emitted() {
        let mut u = Unique::new(false);
        u.card(name("Lightning Bolt"));
        u.new_session();
        u.card(name("Lightning Helix"));
        assert_eq!(u.corrected(name("Lightning Bolt"), "Lightning Helix"), Decision::Emit);
        assert_eq!(u.seen_keys(), vec!["lightning bolt"]);
    }

    #[test]
    fn wrong_card_seen_earlier_stays_seen() {
        let mut u = Unique::new(false);
        u.card(name("Lightning Helix")); // session 1: really Helix
        u.new_session();
        u.card(name("Shock")); // session 2
        u.new_session();
        u.card(name("Opt")); // session 3 printed Opt, corrected to Bolt
        u.corrected(name("Lightning Bolt"), "Opt");
        assert!(u.seen_keys().contains(&"lightning helix".to_string()));
    }

    #[test]
    fn correction_after_a_suppressed_repeat() {
        let mut u = Unique::new(false);
        u.card(name("Fog"));
        u.new_session();
        assert_eq!(u.card(name("Fog")), Decision::Suppress);
        // corrected to a new card: printed
        assert_eq!(u.corrected(name("Frogmite"), "Fog"), Decision::Emit);
        // another suppressed repeat, corrected to a seen card: nothing
        u.new_session();
        assert_eq!(u.card(name("Fog")), Decision::Suppress);
        assert_eq!(u.corrected(name("Frogmite"), "Fog"), Decision::Suppress);
        // Fog itself stays seen (it was printed in the first session)
        u.new_session();
        assert_eq!(u.card(name("Fog")), Decision::Suppress);
    }

    #[test]
    fn preload_txt() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.txt");
        std::fs::write(&p, "Counterspell https://scryfall.com/x\n\t$1.00\nLlanowar Elves (fdn #227)\nStrix Serenade (mh3 #71?)\nB.F.M. (Big Furry Monster)\nLightning Helix\nLightning Bolt (corrected, was: Lightning Helix)\n\n").unwrap();
        let mut u = Unique::new(false);
        let w = u.preload(&p, Format::Txt).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(u.seen_keys(), vec!["b f m big furry monster", "counterspell", "lightning bolt", "lightning helix", "llanowar elves", "strix serenade"]);
        let mut u = Unique::new(true);
        u.preload(&p, Format::Txt).unwrap();
        assert!(u.seen_keys().contains(&"llanowar elves (fdn #227)".to_string()), "{:?}", u.seen_keys());
        assert!(u.seen_keys().contains(&"strix serenade".to_string()), "unknown set: name only");
    }

    #[test]
    fn preload_json_with_malformed_lines() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.jsonl");
        std::fs::write(&p, concat!(
            "{\"event\":\"card\",\"name\":\"Fog\",\"session\":1}\n",
            "{not json\n",
            "[1,2]\n",
            "{\"event\":\"price\",\"name\":\"Fog\",\"session\":1}\n",
            "{\"event\":\"card\",\"session\":2}\n",
            "{\"event\":\"card\",\"name\":\"Shock\",\"session\":3,\"set\":\"m21\",\"collector_number\":\"159\",\"set_confidence\":\"exact\"}\n",
            "{\"event\":\"corrected\",\"name\":\"Opt\",\"previous\":\"Shock\",\"session\":3}\n",
        )).unwrap();
        let mut u = Unique::new(true);
        let w = u.preload(&p, Format::Json).unwrap();
        assert_eq!(w.len(), 3, "{w:?}");
        assert_eq!(u.seen_keys(), vec!["fog", "opt", "shock (m21 #159)"]);
    }

    #[test]
    fn preload_json_array_and_a_cut_off_array() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        std::fs::write(&p, "[\n{\"event\":\"card\",\"name\":\"Fog\",\"session\":1},\n{\"event\":\"price\",\"name\":\"Fog\"},\n{\"event\":\"card\",\"name\":\"Shock\",\"set\":\"m21\",\"collector_number\":\"159\",\"set_confidence\":\"exact\"},\n7\n]\n").unwrap();
        let mut u = Unique::new(true);
        let w = u.preload(&p, Format::Json).unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(u.seen_keys(), vec!["fog", "shock (m21 #159)"]);
        // cut off in the middle of an item (a kill during a write)
        std::fs::write(&p, "[\n{\"event\":\"card\",\"name\":\"Fog\"},\n{\"event\":\"card\",\"name\":\"Opt\"},\n{\"event\":\"ca").unwrap();
        let mut u = Unique::new(false);
        let w = u.preload(&p, Format::Json).unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(u.seen_keys(), vec!["fog", "opt"]);
        // JSON lines through --format jsonl
        std::fs::write(&p, "{\"event\":\"card\",\"name\":\"Fog\"}\n{\"event\":\"corrected\",\"name\":\"Opt\",\"previous\":\"Fog\"}\n").unwrap();
        let mut u = Unique::new(false);
        u.preload(&p, Format::Jsonl).unwrap();
        assert_eq!(u.seen_keys(), vec!["fog", "opt"]);
    }

    #[test]
    fn preload_yaml_list() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.yaml");
        std::fs::write(&p, "- event: card\n  name: Fog\n  session: 1\n- event: price\n  name: Fog\n  prices:\n  - set: m10\n    name: Not A Card\n    collector_number: \"1\"\n- event: card\n  name: \"B.F.M. (Big Furry Monster)\"\n  set: unh\n  collector_number: \"120\"\n  set_confidence: exact\n  session: 2\n- event: card\n  session: 3\n").unwrap();
        let mut u = Unique::new(true);
        let w = u.preload(&p, Format::Yaml).unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(u.seen_keys(), vec!["b f m big furry monster (unh #120)", "fog"]);
    }

    #[test]
    fn preload_items_with_a_folded_price() {
        // 0.0.8: the price is inside the card item (its set and collector number are the price's,
        // not the card's); a late lone price event has `card`, not `name`
        let d = tempfile::tempdir().unwrap();
        let y = d.path().join("c.yaml");
        std::fs::write(&y, "- event: card\n  name: Fog\n  session: 1\n  price:\n    scope: print\n    set: m10\n    collector_number: \"1\"\n    usd: 0.1\n  ts: 1.0\n- event: price\n  card: Opt\n  session: 2\n  usd_min: 0.1\n").unwrap();
        let mut u = Unique::new(true);
        assert!(u.preload(&y, Format::Yaml).unwrap().is_empty());
        assert_eq!(u.seen_keys(), vec!["fog"], "one card, by name (no exact set on the card itself)");
        let j = d.path().join("c.json");
        std::fs::write(&j, "[\n{\"event\":\"card\",\"name\":\"Fog\",\"price\":{\"scope\":\"print\",\"set\":\"m10\"},\"session\":1},\n{\"event\":\"price\",\"card\":\"Opt\"}\n]\n").unwrap();
        let mut u = Unique::new(true);
        assert!(u.preload(&j, Format::Json).unwrap().is_empty());
        assert_eq!(u.seen_keys(), vec!["fog"]);
    }

    #[test]
    fn sessions_are_separate_with_several_cards() {
        let mut u = Unique::new(false);
        assert_eq!(u.card_in(1, name("Fog")), Decision::Emit);
        assert_eq!(u.card_in(2, name("Opt")), Decision::Emit);
        // session 1 is corrected: Fog is forgotten, Opt (session 2) is untouched
        assert_eq!(u.corrected_in(1, name("Frogmite"), "Fog"), Decision::Emit);
        assert_eq!(u.seen_keys(), vec!["frogmite", "opt"]);
        // session 3 printed nothing (a repeat); its correction to a seen card is not printed
        assert_eq!(u.card_in(3, name("Opt")), Decision::Suppress);
        assert_eq!(u.corrected_in(3, name("Frogmite"), "Opt"), Decision::Suppress);
        u.end_session(1);
        assert_eq!(u.corrected_in(1, name("Fog"), "Frogmite"), Decision::Emit, "an ended session printed nothing: Fog is new");
    }

    #[test]
    fn preload_yaml() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.yaml");
        std::fs::write(&p, "---\nevent: card\nname: Fog\nsession: 1\n---\nevent: price\nname: Fog\nprices:\n- set: m10\n  collector_number: \"1\"\n---\nevent: card\nname: \"B.F.M. (Big Furry Monster)\"\nset: unh\ncollector_number: \"120\"\nset_confidence: exact\nsession: 2\n").unwrap();
        let mut u = Unique::new(true);
        let w = u.preload(&p, Format::Yaml).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(u.seen_keys(), vec!["b f m big furry monster (unh #120)", "fog"]);
    }

    #[test]
    fn preload_csv() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.csv");
        std::fs::write(&p, "time,event,session,name,previous,set,collector_number,set_confidence\n2026,card,1,\"Hazmat Suit (Used)\",,,,\n2026,price,1,\"Hazmat Suit (Used)\",,,,\n2026,card,2,\"Eerie, Something\",,,,\n\"unterminated\n").unwrap();
        let mut u = Unique::new(false);
        let w = u.preload(&p, Format::Csv).unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(u.seen_keys(), vec!["eerie something", "hazmat suit used"]);
    }

    #[test]
    fn preload_missing_file_and_html_are_empty() {
        let d = tempfile::tempdir().unwrap();
        let mut u = Unique::new(false);
        assert!(u.preload(&d.path().join("nope.txt"), Format::Txt).unwrap().is_empty());
        let p = d.path().join("c.html");
        std::fs::write(&p, "<tr class=\"card\"><td>x</td></tr>").unwrap();
        u.preload(&p, Format::Html).unwrap();
        assert!(u.seen_keys().is_empty());
    }

    #[test]
    fn session_count_dedupes_repeats() {
        let mut c = SessionCount::new(false);
        assert_eq!(c.count(), 0);
        c.printed_card(1, name("Fear"));
        c.printed_card(2, name("Fear"));
        c.printed_card(3, name("Retribution of the Ancients"));
        assert_eq!(c.count(), 2);
    }

    #[test]
    fn session_count_with_set_counts_exact_printings() {
        let mut c = SessionCount::new(true);
        c.printed_card(1, pr("Fog", "m10", "1"));
        c.printed_card(2, pr("Fog", "7ed", "2"));
        c.printed_card(3, pr("Fog", "m10", "1"));
        assert_eq!(c.count(), 2, "two exact printings");
        c.printed_card(4, name("Fog"));
        assert_eq!(c.count(), 2, "an unsure set is covered by the printings");
        // without --set the same cards are one
        let mut c = SessionCount::new(false);
        c.printed_card(1, key_for("Fog", false, Some(("m10", "1", "exact"))));
        c.printed_card(2, key_for("Fog", false, Some(("7ed", "2", "exact"))));
        assert_eq!(c.count(), 1);
    }

    #[test]
    fn session_count_correction_moves_the_count() {
        let mut c = SessionCount::new(false);
        c.printed_card(1, name("Lightning Helix"));
        c.printed_correction(1, name("Lightning Bolt"), "Lightning Helix");
        assert_eq!(c.count(), 1, "the wrong name is replaced, not added");
        // wrong name really printed earlier by another session: it stays counted
        let mut c = SessionCount::new(false);
        c.printed_card(1, name("Lightning Helix"));
        c.printed_card(2, name("Shock"));
        c.printed_correction(2, name("Opt"), "Shock");
        assert_eq!(c.count(), 2, "Helix and Opt");
        // corrected to a card already printed: no double count
        let mut c = SessionCount::new(false);
        c.printed_card(1, name("Lightning Bolt"));
        c.printed_card(2, name("Lightning Helix"));
        c.printed_correction(2, name("Lightning Bolt"), "Lightning Helix");
        assert_eq!(c.count(), 1);
    }

    #[test]
    fn session_count_ignores_cards_preloaded_by_unique() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.txt");
        std::fs::write(&p, "Fog\nOpt\n").unwrap();
        let mut u = Unique::new(false);
        u.preload(&p, Format::Txt).unwrap();
        let mut c = SessionCount::new(false);
        // session 1: Fog is in the file, --unique does not print it -> not counted
        assert_eq!(u.card_in(1, name("Fog")), Decision::Suppress);
        assert_eq!(c.count(), 0);
        // session 2: Shock is printed
        assert_eq!(u.card_in(2, name("Shock")), Decision::Emit);
        c.printed_card(2, name("Shock"));
        assert_eq!(c.count(), 1);
        // session 3: a repeat of Shock within the run is not printed
        assert_eq!(u.card_in(3, name("Shock")), Decision::Suppress);
        assert_eq!(c.count(), 1);
        // session 1 is corrected to Opt (in the file): --unique does not print it
        assert_eq!(u.corrected_in(1, name("Opt"), "Fog"), Decision::Suppress);
        assert_eq!(c.count(), 1);
    }

    #[test]
    fn file_entries_are_not_unmarked_by_corrections() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.txt");
        std::fs::write(&p, "Fog\n").unwrap();
        let mut u = Unique::new(false);
        u.preload(&p, Format::Txt).unwrap();
        // a new session prints Shock, corrected to Opt; nothing to do with Fog
        u.card(name("Shock"));
        u.corrected(name("Opt"), "Shock");
        // Shock was printed only by this session, so it is forgotten; Fog came from the file and stays.
        assert_eq!(u.seen_keys(), vec!["fog", "opt"]);
    }
}
