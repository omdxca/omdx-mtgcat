// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Fuzzy matching of a noisy OCR string to a canonical card name.
//!
//! Score is a normalized Damerau-Levenshtein similarity (1.0 = identical) on
//! normalized text. The margin is best minus the best score of a *different*
//! card, so a read is only trusted when it is clearly closer to one name.

use super::{normalize, Catalog, CardIdentity};
use strsim::damerau_levenshtein;

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: CardIdentity,
    pub score: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchResult {
    /// The cleaned text that was matched.
    pub query: String,
    pub best: Option<Candidate>,
    /// Best score of a different card (0 if none).
    pub runner_up: f32,
    pub runner_up_name: Option<String>,
}

impl MatchResult {
    pub fn score(&self) -> f32 {
        self.best.as_ref().map(|c| c.score).unwrap_or(0.0)
    }
    pub fn margin(&self) -> f32 {
        self.score() - self.runner_up
    }
}

fn similarity(a: &str, b: &str) -> f32 {
    let (la, lb) = (a.chars().count(), b.chars().count());
    let m = la.max(lb);
    if m == 0 {
        return 0.0;
    }
    1.0 - damerau_levenshtein(a, b) as f32 / m as f32
}

/// Letter pairs OCR mixes up in card-title fonts (the old stylised "E" reads as
/// G, Q or @; c/e/t lose their small strokes). Swapping one for the other costs
/// half an edit.
const OCR_PAIRS: [(char, char); 7] = [('c', 'e'), ('c', 't'), ('e', 'g'), ('e', 'q'), ('i', 'l'), ('f', 't'), ('u', 'v')];

fn sub_cost(x: char, y: char) -> f32 {
    if x == y {
        0.0
    } else if OCR_PAIRS.iter().any(|&(p, q)| (p == x && q == y) || (p == y && q == x)) {
        0.5
    } else {
        1.0
    }
}

/// Damerau-Levenshtein (optimal string alignment) with cheaper OCR confusions.
/// Three rolling rows; called for every catalog name, so no allocation per call.
fn ocr_distance(a: &str, b: &str) -> f32 {
    thread_local! {
        static BUF: std::cell::RefCell<(Vec<char>, Vec<char>, Vec<f32>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), Vec::new())) };
    }
    BUF.with(|buf| {
        let (ac, bc, rows) = &mut *buf.borrow_mut();
        ac.clear();
        ac.extend(a.chars());
        bc.clear();
        bc.extend(b.chars());
        let (n, m) = (ac.len(), bc.len());
        let w = m + 1;
        rows.clear();
        rows.resize(3 * w, 0.0);
        // rows: [i-2 | i-1 | i] by index (i % 3)
        for j in 0..=m {
            rows[j] = j as f32;
        }
        for i in 1..=n {
            let (cur, prev, prev2) = ((i % 3) * w, ((i - 1) % 3) * w, ((i + 1) % 3) * w);
            rows[cur] = i as f32;
            for j in 1..=m {
                let mut v = (rows[prev + j] + 1.0).min(rows[cur + j - 1] + 1.0).min(rows[prev + j - 1] + sub_cost(ac[i - 1], bc[j - 1]));
                if i > 1 && j > 1 && ac[i - 1] == bc[j - 2] && ac[i - 2] == bc[j - 1] {
                    v = v.min(rows[prev2 + j - 2] + 1.0);
                }
                rows[cur + j] = v;
            }
        }
        rows[(n % 3) * w + m]
    })
}

/// How many of the best plain matches get the OCR-aware rescoring.
const OCR_RESCORE: usize = 500;

fn ocr_similarity(a: &str, b: &str) -> f32 {
    let m = a.chars().count().max(b.chars().count());
    if m == 0 {
        return 0.0;
    }
    1.0 - ocr_distance(a, b) / m as f32
}

/// Score a query against a key. Besides the whole string, allow the query to
/// carry extra trailing *words* (mana symbols read as letters, a stray type
/// line fragment) by comparing each shorter word-prefix of the query, with a
/// penalty per dropped word.
fn score(query: &str, key: &str, prefix_rule: bool, ocr: bool) -> f32 {
    // OCR text gets the confusion-aware distance (second pass, best candidates
    // only: it is slower); a vision model's answer is held to plain edits.
    let similarity = if ocr { ocr_similarity } else { similarity };
    let mut full = similarity(query, key);
    // OCR often drops or adds a space ("SolRing"): compare without spaces too.
    if query.matches(' ').count() != key.matches(' ').count() {
        let (q, k): (String, String) = (query.replace(' ', ""), key.replace(' ', ""));
        full = full.max(similarity(&q, &k) - 0.01);
    }
    let kl = key.len();
    if !prefix_rule || query.len() <= kl + 1 || kl < 4 {
        return full;
    }
    let mut best = full;
    let words: Vec<usize> = query.match_indices(' ').map(|(i, _)| i).collect();
    let total = words.len() + 1;
    for (k, &end) in words.iter().enumerate() {
        let dropped = total - (k + 1);
        let prefix = &query[..end];
        if (prefix.len() as f32) < kl as f32 * 0.7 || prefix.len() as f32 > kl as f32 * 1.3 {
            continue;
        }
        let mut sp = similarity(prefix, key);
        if prefix.matches(' ').count() != key.matches(' ').count() {
            sp = sp.max(similarity(&prefix.replace(' ', ""), &key.replace(' ', "")) - 0.01);
        }
        let p = sp - 0.08 * dropped as f32 - 0.02;
        best = best.max(p);
    }
    best
}

/// Match OCR text (tolerates extra trailing words from mana symbols).
pub fn best_matches(catalog: &Catalog, raw: &str) -> MatchResult {
    match_impl(catalog, raw, true)
}

/// Match text that should be a whole name (e.g. a VLM answer): no prefix rule.
pub fn best_matches_strict(catalog: &Catalog, raw: &str) -> MatchResult {
    match_impl(catalog, raw, false)
}

fn match_impl(catalog: &Catalog, raw: &str, prefix_rule: bool) -> MatchResult {
    let query = normalize::clean_ocr(raw);
    let mut res = MatchResult { query: query.clone(), best: None, runner_up: 0.0, runner_up_name: None };
    if query.len() < 2 {
        return res;
    }
    let ql = query.chars().count() as f32;
    // Plain edit distance for every name, then the OCR-aware distance for the
    // best few hundred (it can only raise a score, by at most half the plain
    // distance, so the best and runner-up come from near the top).
    let mut scored: Vec<(f32, usize)> = Vec::new();
    for (i, a) in catalog.aliases.iter().enumerate() {
        let kl = a.key.len() as f32;
        // Length prefilter: similarity can't exceed min/max length ratio,
        // except via the prefix rule (query longer than key).
        if kl > ql && ql / kl < 0.55 {
            continue;
        }
        if kl < ql * 0.4 {
            continue;
        }
        scored.push((score(&query, &a.key, prefix_rule, false), i));
    }
    if prefix_rule && !scored.is_empty() {
        let k = OCR_RESCORE.min(scored.len());
        scored.select_nth_unstable_by(k - 1, |a, b| b.0.partial_cmp(&a.0).unwrap());
        for e in scored[..k].iter_mut() {
            e.0 = e.0.max(score(&query, &catalog.aliases[e.1].key, true, true));
        }
    }
    // (score, alias index); best per *other* card is tracked as top-2 distinct cards
    let mut best: Option<(f32, usize)> = None;
    let mut second: Option<(f32, usize)> = None;
    for &(s, i) in &scored {
        let a = &catalog.aliases[i];
        match best {
            Some((bs, bi)) if s <= bs => {
                if catalog.aliases[bi].card != a.card && second.map_or(true, |(ss, _)| s > ss) {
                    second = Some((s, i));
                }
            }
            _ => {
                if let Some((bs, bi)) = best {
                    if catalog.aliases[bi].card != a.card {
                        second = Some((bs, bi));
                    }
                }
                best = Some((s, i));
            }
        }
    }
    if let Some((s, i)) = best {
        res.best = Some(Candidate { id: catalog.identity(&catalog.aliases[i]), score: s });
    }
    if let Some((s, i)) = second {
        res.runner_up = s;
        res.runner_up_name = Some(catalog.cards[catalog.aliases[i].card].name.clone());
    }
    res
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn ocr_distance_matches_plain_edits_and_discounts_confusions() {
        for (a, b) in [("lightning bolt", "lightning colt"), ("fog", "frog"), ("abc", "bac"), ("", "abc"), ("serra angel", "sera angle")] {
            let plain = damerau_levenshtein(a, b) as f32;
            let d = ocr_distance(a, b);
            assert!(d <= plain && d >= plain / 2.0, "{a} {b}: {d} vs {plain}");
        }
        assert_eq!(ocr_distance("xyz", "xyz"), 0.0);
        assert_eq!(ocr_distance("essence", "gssence"), 0.5);
        assert_eq!(ocr_distance("filter", "filcer"), 0.5);
    }
    use crate::catalog::CardEntry;

    pub fn fixture() -> Catalog {
        let names = [
            "Lightning Bolt", "Lightning Helix", "Lightning Strike", "Strix Serenade", "Counterspell",
            "Fog", "Llanowar Elves", "Elvish Mystic", "Serra Angel", "Shivan Dragon", "Lim-Dûl's Vault",
            "Æther Vial", "Urza's Saga", "Counters", "Black Lotus", "Giant Growth", "Dark Ritual",
        ];
        let mut cards: Vec<CardEntry> = names
            .iter()
            .enumerate()
            .map(|(i, n)| CardEntry { name: n.to_string(), oracle_id: format!("id-{i}"), faces: vec![], uri: None })
            .collect();
        cards.push(CardEntry {
            name: "Emeritus of Conflict // Lightning Bolt".into(),
            oracle_id: "id-em".into(),
            faces: vec!["Emeritus of Conflict".into(), "Lightning Bolt".into()],
            uri: Some("card/mkm/1/emeritus-of-conflict-lightning-bolt".into()),
        });
        cards.push(CardEntry { name: "Fire // Ice".into(), oracle_id: "id-fi".into(), faces: vec!["Fire".into(), "Ice".into()], uri: None });
        cards.push(CardEntry {
            name: "Delver of Secrets // Insectile Aberration".into(),
            oracle_id: "id-dl".into(),
            faces: vec!["Delver of Secrets".into(), "Insectile Aberration".into()],
            uri: None,
        });
        Catalog::from_entries(cards)
    }

    #[test]
    fn exact_match_scores_one() {
        let c = fixture();
        let m = best_matches(&c, "Lightning Bolt");
        assert_eq!(m.best.unwrap().id.name, "Lightning Bolt");
        assert!(m.runner_up < 1.0);
    }

    #[test]
    fn ocr_typos_still_match() {
        let c = fixture();
        for (raw, want) in [
            ("Lightnmg Bo1t", "Lightning Bolt"),
            ("Strix Serenacle", "Strix Serenade"),
            ("Counterspel1", "Counterspell"),
            ("Shivan Dragon ® 4", "Shivan Dragon"),
            ("Lim-Dul's Vault", "Lim-Dûl's Vault"),
            ("Counterspel", "Counterspell"),
            ("SerraAngel", "Serra Angel"),
            ("Aether Vial", "Æther Vial"),
        ] {
            let m = best_matches(&c, raw);
            assert_eq!(m.best.as_ref().unwrap().id.name, want, "raw {raw:?} -> {m:?}");
            assert!(m.score() > 0.8, "{raw:?} score {}", m.score());
        }
    }

    #[test]
    fn trailing_mana_junk_uses_prefix_rule() {
        let c = fixture();
        let m = best_matches(&c, "Serra Angel 3ww");
        assert_eq!(m.best.as_ref().unwrap().id.name, "Serra Angel");
        assert!(m.score() > 0.75);
    }

    #[test]
    fn card_name_beats_identical_face_name() {
        let c = fixture();
        let m = best_matches(&c, "Lightning Bolt");
        assert_eq!(m.best.unwrap().id.name, "Lightning Bolt");
    }

    #[test]
    fn strict_mode_rejects_invented_suffix() {
        let c = fixture();
        assert!(best_matches(&c, "Serra Angel Golem").score() > 0.85);
        assert!(best_matches_strict(&c, "Serra Angel Golem").score() < 0.75);
    }

    #[test]
    fn face_names_map_to_canonical() {
        let c = fixture();
        let m = best_matches(&c, "Delver of Secrets");
        let b = m.best.unwrap();
        assert_eq!(b.id.name, "Delver of Secrets // Insectile Aberration");
        assert_eq!(b.id.face.as_deref(), Some("Delver of Secrets"));
    }

    #[test]
    fn similar_names_have_small_margin() {
        let c = fixture();
        // Garbled ending: Bolt / Helix / Strike all plausible.
        let m = best_matches(&c, "Lightning");
        assert!(m.margin() < 0.1, "{m:?}");
        let clear = best_matches(&c, "Lightning Bolt");
        assert!(clear.margin() > 0.2, "{clear:?}");
    }

    #[test]
    fn garbage_scores_low() {
        let c = fixture();
        let m = best_matches(&c, "xq zzkv wpt");
        assert!(m.score() < 0.5, "{m:?}");
        let m = best_matches(&c, "");
        assert!(m.best.is_none());
    }
}
