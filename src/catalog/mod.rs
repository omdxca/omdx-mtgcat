// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Card-name catalog: an offline index of canonical English card names built
//! from Scryfall's `oracle_cards` bulk file, plus the fuzzy matcher.

pub mod bulk;
pub mod index;
pub mod matcher;
pub mod normalize;

use serde::{Deserialize, Serialize};

/// One card (one Oracle identity).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CardEntry {
    /// Canonical name, e.g. "Fire // Ice".
    #[serde(rename = "n")]
    pub name: String,
    /// Scryfall oracle_id.
    #[serde(rename = "o", default)]
    pub oracle_id: String,
    /// Face names for multi-face cards ("Fire", "Ice"); empty otherwise.
    #[serde(rename = "f", default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<String>,
    /// Scryfall page of the card (`scryfall_uri`, utm removed, `https://scryfall.com/` dropped).
    /// Added in v0.0.3; names data from older versions lacks it (`mtgcat data update --force`).
    #[serde(rename = "u", default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

/// What a read resolved to. `set` stays empty in v0.0.1 (v0.0.2 fills it).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CardIdentity {
    pub name: String,
    pub oracle_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
}

/// A searchable key: normalized text -> index of the CardEntry, plus the face it names.
#[derive(Debug, Clone)]
pub struct Alias {
    pub key: String,
    pub card: usize,
    pub face: Option<String>,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub cards: Vec<CardEntry>,
    pub aliases: Vec<Alias>,
}

impl Catalog {
    pub fn from_entries(cards: Vec<CardEntry>) -> Self {
        let mut aliases = Vec::with_capacity(cards.len() + 4096);
        let mut seen = std::collections::HashSet::new();
        // Whole card names first, so a card called "Lightning Bolt" wins over a
        // face of another card with the same name.
        for (i, c) in cards.iter().enumerate() {
            let key = normalize::fold_confusables(&normalize::normalize(&c.name));
            if seen.insert(key.clone()) {
                aliases.push(Alias { key, card: i, face: None });
            }
        }
        for (i, c) in cards.iter().enumerate() {
            for f in &c.faces {
                let key = normalize::fold_confusables(&normalize::normalize(f));
                if seen.insert(key.clone()) {
                    aliases.push(Alias { key, card: i, face: Some(f.clone()) });
                }
            }
        }
        Catalog { cards, aliases }
    }

    pub fn identity(&self, alias: &Alias) -> CardIdentity {
        let c = &self.cards[alias.card];
        CardIdentity { name: c.name.clone(), oracle_id: c.oracle_id.clone(), face: alias.face.clone(), set: None }
    }

    /// The names-data entry of an identity (by oracle id, else by name).
    pub fn entry(&self, id: &CardIdentity) -> Option<&CardEntry> {
        self.cards.iter().find(|c| !id.oracle_id.is_empty() && c.oracle_id == id.oracle_id).or_else(|| self.cards.iter().find(|c| c.name == id.name))
    }

    /// Scryfall page of the card itself (no particular printing).
    pub fn card_url(&self, id: &CardIdentity) -> String {
        match self.entry(id).and_then(|c| c.uri.as_deref()) {
            Some(u) => crate::link::expand(u),
            None => crate::link::search_url(&id.name),
        }
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn card_url_from_stored_path_or_search() {
        let c = Catalog::from_entries(vec![
            CardEntry { name: "Fog".into(), oracle_id: "a".into(), faces: vec![], uri: Some("card/m10/1/fog".into()) },
            CardEntry { name: "Old Data".into(), oracle_id: "b".into(), faces: vec![], uri: None },
        ]);
        let id = |n: &str, o: &str| CardIdentity { name: n.into(), oracle_id: o.into(), face: None, set: None };
        assert_eq!(c.card_url(&id("Fog", "a")), "https://scryfall.com/card/m10/1/fog");
        assert_eq!(c.card_url(&id("Old Data", "b")), "https://scryfall.com/search?q=%21%22Old%20Data%22");
        assert_eq!(c.card_url(&id("Fog", "")), "https://scryfall.com/card/m10/1/fog", "by name when no oracle id");
    }
}
