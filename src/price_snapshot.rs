// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Local price snapshots written by `scripts/fetch-scryfall-prices.sh`:
//! `$XDG_DATA_HOME/mtgcat/prices/YYYY-MM-DD/prices.jsonl` (+ `meta.json`).
//!
//! One JSON object per printing (Scryfall id, oracle_id, name, set, collector_number and the six
//! prices). The newest dated folder is used. Loaded lazily, once per process, on the first price
//! lookup; indexed by Scryfall id and by card name.

use crate::price::PrintPrice;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// One line of prices.jsonl.
#[derive(Debug, Deserialize)]
struct Row {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    set: String,
    #[serde(default)]
    collector_number: String,
    #[serde(default)]
    usd: Option<serde_json::Value>,
    #[serde(default)]
    usd_foil: Option<serde_json::Value>,
    #[serde(default)]
    usd_etched: Option<serde_json::Value>,
    #[serde(default)]
    eur: Option<serde_json::Value>,
    #[serde(default)]
    eur_foil: Option<serde_json::Value>,
    #[serde(default)]
    tix: Option<serde_json::Value>,
}

fn money(v: &Option<serde_json::Value>) -> Option<f64> {
    match v {
        Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

/// A loaded snapshot.
pub struct Snapshot {
    /// Folder name, the local date of the download ("2026-12-09").
    pub date: String,
    prints: Vec<PrintPrice>,
    by_id: HashMap<String, u32>,
    /// Card name (lowercase) -> rows, in file order.
    by_name: HashMap<String, Vec<u32>>,
}

/// `$XDG_DATA_HOME/mtgcat/prices` (`~/.local/share/mtgcat/prices`).
pub fn default_prices_dir() -> PathBuf {
    crate::catalog::index::default_data_dir().join("prices")
}

fn is_date_dir(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// The newest `YYYY-MM-DD` folder under `root` that has a prices.jsonl.
pub fn newest_snapshot_dir(root: &Path) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;
    for e in std::fs::read_dir(root).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !is_date_dir(&name) || !e.path().join("prices.jsonl").is_file() {
            continue;
        }
        if best.as_ref().is_none_or(|(d, _)| name > *d) {
            best = Some((name, e.path()));
        }
    }
    best
}

impl Snapshot {
    /// Load `dir/prices.jsonl` (folder name = date).
    pub fn load(dir: &Path) -> std::io::Result<Snapshot> {
        let date = dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let f = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(dir.join("prices.jsonl"))?);
        let mut prints = Vec::with_capacity(128 * 1024);
        let mut names: Vec<String> = Vec::with_capacity(128 * 1024);
        for line in f.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let Ok(r) = serde_json::from_str::<Row>(&line) else { continue };
            names.push(r.name.to_lowercase());
            prints.push(PrintPrice {
                id: r.id,
                set: r.set,
                collector_number: r.collector_number,
                usd: money(&r.usd),
                usd_foil: money(&r.usd_foil),
                usd_etched: money(&r.usd_etched),
                eur: money(&r.eur),
                eur_foil: money(&r.eur_foil),
                tix: money(&r.tix),
            });
        }
        let mut by_id = HashMap::with_capacity(prints.len());
        let mut by_name: HashMap<String, Vec<u32>> = HashMap::with_capacity(prints.len() / 2);
        for (i, (p, n)) in prints.iter().zip(names).enumerate() {
            by_id.insert(p.id.clone(), i as u32);
            by_name.entry(n).or_default().push(i as u32);
        }
        Ok(Snapshot { date, prints, by_id, by_name })
    }

    pub fn len(&self) -> usize {
        self.prints.len()
    }

    /// That printing, if the snapshot has it.
    pub fn print(&self, id: &str) -> Option<Vec<PrintPrice>> {
        self.by_id.get(id).map(|&i| vec![self.prints[i as usize].clone()])
    }

    /// Every printing of the card with this exact name (case-insensitive), in file order.
    /// None when the name is not in the snapshot.
    pub fn by_name(&self, name: &str) -> Option<Vec<PrintPrice>> {
        self.by_name.get(&name.to_lowercase()).map(|v| v.iter().map(|&i| self.prints[i as usize].clone()).collect())
    }
}
