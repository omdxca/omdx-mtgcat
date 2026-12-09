// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! On-disk index: `names-v1.jsonl` (one CardEntry per line) and `meta.json`.
//! Written atomically (temp file + rename).

use super::{CardEntry, Catalog};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
pub const NAMES_FILE: &str = "names-v1.jsonl";
pub const META_FILE: &str = "meta.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub schema: u32,
    pub source: String,
    pub source_updated_at: String,
    /// Unix seconds.
    pub fetched_at: u64,
    pub count: usize,
    /// Cards carry their Scryfall page (`u`, v0.0.3+). Data without it is refetched by `data update`.
    #[serde(default)]
    pub links: bool,
}

pub fn default_data_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "mtgcat")
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".mtgcat"))
}

pub fn read_meta(dir: &Path) -> Option<Meta> {
    let s = std::fs::read_to_string(dir.join(META_FILE)).ok()?;
    serde_json::from_str(&s).ok()
}

pub fn load(dir: &Path) -> Result<Catalog> {
    let path = dir.join(NAMES_FILE);
    let f = std::fs::File::open(&path).with_context(|| format!("open {}", path.display()))?;
    let mut cards = Vec::with_capacity(40_000);
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let e: CardEntry = serde_json::from_str(&line).with_context(|| format!("{}:{}", path.display(), i + 1))?;
        cards.push(e);
    }
    Ok(Catalog::from_entries(cards))
}

fn write_atomic(path: &Path, f: impl FnOnce(&mut BufWriter<std::fs::File>) -> Result<()>) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let file = std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        let mut w = BufWriter::new(file);
        f(&mut w)?;
        w.flush()?;
        w.get_ref().sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save(dir: &Path, cards: &[CardEntry], meta: &Meta) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    write_atomic(&dir.join(NAMES_FILE), |w| {
        for c in cards {
            serde_json::to_writer(&mut *w, c)?;
            w.write_all(b"\n")?;
        }
        Ok(())
    })?;
    write_atomic(&dir.join(META_FILE), |w| {
        serde_json::to_writer_pretty(&mut *w, meta)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let cards = vec![
            CardEntry { name: "Fog".into(), oracle_id: "a".into(), faces: vec![], uri: None },
            CardEntry { name: "Fire // Ice".into(), oracle_id: "b".into(), faces: vec!["Fire".into(), "Ice".into()], uri: None },
        ];
        let meta = Meta { schema: SCHEMA, source: "test".into(), source_updated_at: "x".into(), fetched_at: 1, count: 2, links: true };
        save(d.path(), &cards, &meta).unwrap();
        let c = load(d.path()).unwrap();
        assert_eq!(c.cards, cards);
        assert_eq!(c.aliases.len(), 4);
        assert_eq!(read_meta(d.path()).unwrap().count, 2);
    }
}

pub fn save_meta_only(dir: &Path, meta: &Meta) -> Result<()> {
    write_atomic(&dir.join(META_FILE), |w| {
        serde_json::to_writer_pretty(&mut *w, meta)?;
        Ok(())
    })
}
