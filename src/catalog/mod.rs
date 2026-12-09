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

    pub fn len(&self) -> usize {
        self.cards.len()
    }
}
