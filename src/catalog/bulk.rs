// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Scryfall bulk download (`mtgcat data update`).
//!
//! Follows https://scryfall.com/docs/api: identifying User-Agent, an Accept
//! header, the /bulk-data endpoint to locate the file, and a local cache that
//! is refreshed at most once per 24 h unless forced. The file itself comes from
//! data.scryfall.io. Nothing here is shipped in the package.

use super::index::{self, Meta, SCHEMA};
use super::CardEntry;
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const USER_AGENT: &str = concat!("mtgcat/", env!("CARGO_PKG_VERSION"), " (personal card scanner; ryanw@buzz)");
const BULK_URL: &str = "https://api.scryfall.com/bulk-data";

#[derive(Deserialize)]
struct BulkList {
    data: Vec<BulkItem>,
}
#[derive(Deserialize)]
struct BulkItem {
    #[serde(rename = "type")]
    kind: String,
    updated_at: String,
    #[serde(default)]
    download_uri: Option<String>,
    #[serde(default)]
    jsonl_download_uri: Option<String>,
}

#[derive(Deserialize)]
struct RawFace {
    name: String,
}
#[derive(Deserialize)]
struct RawCard {
    name: String,
    #[serde(default)]
    oracle_id: Option<String>,
    #[serde(default)]
    layout: String,
    #[serde(default)]
    lang: String,
    #[serde(default)]
    card_faces: Vec<RawFace>,
    #[serde(default)]
    scryfall_uri: Option<String>,
}

/// Layouts that are not real, playable cards held up to the camera.
const SKIP_LAYOUTS: &[&str] = &["art_series", "emblem", "vanguard", "planar", "scheme", "double_faced_token"];
const TOKEN_LAYOUTS: &[&str] = &["token", "double_faced_token"];

fn keep(c: &RawCard, include_tokens: bool) -> bool {
    if !c.lang.is_empty() && c.lang != "en" {
        return false;
    }
    if TOKEN_LAYOUTS.contains(&c.layout.as_str()) {
        return include_tokens;
    }
    !SKIP_LAYOUTS.contains(&c.layout.as_str())
}

/// Parse one JSONL line into a slim entry (or None when skipped).
pub fn parse_line(line: &str, include_tokens: bool) -> Result<Option<CardEntry>> {
    let line = line.trim().trim_end_matches(',');
    if line.is_empty() || line == "[" || line == "]" {
        return Ok(None);
    }
    let c: RawCard = serde_json::from_str(line)?;
    if !keep(&c, include_tokens) {
        return Ok(None);
    }
    let faces = if c.card_faces.len() > 1 { c.card_faces.into_iter().map(|f| f.name).collect() } else { vec![] };
    Ok(Some(CardEntry { name: c.name, oracle_id: c.oracle_id.unwrap_or_default(), faces, uri: c.scryfall_uri.as_deref().map(crate::link::shorten) }))
}

pub fn parse_stream(r: impl Read, include_tokens: bool) -> Result<Vec<CardEntry>> {
    let mut out = Vec::with_capacity(40_000);
    let mut seen = std::collections::HashSet::new();
    for (i, line) in BufReader::with_capacity(1 << 20, r).lines().enumerate() {
        let line = line?;
        match parse_line(&line, include_tokens) {
            Ok(Some(e)) => {
                if seen.insert(e.name.clone()) {
                    out.push(e);
                }
            }
            Ok(None) => {}
            Err(e) => bail!("bulk line {}: {e}", i + 1),
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Returns a status line for the user.
pub fn update(dir: &Path, force: bool, include_tokens: bool) -> Result<String> {
    let old = index::read_meta(dir);
    if let Some(m) = &old {
        if !force && m.links && m.schema == SCHEMA && now().saturating_sub(m.fetched_at) < 24 * 3600 {
            return Ok(format!(
                "card data is less than 24 h old ({} names, Scryfall {}); use --force to refetch",
                m.count, m.source_updated_at
            ));
        }
    }
    let a = agent();
    let list: BulkList = a
        .get(BULK_URL)
        .header("Accept", "application/json")
        .call()
        .context("GET api.scryfall.com/bulk-data")?
        .body_mut()
        .read_json()?;
    let item = list.data.into_iter().find(|i| i.kind == "oracle_cards").ok_or_else(|| anyhow!("no oracle_cards in bulk-data list"))?;
    if let Some(m) = &old {
        if !force && m.links && m.schema == SCHEMA && m.source_updated_at == item.updated_at {
            let mut m = m.clone();
            m.fetched_at = now();
            index::save_meta_only(dir, &m)?;
            return Ok(format!("card data already current ({} names, Scryfall {})", m.count, m.source_updated_at));
        }
    }
    let (url, gz) = match &item.jsonl_download_uri {
        Some(u) => (u.clone(), u.ends_with(".gz")),
        None => {
            let u = item.download_uri.clone().ok_or_else(|| anyhow!("oracle_cards has no download URI"))?;
            let gz = u.ends_with(".gz");
            (u, gz)
        }
    };
    eprintln!("mtgcat: downloading {url}");
    let resp = a.get(&url).header("Accept", "application/json, application/gzip, */*").call().with_context(|| format!("GET {url}"))?;
    let reader = resp.into_body().into_with_config().limit(2 << 30).reader();
    let cards = if gz {
        parse_stream(flate2::read::GzDecoder::new(reader), include_tokens)?
    } else {
        parse_stream(reader, include_tokens)?
    };
    if cards.len() < 1000 {
        bail!("only {} cards parsed; refusing to replace the index", cards.len());
    }
    let meta = Meta { schema: SCHEMA, source: url, source_updated_at: item.updated_at, fetched_at: now(), count: cards.len(), links: true };
    index::save(dir, &cards, &meta)?;
    Ok(format!("saved {} card names to {}", cards.len(), dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_filters() {
        let data = r#"{"name":"Fire // Ice","oracle_id":"a","layout":"split","lang":"en","scryfall_uri":"https://scryfall.com/card/mh3/1/fire-ice?utm_source=api","card_faces":[{"name":"Fire"},{"name":"Ice"}]}
{"name":"Goblin","oracle_id":"t","layout":"token","lang":"en"}
{"name":"Lightning Bolt","oracle_id":"b","layout":"normal","lang":"en"}
{"name":"Some Art","oracle_id":"c","layout":"art_series","lang":"en"}
"#;
        let v = parse_stream(data.as_bytes(), false).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].faces, vec!["Fire", "Ice"]);
        assert_eq!(v[0].uri.as_deref(), Some("card/mh3/1/fire-ice"));
        assert_eq!(v[1].uri, None);
        assert_eq!(parse_stream(data.as_bytes(), true).unwrap().len(), 3);
    }
}
