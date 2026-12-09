// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! `mtgcat index eval`: run the picture matcher over recorded camera frames,
//! the synthetic photos and Scryfall stills in samples/, plus the prototype's
//! perturbations (corner jitter, rotation, synthetic glare) and a no-card
//! control, and print accuracy, margins and timings per group.

use super::{ArtIndex, ArtMatch, MatchConfig};
use crate::vision::detect::{self, DetectConfig, CARD_ASPECT};
use crate::vision::warp::{self, Orient};
use crate::vision::Quad;
use anyhow::{Context, Result};
use image::{Rgb, RgbImage};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct EvalOpts {
    /// Directory the query paths are relative to (the repo with samples/).
    pub root: PathBuf,
    pub queries: PathBuf,
    pub trials: usize,
    pub cfg: MatchConfig,
    pub verbose: bool,
}

struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
}

fn jitter(q: &Quad, frac: f32, rng: &mut Rng) -> Quad {
    let w = ((q[1].0 - q[0].0).powi(2) + (q[1].1 - q[0].1).powi(2)).sqrt();
    let h = ((q[3].0 - q[0].0).powi(2) + (q[3].1 - q[0].1).powi(2)).sqrt();
    q.map(|p| (p.0 + rng.range(-frac, frac) * w, p.1 + rng.range(-frac, frac) * h))
}

fn rotate(q: &Quad, deg: f32) -> Quad {
    let (cx, cy) = (q.iter().map(|p| p.0).sum::<f32>() / 4.0, q.iter().map(|p| p.1).sum::<f32>() / 4.0);
    let (s, c) = deg.to_radians().sin_cos();
    q.map(|p| (cx + (p.0 - cx) * c - (p.1 - cy) * s, cy + (p.0 - cx) * s + (p.1 - cy) * c))
}

/// Port of the prototype's glare: a bright elliptical hotspot plus a diagonal sheen.
fn glare(img: &RgbImage, rng: &mut Rng) -> RgbImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (cx, cy) = (rng.range(0.2, 0.8) * w, rng.range(0.2, 0.8) * h);
    let (sx, sy) = (rng.range(0.12, 0.3) * w, rng.range(0.08, 0.2) * h);
    let t = rng.range(0.2, 0.8);
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let mut a = (-(((xf - cx) / sx).powi(2) + ((yf - cy) / sy).powi(2))).exp() * 0.8;
        let d = (xf / w + yf / h * 0.6) - t * 1.6;
        a = (a + 0.35 * (-(d / 0.08).powi(2)).exp()).clamp(0.0, 0.95);
        Rgb(img.get_pixel(x, y).0.map(|v| (v as f32 * (1.0 - a) + 255.0 * a) as u8))
    })
}

fn name_ok(c: &super::ArtCard, expected: &str) -> bool {
    let e = expected.to_lowercase();
    c.name.to_lowercase() == e || c.face.as_deref().is_some_and(|f| f.to_lowercase() == e) || c.name.split(" // ").any(|p| p.to_lowercase() == e)
}

#[derive(Default)]
struct Group {
    n: usize,
    top1: usize,
    accepted_ok: usize,
    false_accepts: usize,
    in_shortlist: usize,
    true_inl: Vec<u32>,
    wrong_inl: Vec<u32>,
    lead: Vec<f32>,
    ms: Vec<f64>,
    coarse_ms: Vec<f64>,
    rerank_ms: Vec<f64>,
    fails: Vec<String>,
}

fn med<T: Copy + PartialOrd>(v: &[T]) -> Option<T> {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s.get(s.len() / 2).copied()
}

impl Group {
    fn add(&mut self, ix: &ArtIndex, m: &ArtMatch, expected: Option<&str>, label: &str) {
        self.n += 1;
        self.ms.push(m.ms());
        self.coarse_ms.push(m.coarse_ms);
        self.rerank_ms.push(m.rerank_ms);
        let Some(exp) = expected else {
            // no-card control: any accept is false
            self.wrong_inl.push(m.inliers());
            if m.accepted {
                self.false_accepts += 1;
                self.fails.push(format!("{label}: accepted {:?} with {} inliers", m.best().map(|c| &ix.cards[c.idx].name), m.inliers()));
            }
            return;
        };
        let ok = m.best().is_some_and(|c| name_ok(&ix.cards[c.idx], exp));
        let t = m.candidates.iter().filter(|c| name_ok(&ix.cards[c.idx], exp)).map(|c| c.inliers).max();
        let w = m.candidates.iter().filter(|c| !name_ok(&ix.cards[c.idx], exp)).map(|c| c.inliers).max().unwrap_or(0);
        if t.is_some() {
            self.in_shortlist += 1;
            self.true_inl.push(t.unwrap());
            if w > 0 {
                self.lead.push(t.unwrap() as f32 / w as f32);
            } else {
                self.lead.push(f32::INFINITY);
            }
        }
        self.wrong_inl.push(w);
        if ok {
            self.top1 += 1;
            if m.accepted {
                self.accepted_ok += 1;
            }
        } else {
            if m.accepted {
                self.false_accepts += 1;
            }
            self.fails.push(format!(
                "{label}: expected {exp:?}, got {:?} ({} inliers{}), true {}",
                m.best().map(|c| &ix.cards[c.idx].name),
                m.inliers(),
                if m.accepted { ", ACCEPTED" } else { "" },
                t.map_or("not in shortlist".to_string(), |t| format!("{t} inliers"))
            ));
        }
    }
    fn line(&self, name: &str) -> String {
        let pct = |a: usize| if self.n > 0 { 100.0 * a as f64 / self.n as f64 } else { 0.0 };
        let mean = |v: &[f64]| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
        let lead = med(&self.lead).map_or("-".to_string(), |l| if l.is_finite() { format!("{l:.1}x") } else { "inf".into() });
        format!(
            "{name:<24} {:>4} {:>6.1}% {:>6.1}% {:>5} {:>6.1}% {:>6} {:>6} {:>6} {:>7} {:>7.0} {:>6.0} {:>6.0}",
            self.n,
            pct(self.top1),
            pct(self.accepted_ok),
            self.false_accepts,
            pct(self.in_shortlist),
            med(&self.true_inl).map_or("-".into(), |v| v.to_string()),
            self.true_inl.iter().min().map_or("-".into(), |v| v.to_string()),
            self.wrong_inl.iter().max().map_or("-".into(), |v| v.to_string()),
            lead,
            med(&self.ms).unwrap_or(0.0),
            mean(&self.coarse_ms),
            mean(&self.rerank_ms),
        )
    }
}

struct Query {
    path: String,
    quad: Option<Quad>,
    name: Option<String>,
}

fn parse_queries(text: &str) -> Vec<Query> {
    let mut out = Vec::new();
    for l in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() >= 2 && f[1] == "none" {
            out.push(Query { path: f[0].into(), quad: None, name: None });
            continue;
        }
        if f.len() < 6 {
            continue;
        }
        let p: Vec<(f32, f32)> = f[1..5].iter().filter_map(|c| c.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))).collect();
        if p.len() == 4 {
            out.push(Query { path: f[0].into(), quad: Some([p[0], p[1], p[2], p[3]]), name: Some(f[5].into()) });
        }
    }
    out
}

fn locate(img: &RgbImage) -> Option<Quad> {
    let ar = img.height() as f32 / img.width() as f32;
    if (ar / CARD_ASPECT - 1.0).abs() < 0.06 {
        let (w, h) = (img.width() as f32, img.height() as f32);
        return Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
    }
    detect::detect(img, &DetectConfig::default(), None).map(|d| d.quad)
}

const UPRIGHT: &[Orient] = &[Orient::Upright, Orient::Rot180];
const ALL: &[Orient] = &[Orient::Upright, Orient::Rot180, Orient::MirrorH, Orient::MirrorV];

pub fn run(ix: &ArtIndex, o: &EvalOpts) -> Result<String> {
    let text = std::fs::read_to_string(&o.queries).with_context(|| format!("read {}", o.queries.display()))?;
    let queries = parse_queries(&text);
    let mut g: BTreeMap<String, Group> = BTreeMap::new();
    let mut rng = Rng(0x5eed_1234_abcd_0001);
    let cfg = &o.cfg;
    let run_one = |g: &mut BTreeMap<String, Group>, group: &str, card: &RgbImage, orients: &[Orient], expected: Option<&str>, label: String| {
        let (_, m) = ix.query_oriented(card, orients, cfg);
        if o.verbose {
            eprintln!("{group:<16} {label:<40} best {:?} inliers {} runner-up {} {}", m.best().map(|c| &ix.cards[c.idx].name), m.inliers(), m.runner_up, if m.accepted { "ACCEPT" } else { "" });
        }
        g.entry(group.to_string()).or_default().add(ix, &m, expected, &label);
    };
    let mut skipped = Vec::new();
    for q in &queries {
        let Ok(img) = image::open(o.root.join(&q.path)) else {
            skipped.push(q.path.clone());
            continue;
        };
        let img = img.to_rgb8();
        let file = Path::new(&q.path).file_name().unwrap().to_string_lossy().to_string();
        let Some(quad) = q.quad else {
            // No card: random card-sized crops, plus whatever the detector finds.
            let (w, h) = (img.width() as f32, img.height() as f32);
            for i in 0..6 {
                let ch = rng.range(450.0, 800.0).min(h - 1.0);
                let cw = ch * 0.716;
                let (x, y) = (rng.range(0.0, w - cw), rng.range(0.0, h - ch));
                let c: Quad = [(x, y), (x + cw, y), (x + cw, y + ch), (x, y + ch)];
                if let Some(card) = warp::warp_card(&img, &c) {
                    run_one(&mut g, "no-card crops", &card, UPRIGHT, None, format!("{file} crop{i}"));
                }
            }
            if let Some(d) = detect::detect(&img, &DetectConfig::default(), None) {
                if let Some(card) = warp::warp_card(&img, &d.quad) {
                    run_one(&mut g, "no-card crops", &card, UPRIGHT, None, format!("{file} detector"));
                }
            }
            continue;
        };
        let name = q.name.as_deref();
        if let Some(card) = warp::warp_card(&img, &quad) {
            run_one(&mut g, "camera: hand corners", &card, UPRIGHT, name, file.clone());
            for i in 0..o.trials {
                if let Some(c) = warp::warp_card(&img, &jitter(&quad, 0.03, &mut rng)) {
                    run_one(&mut g, "camera: jitter 3%", &c, UPRIGHT, name, format!("{file} #{i}"));
                }
                let gl = glare(&card, &mut rng);
                run_one(&mut g, "camera: glare", &gl, UPRIGHT, name, format!("{file} #{i}"));
                if let Some(c) = warp::warp_card(&img, &jitter(&quad, 0.03, &mut rng)) {
                    let c = glare(&c, &mut rng);
                    run_one(&mut g, "camera: glare+jitter", &c, UPRIGHT, name, format!("{file} #{i}"));
                }
            }
            for deg in [-5.0, -3.0, 3.0, 5.0] {
                if let Some(c) = warp::warp_card(&img, &rotate(&quad, deg)) {
                    run_one(&mut g, "camera: rotated 3-5deg", &c, UPRIGHT, name, format!("{file} {deg}"));
                }
            }
        }
        match detect::detect(&img, &DetectConfig::default(), None).and_then(|d| warp::warp_card(&img, &d.quad)) {
            Some(card) => run_one(&mut g, "camera: mtgcat detector", &card, UPRIGHT, name, file.clone()),
            None => g.entry("camera: mtgcat detector".into()).or_default().fails.push(format!("{file}: detector found no card")),
        }
    }
    // Synthetic photos and Scryfall stills (names from samples/scryfall/expected.tsv).
    let exp_path = o.root.join("samples/scryfall/expected.tsv");
    let expected: BTreeMap<String, String> = std::fs::read_to_string(&exp_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 2).then(|| (f[0].to_string(), f[1].to_string()))
        })
        .collect();
    let mut dirs: Vec<(String, PathBuf)> = vec![("scryfall stills".into(), o.root.join("samples/scryfall"))];
    if let Ok(rd) = std::fs::read_dir(o.root.join("samples/synthetic")) {
        let mut v: Vec<_> = rd.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| (format!("synthetic: {}", e.file_name().to_string_lossy()), e.path())).collect();
        v.sort();
        dirs.extend(v);
    }
    for (group, dir) in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jpg" || x == "png")).collect();
        files.sort();
        for f in files {
            let fname = f.file_name().unwrap().to_string_lossy().to_string();
            let Some(name) = expected.get(&fname) else { continue };
            let Ok(img) = image::open(&f) else { continue };
            let img = img.to_rgb8();
            match locate(&img).and_then(|q| warp::warp_card(&img, &q)) {
                Some(card) => run_one(&mut g, &group, &card, ALL, Some(name), fname),
                None => {
                    let e = g.entry(group.clone()).or_default();
                    e.n += 1;
                    e.fails.push(format!("{fname}: detector found no card"));
                }
            }
        }
    }
    let mut s = String::new();
    s.push_str(&format!(
        "picture index: {} images, {} keypoints max per image; shortlist {}, query keypoints {}, accept >= {} inliers and >= {}x the runner-up\n\n",
        ix.len(),
        ix.meta.keypoints_max,
        cfg.shortlist,
        cfg.query_keypoints,
        cfg.min_inliers,
        cfg.ratio
    ));
    s.push_str(&format!(
        "{:<24} {:>4} {:>7} {:>7} {:>5} {:>7} {:>6} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6}\n",
        "group", "n", "top-1", "accept", "false", "in-K", "medTru", "minTru", "maxWr", "medLead", "med ms", "coarse", "rerank"
    ));
    for (k, v) in &g {
        s.push_str(&v.line(k));
        s.push('\n');
    }
    s.push_str("\n(top-1 = best image shows the right card; accept = top-1 and the accept rule passed; false = accepted a wrong card / any card in no-card crops;\n in-K = right card in the shortlist; medTru/minTru = inliers of the right card; maxWr = most inliers of any wrong card; medLead = right/best-wrong inliers; ms per query, all orientations tried)\n");
    let fails: Vec<String> = g.iter().flat_map(|(k, v)| v.fails.iter().map(move |f| format!("  [{k}] {f}"))).collect();
    if !fails.is_empty() {
        s.push_str("\nmisses:\n");
        s.push_str(&fails.join("\n"));
        s.push('\n');
    }
    if !skipped.is_empty() {
        s.push_str(&format!("\nskipped (not present): {}\n", skipped.join(", ")));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_file_parses() {
        let root = env!("CARGO_MANIFEST_DIR");
        let q = parse_queries(&std::fs::read_to_string(format!("{root}/tests/art-queries.tsv")).unwrap());
        assert!(q.len() >= 6);
        assert!(q.iter().any(|q| q.name.is_none()));
        assert!(q.iter().filter(|q| q.name.is_some()).all(|q| q.quad.is_some()));
    }

    #[test]
    fn perturbations_stay_near() {
        let q: Quad = [(0.0, 0.0), (630.0, 0.0), (630.0, 880.0), (0.0, 880.0)];
        let mut r = Rng(7);
        let j = jitter(&q, 0.03, &mut r);
        assert!(j.iter().zip(&q).all(|(a, b)| (a.0 - b.0).abs() <= 19.0 && (a.1 - b.1).abs() <= 27.0));
        let rr = rotate(&q, 90.0);
        assert!((rr[0].0 - 755.0).abs() < 1.0 && (rr[0].1 - 125.0).abs() < 1.0, "{rr:?}");
    }
}
