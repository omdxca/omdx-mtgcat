// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Picture matching ("--method image"): recognise a card by its picture
//! instead of reading its title. Two steps, as validated by the prototype in
//! scratch/image-match-test:
//!
//! 1. coarse: hashes + colour histogram + tiny thumbnail of the art, compared
//!    against every indexed image (~60k) to shortlist the closest K (50);
//! 2. re-rank: keypoint matching with RANSAC against each shortlisted image;
//!    the score is the number of geometrically consistent matches (inliers).
//!
//! Accept rule: the best image has at least `min_inliers` (30) inliers and at
//! least `ratio` (2x) the inliers of the best image of a *different* card.

pub mod eval;
pub mod features;
pub mod index;
pub mod keypoints;
pub mod settle;

pub use index::{ArtCard, ArtIndex};

use crate::vision::warp::Orient;
use image::RgbImage;
use rayon::prelude::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct MatchConfig {
    /// Candidates kept from the coarse step for re-ranking.
    pub shortlist: usize,
    /// Keypoints taken from the camera card.
    pub query_keypoints: usize,
    pub min_inliers: u32,
    pub ratio: f32,
    /// Part of the camera card whose keypoints are used (x0, y0, x1, y1).
    pub region: (f32, f32, f32, f32),
}

impl Default for MatchConfig {
    fn default() -> Self {
        MatchConfig { shortlist: 50, query_keypoints: 800, min_inliers: 30, ratio: 2.0, region: (0.0, 0.0, 1.0, 1.0) }
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub idx: usize,
    pub coarse: f32,
    /// 1-based position in the coarse ranking.
    pub coarse_rank: usize,
    pub inliers: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ArtMatch {
    /// Re-ranked shortlist, most inliers first.
    pub candidates: Vec<Candidate>,
    /// Inliers of the best candidate showing a different card than the best one.
    pub runner_up: u32,
    pub runner_up_idx: Option<usize>,
    pub accepted: bool,
    pub coarse_ms: f64,
    pub rerank_ms: f64,
}

impl ArtMatch {
    pub fn best(&self) -> Option<&Candidate> {
        self.candidates.first()
    }
    pub fn inliers(&self) -> u32 {
        self.best().map_or(0, |c| c.inliers)
    }
    pub fn ms(&self) -> f64 {
        self.coarse_ms + self.rerank_ms
    }
}

/// The printing whose image matched (for `--link`, and the price lookup in later versions).
#[derive(Clone, Debug, PartialEq)]
pub struct PrintRef {
    /// Scryfall card id of the printing.
    pub id: String,
    pub name: String,
    pub set: String,
    pub collector_number: String,
}

/// Which printing the picture matched (`--set`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct SetInfo {
    /// Scryfall set code, lowercase ("mh3").
    pub set: String,
    pub collector_number: String,
    /// True only when no other printing shares this artwork (or the index told them apart).
    pub set_exact: bool,
    /// "exact", "ambiguous" (other printings with the same art could be it) or
    /// "unknown" (index built without the list of every printing).
    pub set_confidence: &'static str,
    /// With "ambiguous": every printing it could be, best match first ("mh3 #71"). When the card
    /// itself settled it (`set_resolved_by`), the printings it was chosen from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_candidates: Vec<String>,
    /// How an ambiguous set was settled from the card itself: "collector_line" (the collector
    /// number / set code read) or "printing_marks" (a stamp or mark only some candidates have).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_resolved_by: Option<&'static str>,
}

impl SetInfo {
    /// " (mh3 #71)", " (mh3 #71?)" when unknown, " (mh3 #71 or: sld #5, plst #MH3-71)" when ambiguous.
    pub fn suffix(&self) -> String {
        let me = format!("{} #{}", self.set, self.collector_number);
        match self.set_confidence {
            "ambiguous" => {
                let others: Vec<&String> = self.set_candidates.iter().filter(|c| **c != me).collect();
                let mut s = others.iter().take(4).map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
                if others.len() > 4 {
                    s.push_str(&format!(", +{} more", others.len() - 4));
                }
                format!(" ({me} or: {s})")
            }
            "unknown" => format!(" ({me}?)"),
            _ => format!(" ({me})"),
        }
    }
}

/// Prints whose inliers are at least this share of the best print's count come right after it
/// in `set_candidates` (the picture could not tell them apart at all).
pub const SET_CLOSE: f32 = 0.85;

/// Set and collector number of the best match, with every other printing that shares its art.
///
/// Inlier counts do not tell same-art printings apart reliably, even when their frames differ:
/// a Karn Liberated from Modern Masters 2015 (2015 frame) matched New Phyrexia's (2003 frame) and
/// The List's with more inliers than its own image, and mm2 fell out of the candidates, so the
/// collector line could not settle it. So all same-art printings stay candidates (best first:
/// the close ones by inliers, then the other matched ones, then the rest) and the set is exact only
/// when no other printing has this art, or after `settle` has chosen one from the card itself.
pub fn set_info_of(cards: &[ArtCard], labels: &std::collections::HashSet<String>, m: &ArtMatch) -> Option<SetInfo> {
    let _ = labels;
    let best = m.best()?;
    let card = &cards[best.idx];
    let mut cands: Vec<String> = vec![card.print_label()];
    if !card.illustration_id.is_empty() {
        let same: Vec<&Candidate> = m.candidates[1..].iter().filter(|c| cards[c.idx].illustration_id == card.illustration_id).collect();
        for close in [true, false] {
            for c in &same {
                let l = cards[c.idx].print_label();
                if (c.inliers as f32 >= SET_CLOSE * best.inliers as f32) == close && !cands.contains(&l) {
                    cands.push(l);
                }
            }
        }
    }
    // Every other printing with this art, whether the index has an image for it or not.
    if let Some(p) = &card.prints {
        for l in p {
            if !cands.contains(l) {
                cands.push(l.clone());
            }
        }
    }
    let (exact, conf) = if cands.len() > 1 {
        (false, "ambiguous")
    } else if card.prints.is_some() {
        (true, "exact")
    } else {
        (false, "unknown")
    };
    Some(SetInfo {
        set: card.set.clone(),
        collector_number: card.collector_number.clone(),
        set_exact: exact,
        set_confidence: conf,
        set_candidates: if cands.len() > 1 { cands } else { Vec::new() },
        set_resolved_by: None,
    })
}

/// The accept rule.
pub fn accept(best: u32, runner_up: u32, cfg: &MatchConfig) -> bool {
    best >= cfg.min_inliers && best as f32 >= cfg.ratio * runner_up as f32
}

/// Two index entries show the same card (possibly different art or faces).
pub fn same_card(a: &ArtCard, b: &ArtCard) -> bool {
    if !a.oracle_id.is_empty() && !b.oracle_id.is_empty() && a.face.is_none() && b.face.is_none() {
        a.oracle_id == b.oracle_id
    } else {
        a.name.eq_ignore_ascii_case(&b.name)
    }
}

impl ArtIndex {
    /// Coarse distance of the query to every indexed image.
    pub fn coarse_scores(&self, q: &features::Coarse) -> Vec<f32> {
        self.coarse.par_iter().with_min_len(2048).map(|c| features::distance(q, c)).collect()
    }

    /// Match one upright, whole-card image (e.g. the 630x880 warped card).
    pub fn query(&self, card: &RgbImage, cfg: &MatchConfig) -> ArtMatch {
        let t0 = Instant::now();
        let std = features::standardize(card);
        let qc = features::coarse(&std);
        let pr = keypoints::Params { region: cfg.region, ..Default::default() };
        let qk = keypoints::extract_p(&keypoints::prepare(&image::imageops::grayscale(&std)), cfg.query_keypoints, &pr);
        let scores = self.coarse_scores(&qc);
        let k = cfg.shortlist.min(scores.len());
        let mut order: Vec<usize> = (0..scores.len()).collect();
        if k == 0 {
            return ArtMatch::default();
        }
        order.select_nth_unstable_by(k - 1, |&a, &b| scores[a].total_cmp(&scores[b]));
        order.truncate(k);
        order.sort_by(|&a, &b| scores[a].total_cmp(&scores[b]));
        let coarse_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        let mut cands: Vec<Candidate> = order
            .par_iter()
            .enumerate()
            .map(|(r, &i)| {
                let inl = self.keypoints(i).map(|ck| keypoints::inliers(&qk, &ck)).unwrap_or(0);
                Candidate { idx: i, coarse: scores[i], coarse_rank: r + 1, inliers: inl }
            })
            .collect();
        cands.sort_by(|a, b| b.inliers.cmp(&a.inliers).then(a.coarse.total_cmp(&b.coarse)));
        let mut m = ArtMatch { coarse_ms, ..Default::default() };
        if let Some(best) = cands.first() {
            let bc = &self.cards[best.idx];
            if let Some(r) = cands.iter().find(|c| !same_card(&self.cards[c.idx], bc)) {
                m.runner_up = r.inliers;
                m.runner_up_idx = Some(r.idx);
            }
            m.accepted = accept(best.inliers, m.runner_up, cfg);
        }
        m.candidates = cands;
        m.rerank_ms = t1.elapsed().as_secs_f64() * 1000.0;
        m
    }

    /// Set and collector number of the best match (see `set_info_of`).
    pub fn set_info(&self, m: &ArtMatch) -> Option<SetInfo> {
        set_info_of(&self.cards, &self.labels, m)
    }

    /// Try orientations in order; stop at the first accepted match, else
    /// return the one with the most inliers.
    pub fn query_oriented(&self, card: &RgbImage, orients: &[Orient], cfg: &MatchConfig) -> (Orient, ArtMatch) {
        let mut best: Option<(Orient, ArtMatch)> = None;
        let mut total_ms = (0.0, 0.0);
        for &o in orients {
            let m = self.query(&o.apply(card), cfg);
            total_ms.0 += m.coarse_ms;
            total_ms.1 += m.rerank_ms;
            let done = m.accepted;
            if best.as_ref().map_or(true, |(_, b)| (m.accepted, m.inliers()) > (b.accepted, b.inliers())) {
                best = Some((o, m));
            }
            if done {
                break;
            }
        }
        let (o, mut m) = best.unwrap_or((Orient::Upright, ArtMatch::default()));
        (m.coarse_ms, m.rerank_ms) = total_ms;
        (o, m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_rule_needs_count_and_lead() {
        let c = MatchConfig::default();
        assert!(accept(30, 0, &c));
        assert!(accept(134, 36, &c));
        assert!(!accept(29, 0, &c), "too few inliers");
        assert!(!accept(60, 31, &c), "lead under 2x");
        assert!(accept(62, 31, &c));
        assert!(!accept(0, 0, &c));
    }

    fn card(name: &str, oid: &str, face: Option<&str>) -> ArtCard {
        ArtCard { name: name.into(), face: face.map(Into::into), oracle_id: oid.into(), scryfall_id: "x".into(), set: "s".into(), collector_number: "1".into(), file: "f".into(), illustration_id: String::new(), prints: None }
    }

    fn print(set: &str, n: &str, ill: &str, prints: Option<Vec<&str>>) -> ArtCard {
        ArtCard { set: set.into(), collector_number: n.into(), illustration_id: ill.into(), prints: prints.map(|v| v.into_iter().map(Into::into).collect()), ..card("Strix Serenade", "o", None) }
    }

    fn m(c: &[(usize, u32)]) -> ArtMatch {
        ArtMatch { candidates: c.iter().map(|&(idx, inliers)| Candidate { idx, coarse: 0.1, coarse_rank: 1, inliers }).collect(), ..Default::default() }
    }

    #[test]
    fn set_exact_ambiguous_unknown() {
        // unique_artwork index, printings known: one other print with this art -> ambiguous
        let cards = vec![print("mh3", "71", "A", Some(vec!["sld #5"])), print("mh3", "327", "B", Some(vec![]))];
        let labels = cards.iter().map(|c| c.print_label()).collect();
        let s = set_info_of(&cards, &labels, &m(&[(0, 100), (1, 20)])).unwrap();
        assert_eq!((s.set_confidence, s.set_exact), ("ambiguous", false));
        assert_eq!(s.set_candidates, vec!["mh3 #71", "sld #5"]);
        let s = set_info_of(&cards, &labels, &m(&[(1, 100), (0, 20)])).unwrap();
        assert_eq!((s.set.as_str(), s.collector_number.as_str(), s.set_confidence, s.set_exact), ("mh3", "327", "exact", true));
        // printings unknown
        let cards = vec![print("mh3", "71", "A", None)];
        let labels = cards.iter().map(|c| c.print_label()).collect();
        assert_eq!(set_info_of(&cards, &labels, &m(&[(0, 100)])).unwrap().set_confidence, "unknown");
        // default_cards index: same art printed twice, both indexed
        let cards = vec![print("mh3", "71", "A", Some(vec!["sld #5"])), print("sld", "5", "A", Some(vec!["mh3 #71"]))];
        let labels = cards.iter().map(|c| c.print_label()).collect();
        let close = set_info_of(&cards, &labels, &m(&[(0, 100), (1, 90)])).unwrap();
        assert_eq!(close.set_candidates, vec!["mh3 #71", "sld #5"]);
        let apart = set_info_of(&cards, &labels, &m(&[(0, 100), (1, 40)])).unwrap();
        assert_eq!((apart.set_confidence, apart.set_candidates.clone()), ("ambiguous", vec!["mh3 #71".to_string(), "sld #5".to_string()]), "fewer inliers do not rule a same-art printing out");
        let unmatched = set_info_of(&cards, &labels, &m(&[(0, 100)])).unwrap();
        assert_eq!(unmatched.set_candidates, vec!["mh3 #71", "sld #5"], "nor does missing from the matched candidates");
    }

    #[test]
    fn karn_liberated_mm2_stays_a_candidate() {
        // Ryan's MM2 Karn (2015 frame) matched nph and plst (2003 frame) better than its own image,
        // and 2xm, uma and puma were not matched at all: all six are candidates, close ones first.
        let all = ["nph #1", "plst #NPH-1", "mm2 #4", "2xm #1", "uma #5", "puma #U2"];
        let cards: Vec<ArtCard> = all
            .iter()
            .map(|l| {
                let (set, n) = l.split_once(" #").unwrap();
                print(set, n, "K", Some(all.iter().filter(|o| *o != l).copied().collect()))
            })
            .collect();
        let labels = cards.iter().map(|c| c.print_label()).collect();
        let s = set_info_of(&cards, &labels, &m(&[(0, 120), (1, 110), (2, 80)])).unwrap();
        assert_eq!(s.set_confidence, "ambiguous");
        assert_eq!(s.set_candidates, vec!["nph #1", "plst #NPH-1", "mm2 #4", "2xm #1", "uma #5", "puma #U2"]);
    }

    #[test]
    fn set_suffix_formats() {
        let mut s = SetInfo { set: "mh3".into(), collector_number: "71".into(), set_exact: true, set_confidence: "exact", set_candidates: vec![], set_resolved_by: None };
        assert_eq!(s.suffix(), " (mh3 #71)");
        s.set_confidence = "unknown";
        assert_eq!(s.suffix(), " (mh3 #71?)");
        s.set_confidence = "ambiguous";
        s.set_candidates = vec!["mh3 #71".into(), "sld #5".into(), "plst #MH3-71".into()];
        assert_eq!(s.suffix(), " (mh3 #71 or: sld #5, plst #MH3-71)");
    }

    #[test]
    fn same_card_by_oracle_or_name() {
        assert!(same_card(&card("Strix Serenade", "a", None), &card("Strix Serenade", "a", None)));
        assert!(!same_card(&card("Strix Serenade", "a", None), &card("Counterspell", "b", None)));
        // Two faces of one card are the same card.
        assert!(same_card(&card("Delver of Secrets // Insectile Aberration", "", Some("Delver of Secrets")), &card("Delver of Secrets // Insectile Aberration", "", Some("Insectile Aberration"))));
    }

}
