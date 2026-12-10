// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Settling ambiguous set results (`--set` with a picture match whose artwork several printings
//! share). The picture index can only say "one of these printings" (`set_candidates`); this module
//! looks at the card itself for what tells them apart, and only ever chooses among those
//! candidates:
//!
//! - **Collector line** (bottom left: `071/261 R` / `MH3 • EN`, or `0071` / `MH3 • EN` since 2023;
//!   `75/165` at the end of the copyright line on 2003-2014 frames): read with tesseract and
//!   matched against the candidates' printed set code and number. A partial read (only the number,
//!   only the set code) still rules candidates out. Only tried when the card is large enough in the
//!   frame for the 1.5 mm line to be legible (see [`MIN_CARD_PX_FOR_OCR`]).
//! - **Printing marks**: where two candidates' Scryfall images differ in one small place (a
//!   promo-pack planeswalker stamp, a prerelease date stamp, a symbol), the card is compared with
//!   both there. Pairs whose images differ all over (two scans of the same-looking card) or not at
//!   all say nothing.
//!
//! A printing is chosen only when every other candidate has been ruled out. A read that
//! contradicts every candidate changes nothing.

use super::index::ArtCard;
use image::{imageops, RgbImage};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Below this card height in the camera frame (pixels) the collector line is a few blurred pixels
/// high and tesseract reads nothing useful. Measured on synthetic camera images (v0.0.13): at
/// 540-680 px (blur sigma 1.4-2.2, where a C920 at the usual distance is) the line settled no card
/// and cost about 170 ms; at 700-850 px it settled 86 of 729 ambiguous cards, none wrong.
pub const MIN_CARD_PX_FOR_OCR: f32 = 700.0;

/// [`MIN_CARD_PX_FOR_OCR`], or `MTGCAT_COLLECTOR_MIN_PX` from the environment (for testing; 0 =
/// always try, a huge value = never).
pub fn min_card_px_for_ocr() -> f32 {
    std::env::var("MTGCAT_COLLECTOR_MIN_PX").ok().and_then(|v| v.parse().ok()).unwrap_or(MIN_CARD_PX_FOR_OCR)
}

// ---------------------------------------------------------------------------------------------
// Collector line text

/// What the collector line says, as far as it could be read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollectorRead {
    /// Collector number without leading zeros.
    pub number: Option<u32>,
    /// The set size after the slash ("071/261").
    pub total: Option<u32>,
    /// C, U, R, M, L, S, T.
    pub rarity: Option<char>,
    /// Set code, lowercase ("mh3").
    pub set: Option<String>,
    /// The words read, uppercase (for codes run into the language and artist: "MOMENRYAN").
    pub tokens: Vec<String>,
}

impl CollectorRead {
    pub fn is_empty(&self) -> bool {
        self.number.is_none() && self.set.is_none()
    }
}

const LANGS: &[&str] = &["EN", "DE", "FR", "IT", "ES", "SP", "PT", "JA", "JP", "KO", "RU", "ZHS", "ZHT", "CS", "CT", "PH", "LA"];

fn digits_only(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Parse the OCR text of the collector line (any of the formats in the module docs; the
/// copyright line of 2003-2014 frames too). Lines are separated by newlines.
pub fn parse_collector(text: &str) -> CollectorRead {
    let mut r = CollectorRead::default();
    let norm: String = text
        .to_uppercase()
        .chars()
        .map(|c| match c {
            '•' | '·' | '*' | '+' | '★' | '|' | ',' => ' ',
            c => c,
        })
        .collect();
    let lines: Vec<Vec<String>> = norm
        .lines()
        .map(|l| l.split(|c: char| c.is_whitespace()).filter(|t| !t.is_empty()).map(|t| t.trim_matches(|c: char| c == '.' || c == ':' || c == ';').to_string()).filter(|t| !t.is_empty()).collect())
        .collect();
    // Number with the set size: "071/261", "75/165", also "071 / 261".
    'outer: for toks in &lines {
        let joined = toks.join(" ").replace(" / ", "/").replace("/ ", "/").replace(" /", "/");
        for t in joined.split(' ') {
            if let Some((a, b)) = t.split_once('/') {
                let tail = b.chars().last().filter(|c| "CURMLST".contains(*c) && b.len() > 1);
                let b = b.trim_end_matches(|c: char| !c.is_ascii_digit());
                if digits_only(a) && digits_only(b) && a.len() <= 4 && b.len() <= 4 {
                    let (n, tot) = (a.parse::<u32>().unwrap_or(0), b.parse::<u32>().unwrap_or(0));
                    if n > 0 && tot > 0 && n <= tot * 2 {
                        r.number = Some(n);
                        r.total = Some(tot);
                        r.rarity = tail;
                        break 'outer;
                    }
                }
            }
        }
    }
    for toks in &lines {
        // Set code: a 2-5 character code right before a language code ("MH3 EN", "MH3-EN").
        for (i, t) in toks.iter().enumerate() {
            let (code, lang) = match t.split_once('-') {
                Some((c, l)) if LANGS.contains(&l) || (l.len() > 4 && l.starts_with("EN")) => (c.to_string(), true),
                _ => (t.clone(), toks.get(i + 1).is_some_and(|n| LANGS.contains(&n.as_str()))),
            };
            let lang = lang || toks.get(i + 1).is_some_and(|n| n.len() > 4 && n.starts_with("EN"));
            if lang && r.set.is_none() && (2..=5).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric()) && code.chars().any(|c| c.is_ascii_alphabetic()) {
                r.set = Some(code.to_lowercase());
            }
        }
        // Number alone on its line ("071", "0071 R", "206 U", "R 0071"): 3 digits (cards with a
        // lone number print it zero-padded; a lone "2" or "7" is noise from the copyright line),
        // or 4 with a leading zero, so years in the copyright line are not taken for numbers.
        if r.number.is_none() {
            // "C0268" (rarity run into the number, 2023+ frames)
            for t in toks {
                let mut ch = t.chars();
                if let Some(first) = ch.next() {
                    let rest: String = ch.collect();
                    // four digits only: "S2" in the copyright line noise of a 2015 card was read as
                    // number 2 and chose a wrong printing
                    if "CURMLST".contains(first) && digits_only(&rest) && rest.len() == 4 {
                        if let Ok(n) = rest.parse::<u32>() {
                            if n > 0 && toks.len() <= 2 {
                                r.number = Some(n);
                                r.rarity = Some(first);
                            }
                        }
                    }
                }
            }
        }
        if r.number.is_none() {
            let nums: Vec<&String> = toks.iter().filter(|t| digits_only(t) && (t.len() == 3 || (t.len() == 4 && t.starts_with('0')))).collect();
            let rest_ok = toks.iter().all(|t| digits_only(t) || (t.len() == 1 && t.chars().all(|c| c.is_ascii_alphabetic())));
            if nums.len() == 1 && rest_ok {
                if let Ok(n) = nums[0].parse::<u32>() {
                    if n > 0 {
                        r.number = Some(n);
                    }
                }
            }
        }
        if r.number.is_some() && r.rarity.is_none() {
            if let Some(t) = toks.iter().find(|t| t.len() == 1 && "CURMLST".contains(t.as_str())) {
                r.rarity = t.chars().next();
            }
        }
    }
    r.tokens = lines.into_iter().flatten().collect();
    r
}

// ---------------------------------------------------------------------------------------------
// Candidates

/// What a candidate printing shows on its collector line: (set code, number, suffix).
/// The List (`plst #MH3-71`) shows the original card's; promo printings (`pmh3 #71p`,
/// `pmh3 #71s`) show their parent set's code and the number without the letter.
pub fn printed_identity(label: &str) -> (String, Option<u32>) {
    let (set, cn) = label.split_once(" #").unwrap_or((label, ""));
    let set = set.to_lowercase();
    let lead_digits = |s: &str| -> Option<u32> {
        let d: String = s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        d.parse().ok()
    };
    if set == "plst" {
        if let Some((a, b)) = cn.split_once('-') {
            return (a.to_lowercase(), lead_digits(b));
        }
    }
    if set.len() == 4 && set.starts_with('p') && cn.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return (set[1..].to_string(), lead_digits(cn));
    }
    (set, lead_digits(cn))
}

fn fold(c: char) -> char {
    match c {
        'O' | 'Q' | 'D' | '0' => '0',
        'I' | 'L' | '1' => '1',
        'S' | '5' => '5',
        'B' | '8' => '8',
        'Z' | '2' => '2',
        'G' | '6' => '6',
        c => c,
    }
}

/// The read set code is this printed code, allowing the usual OCR confusions (O/0, I/1, S/5, B/8).
pub fn same_code(read: &str, printed: &str) -> bool {
    read.len() == printed.len() && read.to_uppercase().chars().zip(printed.to_uppercase().chars()).all(|(a, b)| fold(a) == fold(b))
}

/// The numbers, zero-padded to three digits or more, differ in exactly one digit.
fn one_digit_apart(a: u32, b: u32) -> bool {
    let (a, b) = (format!("{a:03}"), format!("{b:03}"));
    a.len() == b.len() && a.chars().zip(b.chars()).filter(|(x, y)| x != y).count() == 1
}

/// Which candidates the read allows: each read part (number, set code) must agree, and at least
/// one part must have been read. None when the read says nothing.
pub fn collector_allows(read: &CollectorRead, labels: &[String]) -> Option<Vec<bool>> {
    // A code run into the language and artist ("MOMENRYANVALLE"): the candidates' codes found so.
    let run_in: Vec<String> = if read.set.is_none() {
        labels
            .iter()
            .map(|l| printed_identity(l).0)
            .filter(|code| read.tokens.iter().any(|t| t.len() > code.len() + 2 && same_code(&t[..code.len()], code) && t[code.len()..].starts_with("EN")))
            .collect()
    } else {
        Vec::new()
    };
    if read.is_empty() && run_in.is_empty() {
        return None;
    }
    // A set code that is no candidate's ("M2", "M2Z" for MM2 in camera frames) was misread: a
    // number read with its set size ("004/249") still counts on its own.
    if read.set.is_some() && read.total.is_some() && !labels.iter().any(|l| same_code(read.set.as_deref().unwrap_or(""), &printed_identity(l).0)) {
        let number_only = CollectorRead { set: None, tokens: Vec::new(), ..read.clone() };
        return collector_allows(&number_only, labels);
    }
    // A number read alone (no set size, no set code) is easily one digit off ("254" for 234 on an
    // Arcane Signet with 34 candidates): it does not count when another candidate's number is one
    // digit away from it.
    let lone = read.total.is_none() && read.set.is_none() && run_in.is_empty();
    let number = read.number.filter(|&n| !lone || !labels.iter().filter_map(|l| printed_identity(l).1).any(|m| one_digit_apart(n, m)));
    if number.is_none() && read.set.is_none() && run_in.is_empty() {
        return None;
    }
    Some(
        labels
            .iter()
            .map(|l| {
                let (code, num) = printed_identity(l);
                let num_ok = number.map_or(true, |n| num == Some(n));
                let set_ok = match read.set.as_deref() {
                    Some(s) => same_code(s, &code),
                    None => run_in.is_empty() || run_in.contains(&code),
                };
                num_ok && set_ok
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------------------------
// Printing marks: localized differences between the candidates' images

const W: usize = 146;
const H: usize = 204;
/// Pixels from the card edge left out (outline errors make the edge unreliable).
const MARGIN: usize = 10;
const STRONG: f32 = 0.18;
const MODERATE: f32 = 0.09;
const MAX_MODERATE: f32 = 0.12;
const MIN_AREA: usize = 6;
/// Marks smaller than this (pixels of the 146x204 card, grown by one) are too small to trust:
/// The List's tiny corner icon was the one wrong call in testing.
const MIN_MARK: usize = 20;
const MAX_AREA: f32 = 0.06;
/// A candidate is ruled out when its error on the marks is this many times the other's.
const RATIO: f32 = 2.2;
const SHIFT: i32 = 2;
/// More candidates than this: no comparison (too many pairs; such groups are reprint sets).
pub const MAX_CANDIDATES: usize = 8;

type Plane = Vec<[f32; 3]>;

fn to_plane(img: &RgbImage) -> Plane {
    let s = imageops::resize(img, W as u32, H as u32, imageops::FilterType::Triangle);
    s.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect()
}

fn box3(a: &Plane) -> Plane {
    let mut out = vec![[0f32; 3]; W * H];
    for y in 0..H {
        for x in 0..W {
            let mut s = [0f32; 3];
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let yy = (y as i32 + dy).clamp(0, H as i32 - 1) as usize;
                    let xx = (x as i32 + dx).clamp(0, W as i32 - 1) as usize;
                    let p = a[yy * W + xx];
                    for k in 0..3 {
                        s[k] += p[k];
                    }
                }
            }
            out[y * W + x] = [s[0] / 9.0, s[1] / 9.0, s[2] / 9.0];
        }
    }
    out
}

fn inner(i: usize) -> bool {
    let (x, y) = (i % W, i / W);
    x >= MARGIN && x < W - MARGIN && y >= MARGIN && y < H - MARGIN
}

/// Where two candidate images differ in a few small places (the marks), or None when they differ
/// nowhere or all over.
fn pair_mask(a: &Plane, b: &Plane) -> Option<Vec<usize>> {
    let (ba, bb) = (box3(a), box3(b));
    let n_inner = (W - 2 * MARGIN) * (H - 2 * MARGIN);
    let mut strong = vec![false; W * H];
    let (mut n_strong, mut n_mod) = (0usize, 0usize);
    for i in 0..W * H {
        if !inner(i) {
            continue;
        }
        let d = (0..3).map(|k| (ba[i][k] - bb[i][k]).abs()).sum::<f32>() / 3.0;
        if d > STRONG {
            strong[i] = true;
            n_strong += 1;
        }
        if d > MODERATE {
            n_mod += 1;
        }
    }
    if n_strong < MIN_AREA || n_strong as f32 > MAX_AREA * n_inner as f32 || n_mod as f32 > MAX_MODERATE * n_inner as f32 {
        return None;
    }
    // grow by one pixel
    let mut m = Vec::new();
    for i in 0..W * H {
        if !inner(i) {
            continue;
        }
        let (x, y) = ((i % W) as i32, (i / W) as i32);
        let near = (-1..=1).any(|dy| (-1..=1).any(|dx| {
            let (xx, yy) = (x + dx, y + dy);
            xx >= 0 && yy >= 0 && (xx as usize) < W && (yy as usize) < H && strong[yy as usize * W + xx as usize]
        }));
        if near {
            m.push(i);
        }
    }
    (m.len() >= MIN_MARK).then_some(m)
}

/// The query shifted by (dx, dy) with its colours fitted to `c` (per channel gain and offset over
/// the inner card), as a plane.
fn fitted(q: &Plane, c: &Plane, dx: i32, dy: i32) -> Plane {
    let at = |i: usize| -> [f32; 3] {
        let (x, y) = ((i % W) as i32 - dx, (i / W) as i32 - dy);
        q[(y.clamp(0, H as i32 - 1) as usize) * W + x.clamp(0, W as i32 - 1) as usize]
    };
    let mut out = vec![[0f32; 3]; W * H];
    for k in 0..3 {
        let (mut sx, mut sy, mut sxx, mut sxy, mut n) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for i in (0..W * H).filter(|&i| inner(i)) {
            let (x, y) = (at(i)[k] as f64, c[i][k] as f64);
            sx += x;
            sy += y;
            sxx += x * x;
            sxy += x * y;
            n += 1.0;
        }
        let (mx, my) = (sx / n, sy / n);
        let vx = sxx / n - mx * mx;
        let g = if vx > 1e-6 { (sxy / n - mx * my) / vx } else { 1.0 };
        for (i, o) in out.iter_mut().enumerate() {
            o[k] = ((at(i)[k] as f64 - mx) * g + my) as f32;
        }
    }
    out
}

/// One candidate group's images and the marks between each pair (computed once per group).
pub struct Group {
    planes: Vec<Plane>,
    /// (i, j, mark pixels) for the pairs that differ in a few small places.
    pairs: Vec<(usize, usize, Vec<usize>)>,
}

impl Group {
    pub fn new(planes: Vec<Plane>) -> Group {
        let mut pairs = Vec::new();
        for i in 0..planes.len() {
            for j in i + 1..planes.len() {
                if let Some(m) = pair_mask(&planes[i], &planes[j]) {
                    pairs.push((i, j, m));
                }
            }
        }
        Group { planes, pairs }
    }

    /// Pairs that can be told apart by a mark.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn informative_pairs(&self) -> usize {
        self.pairs.len()
    }

    /// Candidates the marks rule out for this upright card.
    pub fn ruled_out(&self, card: &RgbImage) -> Vec<bool> {
        let n = self.planes.len();
        let mut out = vec![false; n];
        if self.pairs.is_empty() {
            return out;
        }
        let q = to_plane(card);
        // best error per (candidate, pair): the shift is chosen per candidate and pair
        let mut fits: Vec<Option<Vec<Plane>>> = vec![None; n];
        let err = |ci: usize, m: &[usize], fits: &mut Vec<Option<Vec<Plane>>>| -> f32 {
            let f = fits[ci].get_or_insert_with(|| {
                let mut v = Vec::new();
                for dy in -SHIFT..=SHIFT {
                    for dx in -SHIFT..=SHIFT {
                        v.push(fitted(&q, &self.planes[ci], dx, dy));
                    }
                }
                v
            });
            let c = &self.planes[ci];
            f.iter()
                .map(|qf| m.iter().map(|&i| (0..3).map(|k| (qf[i][k] - c[i][k]).abs()).sum::<f32>() / 3.0).sum::<f32>() / m.len().max(1) as f32)
                .fold(f32::MAX, f32::min)
        };
        for (i, j, m) in &self.pairs {
            let (ei, ej) = (err(*i, m, &mut fits), err(*j, m, &mut fits));
            if ei >= RATIO * ej {
                out[*i] = true;
            } else if ej >= RATIO * ei {
                out[*j] = true;
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Collector line OCR

/// The collector line regions of an upright 630x880 card, as fractions (x0, y0, x1, y1):
/// bottom left (2014+ frames) and bottom right (end of the copyright line, 2003-2014 frames).
pub const COLLECTOR_BOXES: [(f32, f32, f32, f32); 2] = [(0.03, 0.935, 0.47, 0.995), (0.55, 0.935, 0.97, 0.99)];

/// A taller band over the bottom left, in card fractions, read when the boxes above say nothing.
/// The card outline is sometimes off at the bottom: on a black-bordered card in front of a dark
/// table it can follow the inner frame and stop short of the collector line, or run past the card
/// (Ryan's MM2 Karn). The band reaches below the card for that; only the strict parts of what it
/// reads are used ([`strict_band_read`]).
pub const COLLECTOR_BAND: (f32, f32, f32, f32) = (-0.02, 0.86, 0.50, 1.07);

/// How far the card image given to [`read_collector`] reaches beyond the card outline on each
/// side, as a fraction of the card's width and height (so the band can look past the outline).
pub const COLLECTOR_PAD: f32 = 0.08;

/// Card fractions to fractions of an image padded by `pad` on each side.
fn padded(b: (f32, f32, f32, f32), pad: f32) -> (f32, f32, f32, f32) {
    let f = |v: f32| ((v + pad) / (1.0 + 2.0 * pad)).clamp(0.0, 1.0);
    (f(b.0), f(b.1), f(b.2), f(b.3))
}

/// OCR one region of the card: grey, scaled so a box of `COLLECTOR_BOXES`' height is 160 px,
/// dark text on light, stretched.
fn ocr_region(card: &RgbImage, b: (f32, f32, f32, f32), pad: f32) -> Option<String> {
    let target = 160.0 * (b.3 - b.1) / 0.06;
    let crop = crate::vision::warp::crop_frac(card, padded(b, pad));
    let g = imageops::grayscale(&crop);
    let scale = (target / g.height().max(1) as f32).clamp(1.0, 8.0);
    let mut g = imageops::resize(&g, (g.width() as f32 * scale) as u32, (g.height() as f32 * scale) as u32, imageops::FilterType::CatmullRom);
    let mean = g.pixels().map(|p| p[0] as u64).sum::<u64>() / (g.width() as u64 * g.height() as u64).max(1);
    if mean < 128 {
        imageops::invert(&mut g);
    }
    let mut v: Vec<u8> = g.pixels().map(|p| p[0]).collect();
    v.sort_unstable();
    let (lo, hi) = (v[v.len() / 50] as f32, v[v.len() - 1 - v.len() / 50] as f32);
    if hi - lo > 10.0 {
        for p in g.pixels_mut() {
            p[0] = (((p[0] as f32 - lo) / (hi - lo)).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    crate::read::tesseract::read_with(&g, 6, Some("0123456789/ABCDEFGHIJKLMNOPQRSTUVWXYZ-*.")).ok()
}

/// The left box's read with what the right box (the end of the 2003-2014 copyright line) adds. The
/// right box's number counts only with its set size: there "165" alone is the set size of
/// "75/165" (a Fifth Dawn card was taken for fdc #165).
pub fn merge_reads(left: CollectorRead, right: CollectorRead) -> CollectorRead {
    let right = strict_band_read(right);
    let mut r = left;
    if r.number.is_none() && right.number.is_some() {
        r.number = right.number;
        r.total = right.total;
        r.rarity = right.rarity;
    }
    if r.set.is_none() {
        r.set = right.set;
    }
    r
}

/// The strict parts of a read from [`COLLECTOR_BAND`]: the number only when its set size was read
/// with it ("004/249"; a lone digit there may be a loyalty or rules-text mark), and the set code
/// (it is only taken right before a language code anyway).
pub fn strict_band_read(r: CollectorRead) -> CollectorRead {
    let keep_number = r.total.is_some();
    CollectorRead { number: r.number.filter(|_| keep_number), total: r.total, rarity: r.rarity.filter(|_| keep_number), set: r.set, tokens: Vec::new() }
}

/// Read the collector line regions of an upright card image (any size; larger is better) that
/// reaches `pad` (a fraction of the card's size, e.g. [`COLLECTOR_PAD`]) beyond the card outline on
/// each side.
pub fn read_collector(card: &RgbImage, pad: f32) -> CollectorRead {
    let [left, right] = COLLECTOR_BOXES.map(|b| ocr_region(card, b, pad).unwrap_or_default());
    let text = format!("{left}\n{right}\n");
    let r = merge_reads(parse_collector(&left), parse_collector(&right));
    if std::env::var_os("MTGCAT_DEBUG_COLLECTOR").is_some() {
        eprintln!("mtgcat:   collector boxes {text:?} -> {r:?}");
    }
    if !r.is_empty() {
        return r;
    }
    match ocr_region(card, COLLECTOR_BAND, pad) {
        Some(t) => {
            let b = strict_band_read(parse_collector(&t));
            if std::env::var_os("MTGCAT_DEBUG_COLLECTOR").is_some() {
                eprintln!("mtgcat:   collector band {t:?} -> {b:?}");
            }
            b
        }
        None => r,
    }
}

// ---------------------------------------------------------------------------------------------
// Putting it together

/// How a set was settled.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    /// The chosen candidate ("mh3 #71").
    pub label: String,
    /// "collector_line" or "printing_marks".
    pub by: &'static str,
}

/// Choose among `labels` from the collector read and the marks' verdicts (true = ruled out).
/// A collector read that allows no candidate is ignored (it contradicts all of them).
pub fn choose(labels: &[String], collector: Option<&[bool]>, marks_out: &[bool]) -> Option<Settled> {
    let collector = collector.filter(|a| a.iter().any(|&x| x));
    let left: Vec<usize> = (0..labels.len()).filter(|&i| collector.map_or(true, |a| a[i]) && !marks_out.get(i).copied().unwrap_or(false)).collect();
    if left.len() != 1 {
        return None;
    }
    let i = left[0];
    // Which test was needed: the collector line alone, or the marks.
    let by_collector = collector.is_some_and(|a| a.iter().filter(|&&x| x).count() == 1);
    Some(Settled { label: labels[i].clone(), by: if by_collector { "collector_line" } else { "printing_marks" } })
}

/// Loads candidate images (cached per candidate group) and settles a group for one card.
pub struct Settler {
    images: PathBuf,
    by_label: HashMap<String, usize>,
    groups: HashMap<String, Arc<Group>>,
}

impl Settler {
    pub fn new(images: &Path, cards: &[ArtCard]) -> Settler {
        let mut by_label = HashMap::new();
        for (i, c) in cards.iter().enumerate() {
            by_label.entry(c.print_label()).or_insert(i);
        }
        Settler { images: images.to_path_buf(), by_label, groups: HashMap::new() }
    }

    fn group(&mut self, labels: &[String], cards: &[ArtCard]) -> Option<Arc<Group>> {
        let key = labels.join("|");
        if let Some(g) = self.groups.get(&key) {
            return Some(g.clone());
        }
        let mut planes = Vec::new();
        for l in labels {
            let c = &cards[*self.by_label.get(l)?];
            let img = image::open(self.images.join(&c.file)).ok()?.to_rgb8();
            planes.push(to_plane(&img));
        }
        let g = Arc::new(Group::new(planes));
        if self.groups.len() > 256 {
            self.groups.clear();
        }
        self.groups.insert(key, g.clone());
        Some(g)
    }

    /// Settle `labels` for this upright card. `hires`: the card at its frame size, padded by
    /// [`COLLECTOR_PAD`] on each side, when it is large enough for the collector line (see
    /// [`MIN_CARD_PX_FOR_OCR`]).
    pub fn settle(&mut self, labels: &[String], cards: &[ArtCard], card: &RgbImage, hires: Option<&RgbImage>) -> Option<Settled> {
        if labels.len() < 2 {
            return None;
        }
        let collector = hires.map(|h| read_collector(h, COLLECTOR_PAD)).and_then(|r| collector_allows(&r, labels));
        let marks = if labels.len() <= MAX_CANDIDATES { self.group(labels, cards).map(|g| g.ruled_out(card)) } else { None };
        choose(labels, collector.as_deref(), marks.as_deref().unwrap_or(&[]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn collector_modern_two_lines() {
        let r = parse_collector("0071 R\nMH3 • EN  JOHN AVON");
        assert_eq!((r.number, r.set.as_deref(), r.rarity, r.total), (Some(71), Some("mh3"), Some('R'), None));
        let r = parse_collector("071\nMH3 * EN");
        assert_eq!((r.number, r.set.as_deref()), (Some(71), Some("mh3")));
        let r = parse_collector("R 0071\nMH3-EN");
        assert_eq!((r.number, r.set.as_deref(), r.rarity), (Some(71), Some("mh3"), Some('R')));
        // as tesseract reads it at camera distance: spaces lost
        let r = parse_collector("C0268\nMOC*ENTAYLORINGVARSSON\n2023WC");
        assert_eq!((r.number, r.set.as_deref(), r.rarity), (Some(268), Some("moc"), Some('C')));
        let r = parse_collector("018/331R .\n2X2*ENSTEVENBELLEDIN");
        assert_eq!((r.number, r.total, r.rarity, r.set.as_deref()), (Some(18), Some(331), Some('R'), Some("2x2")));
        let r = parse_collector("R0174\nMOM-ENPTFOKSOWICZ");
        assert_eq!((r.number, r.set.as_deref()), (Some(174), Some("mom")));
        // code run into the artist: matched against the candidates' codes
        let r = parse_collector("R0009 *\nMOMENHEONHWACHOE");
        assert_eq!((r.number, r.set.as_deref()), (Some(9), None));
        let c = l(&["mom #9", "plst #MOM-9", "sld #9"]);
        assert_eq!(collector_allows(&r, &c).unwrap(), vec![true, true, false]);
    }

    #[test]
    fn collector_m15_with_total() {
        let r = parse_collector("071/261 R\nMH3 • EN");
        assert_eq!((r.number, r.total, r.rarity, r.set.as_deref()), (Some(71), Some(261), Some('R'), Some("mh3")));
        let r = parse_collector("206          U\nAFC . EN");
        assert_eq!((r.number, r.rarity, r.set.as_deref()), (Some(206), Some('U'), Some("afc")));
        let r = parse_collector("285 / 281 M\n2XM EN");
        assert_eq!((r.number, r.total, r.set.as_deref()), (Some(285), Some(281), Some("2xm")));
    }

    #[test]
    fn collector_2003_frame_copyright_line() {
        let r = parse_collector("TM & © 1993-2004 Wizards of the Coast, Inc. 75/165");
        assert_eq!((r.number, r.total, r.set), (Some(75), Some(165), None));
        // years are not collector numbers
        let r = parse_collector("© 2004 Wizards of the Coast");
        assert!(r.is_empty(), "{r:?}");
    }

    #[test]
    fn collector_noise_is_not_a_number() {
        // what the boxes read on frames of Ryan's MM2 Karn (camera at 2304x1536, outline too tall)
        assert_eq!(parse_collector("S2* *-20\nMS\n\nW2\n2 -\n\n").number, None);
        assert_eq!(parse_collector("*-\nP S 7\n\n* --2\n. 2\n* -\n\n").number, None);
        assert_eq!(parse_collector("C0268\n").number, Some(268));
    }

    #[test]
    fn collector_right_box_needs_the_set_size() {
        // a 2003-frame Fifth Dawn card: the right box read only "165", the set size of "75/165"
        let r = merge_reads(parse_collector("FO\n* Y9DVOAWOBG\n"), parse_collector("165\n"));
        assert_eq!(r.number, None);
        let r = merge_reads(parse_collector("FO\n"), parse_collector("TM & 2004 WIZARDS 75/165\n"));
        assert_eq!((r.number, r.total), (Some(75), Some(165)));
        let r = merge_reads(parse_collector("071/261 R\nMH3 EN\n"), parse_collector("5\n"));
        assert_eq!((r.number, r.set.as_deref()), (Some(71), Some("mh3")));
    }

    #[test]
    fn collector_band_is_strict() {
        // what the band read on Ryan's MM2 Karn, whose outline ran past the card's bottom edge
        let r = strict_band_read(parse_collector("S-.\n004/240\n-2-ONLC\n"));
        assert_eq!((r.number, r.set.as_deref()), (Some(4), None));
        let a = collector_allows(&r, &l(&["nph #1", "plst #NPH-1", "mm2 #4", "2xm #1", "uma #5", "puma #U2"])).unwrap();
        assert_eq!(a, vec![false, false, true, false, false, false]);
        // a lone number in the band is not trusted
        assert!(strict_band_read(parse_collector("2\nYOUR CONTROL\n")).is_empty());
        // a misread set code that is no candidate's leaves the number with its set size
        let r = parse_collector("004/249M M2-ENOCHN\n");
        assert_eq!((r.number, r.set.as_deref()), (Some(4), Some("m2")));
        assert_eq!(collector_allows(&r, &l(&["nph #1", "mm2 #4", "uma #5"])).unwrap(), vec![false, true, false]);
        let r = parse_collector("004/249M NPH-EN\n");
        assert_eq!(collector_allows(&r, &l(&["nph #1", "mm2 #4"])).unwrap(), vec![false, false], "a candidate's code that disagrees still counts");
        let r = strict_band_read(parse_collector("MM2 EN JASON CHAN\n"));
        assert_eq!((r.number, r.set.as_deref()), (None, Some("mm2")));
    }

    #[test]
    fn collector_partial_and_garbage() {
        assert_eq!(parse_collector("0071").number, Some(71));
        assert_eq!(parse_collector("MH3 EN").set.as_deref(), Some("mh3"));
        assert!(parse_collector("").is_empty());
        assert!(parse_collector("ILLUS JOHN AVON\nlorem ipsum").is_empty());
        // a line with words is not a number line
        assert_eq!(parse_collector("Counter target 2 spells").number, None);
    }

    #[test]
    fn printed_identities() {
        assert_eq!(printed_identity("mh3 #71"), ("mh3".into(), Some(71)));
        assert_eq!(printed_identity("plst #MH3-71"), ("mh3".into(), Some(71)));
        assert_eq!(printed_identity("pmh3 #71p"), ("mh3".into(), Some(71)));
        assert_eq!(printed_identity("pmh3 #71s"), ("mh3".into(), Some(71)));
        assert_eq!(printed_identity("7ed #60★"), ("7ed".into(), Some(60)));
        assert_eq!(printed_identity("plc #119"), ("plc".into(), Some(119)));
        assert_eq!(printed_identity("wc97 #js140"), ("wc97".into(), Some(140)));
    }

    #[test]
    fn collector_decides_among_candidates_only() {
        let c = l(&["2xm #306", "j22 #806"]);
        let read = CollectorRead { number: Some(806), total: Some(1000), ..Default::default() };
        assert_eq!(choose(&c, collector_allows(&read, &c).as_deref(), &[]), Some(Settled { label: "j22 #806".into(), by: "collector_line" }));
        // alone, 806 is one digit from 306 (8 and 3 are easily confused): no decision
        let read = CollectorRead { number: Some(806), ..Default::default() };
        assert_eq!(collector_allows(&read, &c), None);
        // set code alone
        let read = CollectorRead { set: Some("2xm".into()), ..Default::default() };
        assert_eq!(choose(&c, collector_allows(&read, &c).as_deref(), &[]).unwrap().label, "2xm #306");
        // OCR confusion in the code: 2XM read as ZXM
        let read = CollectorRead { set: Some("zxm".into()), ..Default::default() };
        assert_eq!(choose(&c, collector_allows(&read, &c).as_deref(), &[]).unwrap().label, "2xm #306");
        // a lone number one digit away from another candidate's does not count
        let c3 = l(&["c21 #234", "mb2 #254", "cmr #297"]);
        assert_eq!(collector_allows(&CollectorRead { number: Some(254), ..Default::default() }, &c3), None);
        let with_total = CollectorRead { number: Some(254), total: Some(300), ..Default::default() };
        assert_eq!(collector_allows(&with_total, &c3).unwrap(), vec![false, true, false]);
        assert!(one_digit_apart(4, 1) && one_digit_apart(234, 254) && !one_digit_apart(806, 317) && !one_digit_apart(71, 71));
        // contradicts every candidate: nothing changes
        let read = CollectorRead { number: Some(5), set: Some("m19".into()), ..Default::default() };
        assert_eq!(choose(&c, collector_allows(&read, &c).as_deref(), &[]), None);
        // no read
        assert_eq!(collector_allows(&CollectorRead::default(), &c), None);
    }

    #[test]
    fn same_looking_printings_need_more_than_the_collector_line() {
        // base, promo-pack and The List print the same "MH3 071"
        let c = l(&["mh3 #71", "pmh3 #71p", "plst #MH3-71", "sld #5"]);
        let read = CollectorRead { number: Some(71), set: Some("mh3".into()), ..Default::default() };
        let allows = collector_allows(&read, &c).unwrap();
        assert_eq!(allows, vec![true, true, true, false]);
        assert_eq!(choose(&c, Some(&allows), &[]), None, "three still possible");
        // the marks rule out the promo and The List: settled, by the marks
        assert_eq!(choose(&c, Some(&allows), &[false, true, true, false]), Some(Settled { label: "mh3 #71".into(), by: "printing_marks" }));
        // marks alone
        assert_eq!(choose(&c[..2], None, &[true, false]).unwrap().label, "pmh3 #71p");
        assert_eq!(choose(&c[..2], None, &[false, false]), None);
    }

    fn solid(w: u32, h: u32, c: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(w, h, image::Rgb(c))
    }

    #[test]
    fn marks_rule_out_the_printing_without_the_stamp() {
        // two "printings": the same textured card, one with a bright stamp in the art
        let mut base = RgbImage::new(146, 204);
        for (x, y, p) in base.enumerate_pixels_mut() {
            *p = image::Rgb([(x * 7 % 200) as u8 + 20, (y * 5 % 180) as u8 + 30, ((x + y) * 3 % 150) as u8 + 40]);
        }
        let mut stamped = base.clone();
        for y in 95..103 {
            for x in 110..120 {
                stamped.put_pixel(x, y, image::Rgb([250, 220, 60]));
            }
        }
        let g = Group::new(vec![to_plane(&base), to_plane(&stamped)]);
        assert_eq!(g.informative_pairs(), 1);
        // a camera-like view of the stamped card: larger, darker, a little blurred
        let mut view = imageops::resize(&stamped, 630, 880, imageops::FilterType::Triangle);
        for p in view.pixels_mut() {
            for k in 0..3 {
                p[k] = (p[k] as f32 * 0.8) as u8;
            }
        }
        let view = imageops::blur(&view, 2.0);
        assert_eq!(g.ruled_out(&view), vec![true, false]);
        let plain = imageops::resize(&base, 630, 880, imageops::FilterType::Triangle);
        assert_eq!(g.ruled_out(&plain), vec![false, true]);
        // images that differ all over (another scan) say nothing
        let other = solid(146, 204, [128, 128, 128]);
        let g2 = Group::new(vec![to_plane(&base), to_plane(&other)]);
        assert_eq!(g2.informative_pairs(), 0);
        assert_eq!(g2.ruled_out(&plain), vec![false, false]);
        // identical images say nothing either
        assert_eq!(Group::new(vec![to_plane(&base), to_plane(&base)]).informative_pairs(), 0);
    }
}
