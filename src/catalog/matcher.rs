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

/// Score a query against a key. Besides the whole string, allow the query to
/// carry extra trailing characters (mana symbols read as letters) by also
/// comparing its prefix of the key's length, with a small penalty.
fn score(query: &str, key: &str) -> f32 {
    let full = similarity(query, key);
    let ql = query.chars().count();
    let kl = key.chars().count();
    if ql > kl + 1 && kl >= 4 {
        let prefix: String = query.chars().take(kl).collect();
        let extra = (ql - kl) as f32 / ql as f32;
        let p = similarity(&prefix, key) - 0.15 * extra.min(1.0) - 0.02;
        return full.max(p);
    }
    full
}

pub fn best_matches(catalog: &Catalog, raw: &str) -> MatchResult {
    let query = normalize::clean_ocr(raw);
    let mut res = MatchResult { query: query.clone(), best: None, runner_up: 0.0, runner_up_name: None };
    if query.len() < 2 {
        return res;
    }
    let ql = query.chars().count() as f32;
    // (score, alias index)
    let mut best: Option<(f32, usize)> = None;
    // best per *other* card is tracked as top-2 distinct cards
    let mut second: Option<(f32, usize)> = None;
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
        let s = score(&query, &a.key);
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
    use crate::catalog::CardEntry;

    pub fn fixture() -> Catalog {
        let names = [
            "Lightning Bolt", "Lightning Helix", "Lightning Strike", "Strix Serenade", "Counterspell",
            "Fog", "Llanowar Elves", "Elvish Mystic", "Serra Angel", "Shivan Dragon", "Lim-Dûl's Vault",
            "Æther Vial", "Urza's Saga", "Black Lotus", "Giant Growth", "Dark Ritual",
        ];
        let mut cards: Vec<CardEntry> = names
            .iter()
            .enumerate()
            .map(|(i, n)| CardEntry { name: n.to_string(), oracle_id: format!("id-{i}"), faces: vec![] })
            .collect();
        cards.push(CardEntry { name: "Fire // Ice".into(), oracle_id: "id-fi".into(), faces: vec!["Fire".into(), "Ice".into()] });
        cards.push(CardEntry {
            name: "Delver of Secrets // Insectile Aberration".into(),
            oracle_id: "id-dl".into(),
            faces: vec!["Delver of Secrets".into(), "Insectile Aberration".into()],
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
