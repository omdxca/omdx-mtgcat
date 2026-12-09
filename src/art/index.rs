// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! The on-disk picture index (~/.local/share/mtgcat/art/):
//!
//! - `art-v1.bin`   header + one fixed-size record per image: coarse features,
//!                  offset and count of its keypoints in `art-v1.kp`
//! - `art-v1.kp`    keypoints (position + 256-bit descriptor, 36 bytes each),
//!                  read on demand for the shortlisted candidates only
//! - `art-v1.cards.jsonl`  card identity per record (name, face, oracle id,
//!                  Scryfall printing id, set, collector number)
//! - `art-v1.meta.json`    counts, settings, source and build time (written last)
//!
//! Built from Scryfall small images fetched by scripts/fetch-scryfall-images.sh;
//! a query never decodes a JPEG.

use super::features::{self, Coarse, COARSE_BYTES};
use super::keypoints::{self, Keypoints, KP_BYTES};
use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

pub const SCHEMA: u32 = 1;
const MAGIC: &[u8; 8] = b"MTGART1\0";
const REC: usize = COARSE_BYTES + 8 + 4;
pub const DEFAULT_KEYPOINTS: usize = 300;
pub const DEFAULT_BULK: &str = "unique_artwork";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtCard {
    /// Card name as Scryfall writes it ("Fire // Ice").
    pub name: String,
    /// Face shown on the image, for cards with one image per face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(default)]
    pub oracle_id: String,
    /// Scryfall id of the printing whose image was indexed.
    pub scryfall_id: String,
    pub set: String,
    pub collector_number: String,
    pub file: String,
    /// Scryfall illustration id (same art = same id).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub illustration_id: String,
    /// Other printings with the same illustration ("set #number"); None = not known
    /// (no default_cards data at build time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prints: Option<Vec<String>>,
}

impl ArtCard {
    /// "mh3 #71"
    pub fn print_ref(&self) -> super::PrintRef {
        super::PrintRef { id: self.scryfall_id.clone(), name: self.name.clone(), set: self.set.clone(), collector_number: self.collector_number.clone() }
    }
    pub fn print_label(&self) -> String {
        format!("{} #{}", self.set, self.collector_number)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub schema: u32,
    /// Scryfall bulk the images came from (unique_artwork or default_cards).
    #[serde(default)]
    pub bulk: String,
    /// Whether other printings of each illustration were known at build time.
    #[serde(default)]
    pub printings_known: bool,
    pub count: usize,
    pub keypoints_max: usize,
    pub keypoints_total: u64,
    pub skipped: usize,
    pub images: String,
    pub manifest: String,
    pub built_at: u64,
    pub build_secs: f64,
}

pub fn index_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("art")
}
pub fn images_dir(data_dir: &Path, bulk: &str) -> PathBuf {
    data_dir.join(format!("images/{bulk}/small"))
}
pub fn manifest_path(data_dir: &Path, bulk: &str) -> PathBuf {
    data_dir.join(format!("images/{bulk}-small.tsv"))
}
pub fn bulk_path(data_dir: &Path, bulk: &str) -> PathBuf {
    data_dir.join(format!("images/{bulk}.jsonl"))
}

pub fn missing_help(data_dir: &Path) -> String {
    format!(
        "no picture index in {}.\n  1. download the Scryfall small images: scripts/fetch-scryfall-images.sh  (about 600 MB, into {})\n  2. build the index: mtgcat index build\n  (every printing instead of one per artwork: scripts/fetch-scryfall-images.sh -b default_cards, then mtgcat index build --bulk default_cards)",
        index_dir(data_dir).display(),
        data_dir.join("images").display()
    )
}

/// Feature extraction for one whole-card image (any size).
pub fn card_features(card: &image::RgbImage, max_kp: usize) -> (Coarse, Keypoints) {
    let std = features::standardize(card);
    let c = features::coarse(&std);
    let k = keypoints::extract(&keypoints::prepare(&image::imageops::grayscale(&std)), max_kp);
    (c, k)
}

#[derive(Deserialize)]
struct BulkFace {
    name: String,
    #[serde(default)]
    oracle_id: Option<String>,
    #[serde(default)]
    illustration_id: Option<String>,
}
#[derive(Deserialize)]
struct BulkCard {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    set: String,
    #[serde(default)]
    collector_number: String,
    #[serde(default)]
    illustration_id: Option<String>,
    #[serde(default)]
    oracle_id: Option<String>,
    #[serde(default)]
    layout: String,
    #[serde(default)]
    image_uris: Option<serde_json::Value>,
    #[serde(default)]
    card_faces: Vec<BulkFace>,
}

struct BulkInfo {
    name: String,
    oracle_id: String,
    layout: String,
    set: String,
    collector_number: String,
    /// Illustration id per image face (one entry for single-image cards).
    illustrations: Vec<String>,
    /// Face names and oracle ids when each face has its own image.
    image_faces: Vec<(String, Option<String>)>,
}

fn read_bulk(path: &Path) -> Result<HashMap<String, BulkInfo>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    Ok(text
        .par_lines()
        .filter_map(|l| serde_json::from_str::<BulkCard>(l.trim_end_matches(',')).ok())
        .map(|c| {
            let per_face = c.image_uris.is_none() && !c.card_faces.is_empty();
            let illustrations = if per_face {
                c.card_faces.iter().map(|f| f.illustration_id.clone().unwrap_or_default()).collect()
            } else {
                vec![c.illustration_id.clone().or_else(|| c.card_faces.first().and_then(|f| f.illustration_id.clone())).unwrap_or_default()]
            };
            let info = BulkInfo {
                name: c.name,
                oracle_id: c.oracle_id.clone().or_else(|| c.card_faces.first().and_then(|f| f.oracle_id.clone())).unwrap_or_default(),
                layout: c.layout,
                set: c.set,
                collector_number: c.collector_number,
                illustrations,
                image_faces: if per_face { c.card_faces.into_iter().map(|f| (f.name, f.oracle_id)).collect() } else { Vec::new() },
            };
            (c.id, info)
        })
        .collect())
}

/// illustration id -> every printing showing it ("set #number"), from a
/// default_cards (every printing) bulk file.
fn printings(bulk: &HashMap<String, BulkInfo>) -> HashMap<String, Vec<String>> {
    let mut m: HashMap<String, Vec<String>> = HashMap::new();
    for b in bulk.values().filter(|b| !SKIP_LAYOUTS.contains(&b.layout.as_str())) {
        for il in b.illustrations.iter().filter(|i| !i.is_empty()) {
            let label = format!("{} #{}", b.set, b.collector_number);
            let v = m.entry(il.clone()).or_default();
            if !v.contains(&label) {
                v.push(label);
            }
        }
    }
    for v in m.values_mut() {
        v.sort();
    }
    m
}

pub struct BuildOpts {
    pub data_dir: PathBuf,
    /// unique_artwork or default_cards (only used for the meta file and printings lookup).
    pub bulk_name: String,
    pub images: PathBuf,
    pub manifest: PathBuf,
    pub bulk: PathBuf,
    pub keypoints: usize,
    pub quiet: bool,
}

/// Layouts left out: art-series cards repeat the art of a real card under another name.
const SKIP_LAYOUTS: &[&str] = &["art_series"];

pub fn build(o: &BuildOpts) -> Result<Meta> {
    let t0 = Instant::now();
    let man = File::open(&o.manifest).with_context(|| format!("{}\n{}", o.manifest.display(), missing_help(&o.data_dir)))?;
    let bulk = if o.bulk.exists() {
        read_bulk(&o.bulk)?
    } else {
        eprintln!("mtgcat: warning: {} not found; names come from the manifest and art-series cards are not filtered", o.bulk.display());
        HashMap::new()
    };
    // Other printings of each illustration: from the default_cards bulk file, which is the
    // build source itself for a default_cards index, or sits next to unique_artwork.jsonl
    // when every printing was fetched too.
    let all_prints_path = bulk_path(&o.data_dir, "default_cards");
    let prints = if o.bulk_name == "default_cards" && !bulk.is_empty() {
        Some(printings(&bulk))
    } else if all_prints_path.exists() {
        if !o.quiet {
            eprintln!("mtgcat: reading other printings from {}", all_prints_path.display());
        }
        Some(printings(&read_bulk(&all_prints_path)?))
    } else {
        None
    };
    let mut todo: Vec<ArtCard> = Vec::new();
    let mut skipped = 0usize;
    for line in BufReader::new(man).lines() {
        let line = line?;
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 7 || f[0] == "file" {
            continue;
        }
        let face_i: usize = f[3].parse().unwrap_or(0);
        let b = bulk.get(f[2]);
        if b.is_some_and(|b| SKIP_LAYOUTS.contains(&b.layout.as_str())) {
            skipped += 1;
            continue;
        }
        let (face, face_oracle) = match b.and_then(|b| b.image_faces.get(face_i)) {
            Some((n, oid)) => (Some(n.clone()), oid.clone()),
            None => (None, None),
        };
        let illustration_id = b.and_then(|b| b.illustrations.get(face_i).or(b.illustrations.first())).cloned().unwrap_or_default();
        let me = format!("{} #{}", f[5], f[6]);
        let others = prints.as_ref().map(|p| p.get(&illustration_id).map(|v| v.iter().filter(|l| **l != me).cloned().collect()).unwrap_or_default());
        todo.push(ArtCard {
            illustration_id,
            prints: others,
            name: b.map(|b| b.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| f[4].to_string()),
            face,
            oracle_id: face_oracle.or_else(|| b.map(|b| b.oracle_id.clone())).unwrap_or_default(),
            scryfall_id: f[2].to_string(),
            set: f[5].to_string(),
            collector_number: f[6].to_string(),
            file: f[0].to_string(),
        });
    }
    if todo.is_empty() {
        bail!("the manifest {} lists no images\n{}", o.manifest.display(), missing_help(&o.data_dir));
    }
    let total = todo.len();
    let done = AtomicUsize::new(0);
    let tty = !o.quiet;
    let is_term = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let feats: Vec<Option<(Coarse, Keypoints)>> = todo
        .par_iter()
        .map(|c| {
            let r = image::open(o.images.join(&c.file)).ok().map(|img| card_features(&img.to_rgb8(), o.keypoints));
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if tty && is_term && (n % 500 == 0 || n == total) {
                eprint!("\rmtgcat: indexed {n}/{total} images ({:.0}s)", t0.elapsed().as_secs_f64());
            } else if tty && !is_term && (n % (total / 10).max(1) == 0 || n == total) {
                eprintln!("mtgcat: indexed {n}/{total} images ({:.0}s)", t0.elapsed().as_secs_f64());
            }
            r
        })
        .collect();
    if tty && is_term {
        eprintln!();
    }
    let dir = index_dir(&o.data_dir);
    std::fs::create_dir_all(&dir)?;
    let tmp = |n: &str| dir.join(format!("{n}.tmp"));
    let mut bin = BufWriter::new(File::create(tmp("art-v1.bin"))?);
    let mut kp = BufWriter::new(File::create(tmp("art-v1.kp"))?);
    let mut cards = BufWriter::new(File::create(tmp("art-v1.cards.jsonl"))?);
    let kept: Vec<(&ArtCard, &(Coarse, Keypoints))> = todo.iter().zip(&feats).filter_map(|(c, f)| f.as_ref().map(|f| (c, f))).collect();
    let missing = total - kept.len();
    bin.write_all(MAGIC)?;
    bin.write_all(&(kept.len() as u32).to_le_bytes())?;
    bin.write_all(&(o.keypoints as u32).to_le_bytes())?;
    let (mut off, mut kp_total) = (0u64, 0u64);
    let mut buf = Vec::with_capacity(REC);
    let mut kbuf = Vec::new();
    for (c, (co, k)) in &kept {
        buf.clear();
        co.to_bytes(&mut buf);
        buf.extend_from_slice(&off.to_le_bytes());
        buf.extend_from_slice(&(k.len() as u32).to_le_bytes());
        bin.write_all(&buf)?;
        kbuf.clear();
        k.to_bytes(&mut kbuf);
        kp.write_all(&kbuf)?;
        off += kbuf.len() as u64;
        kp_total += k.len() as u64;
        serde_json::to_writer(&mut cards, c)?;
        cards.write_all(b"\n")?;
    }
    bin.flush()?;
    kp.flush()?;
    cards.flush()?;
    drop((bin, kp, cards));
    let meta = Meta {
        schema: SCHEMA,
        bulk: o.bulk_name.clone(),
        printings_known: prints.is_some(),
        count: kept.len(),
        keypoints_max: o.keypoints,
        keypoints_total: kp_total,
        skipped: skipped + missing,
        images: o.images.display().to_string(),
        manifest: o.manifest.display().to_string(),
        built_at: crate::output::now_ts() as u64,
        build_secs: (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    };
    // Remove the old meta first so a crash in between never pairs it with new data files.
    let _ = std::fs::remove_file(dir.join("art-v1.meta.json"));
    for n in ["art-v1.bin", "art-v1.kp", "art-v1.cards.jsonl"] {
        std::fs::rename(tmp(n), dir.join(n))?;
    }
    std::fs::write(tmp("art-v1.meta.json"), serde_json::to_string_pretty(&meta)?)?;
    std::fs::rename(tmp("art-v1.meta.json"), dir.join("art-v1.meta.json"))?;
    if missing > 0 && !o.quiet {
        eprintln!("mtgcat: {missing} images listed in the manifest were missing or unreadable (re-run the fetch script, then this)");
    }
    Ok(meta)
}

pub fn read_meta(data_dir: &Path) -> Option<Meta> {
    let s = std::fs::read_to_string(index_dir(data_dir).join("art-v1.meta.json")).ok()?;
    serde_json::from_str(&s).ok()
}

/// A loaded index: coarse features and identities in memory, keypoints on disk.
pub struct ArtIndex {
    pub meta: Meta,
    pub cards: Vec<ArtCard>,
    pub coarse: Vec<Coarse>,
    /// "set #number" of every indexed image.
    pub labels: std::collections::HashSet<String>,
    kp_at: Vec<(u64, u32)>,
    kp_file: File,
}

impl ArtIndex {
    pub fn load(data_dir: &Path) -> Result<ArtIndex> {
        let dir = index_dir(data_dir);
        let meta = match read_meta(data_dir) {
            Some(m) if m.schema == SCHEMA => m,
            Some(m) => bail!("the picture index in {} is schema {} (this mtgcat needs {SCHEMA}); run `mtgcat index build`", dir.display(), m.schema),
            None => bail!("{}", missing_help(data_dir)),
        };
        let bin = std::fs::read(dir.join("art-v1.bin")).context("read art-v1.bin")?;
        if bin.len() < 16 || &bin[..8] != MAGIC {
            bail!("{} is not a picture index; run `mtgcat index build`", dir.join("art-v1.bin").display());
        }
        let n = u32::from_le_bytes(bin[8..12].try_into().unwrap()) as usize;
        if bin.len() != 16 + n * REC || n != meta.count {
            bail!("the picture index in {} is incomplete; run `mtgcat index build`", dir.display());
        }
        let mut coarse = Vec::with_capacity(n);
        let mut kp_at = Vec::with_capacity(n);
        for r in bin[16..].chunks_exact(REC) {
            coarse.push(Coarse::from_bytes(&r[..COARSE_BYTES]));
            kp_at.push((u64::from_le_bytes(r[COARSE_BYTES..COARSE_BYTES + 8].try_into().unwrap()), u32::from_le_bytes(r[COARSE_BYTES + 8..].try_into().unwrap())));
        }
        let cards: Vec<ArtCard> = BufReader::new(File::open(dir.join("art-v1.cards.jsonl"))?)
            .lines()
            .map(|l| Ok(serde_json::from_str(&l?)?))
            .collect::<Result<_>>()?;
        if cards.len() != n {
            bail!("the picture index in {} is inconsistent; run `mtgcat index build`", dir.display());
        }
        let kp_file = File::open(dir.join("art-v1.kp"))?;
        let labels = cards.iter().map(|c| c.print_label()).collect();
        Ok(ArtIndex { meta, cards, coarse, labels, kp_at, kp_file })
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }

    pub fn keypoints(&self, i: usize) -> Result<Keypoints> {
        let (off, n) = self.kp_at[i];
        let mut b = vec![0u8; n as usize * KP_BYTES];
        self.kp_file.read_exact_at(&mut b, off)?;
        Ok(Keypoints::from_bytes(&b))
    }

    /// Sizes of the files on disk, in bytes.
    pub fn disk_bytes(data_dir: &Path) -> u64 {
        let dir = index_dir(data_dir);
        ["art-v1.bin", "art-v1.kp", "art-v1.cards.jsonl", "art-v1.meta.json"].iter().filter_map(|n| std::fs::metadata(dir.join(n)).ok()).map(|m| m.len()).sum()
    }
}
