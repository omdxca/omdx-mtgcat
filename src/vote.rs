// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Voting over confident reads of ONE physical card (one session).
//!
//! - Only reads that passed the sharpness gate and the confidence rule are fed in.
//! - A name is printed once it has `votes_to_print` votes and leads every other name.
//! - After printing, if a different name reaches `votes_to_print` and beats the
//!   printed name by `correction_margin` votes, a `Corrected` event is emitted.
//! - Fast path: a name can print sooner, after `fast_votes` *strong* reads
//!   (exact match of a real card name with a clear lead) when no other name
//!   has been read at all for this card.
//! - A different *physical* card is not a correction: the tracker detects the
//!   swap and calls `reset()`, which starts a new session.

use crate::catalog::CardIdentity;

#[derive(Debug, Clone, Copy)]
pub struct VoteConfig {
    pub votes_to_print: u32,
    pub correction_margin: u32,
    /// Strong reads that print a name early when nothing disagrees (0 = off).
    pub fast_votes: u32,
}

impl Default for VoteConfig {
    fn default() -> Self {
        VoteConfig { votes_to_print: 3, correction_margin: 2, fast_votes: 2 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum VoteEvent {
    Card { id: CardIdentity, votes: u32 },
    Corrected { id: CardIdentity, previous: String, votes: u32, previous_votes: u32 },
}

#[derive(Debug, Default)]
pub struct Voter {
    pub cfg: VoteConfig,
    tallies: Vec<(CardIdentity, u32)>,
    /// Strong reads per name.
    strong: Vec<(String, u32)>,
    emitted: Option<String>,
}

impl Voter {
    pub fn new(cfg: VoteConfig) -> Self {
        Voter { cfg, tallies: Vec::new(), strong: Vec::new(), emitted: None }
    }

    pub fn reset(&mut self) {
        self.tallies.clear();
        self.strong.clear();
        self.emitted = None;
    }

    /// Current leading name and its votes (for the preview overlay).
    pub fn leader(&self) -> Option<(&str, u32)> {
        self.tallies.first().map(|t| (t.0.name.as_str(), t.1))
    }

    pub fn emitted(&self) -> Option<&str> {
        self.emitted.as_deref()
    }

    fn count(&self, name: &str) -> u32 {
        self.tallies.iter().find(|t| t.0.name == name).map_or(0, |t| t.1)
    }

    /// Feed one confident read. Returns an event when something should be printed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn observe(&mut self, id: &CardIdentity) -> Option<VoteEvent> {
        self.observe_read(id, false)
    }

    /// Feed one confident read; `strong` = exact name with a clear lead.
    pub fn observe_read(&mut self, id: &CardIdentity, strong: bool) -> Option<VoteEvent> {
        if strong {
            match self.strong.iter_mut().find(|t| t.0 == id.name) {
                Some(t) => t.1 += 1,
                None => self.strong.push((id.name.clone(), 1)),
            }
        }
        match self.tallies.iter_mut().find(|t| t.0.name == id.name) {
            Some(t) => t.1 += 1,
            None => self.tallies.push((id.clone(), 1)),
        }
        self.tallies.sort_by(|a, b| b.1.cmp(&a.1));
        let (leader, lv) = self.tallies[0].clone();
        let second = self.tallies.get(1).map_or(0, |t| t.1);
        match self.emitted.clone() {
            None => {
                let strong = self.strong.iter().find(|t| t.0 == leader.name).map_or(0, |t| t.1);
                let fast = self.cfg.fast_votes > 0 && strong >= self.cfg.fast_votes && second == 0;
                if (lv >= self.cfg.votes_to_print && lv > second) || fast {
                    self.emitted = Some(leader.name.clone());
                    return Some(VoteEvent::Card { id: leader, votes: lv });
                }
            }
            Some(prev) if prev != leader.name => {
                let pv = self.count(&prev);
                if lv >= self.cfg.votes_to_print && lv >= pv + self.cfg.correction_margin {
                    self.emitted = Some(leader.name.clone());
                    return Some(VoteEvent::Corrected { id: leader, previous: prev, votes: lv, previous_votes: pv });
                }
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: &str) -> CardIdentity {
        CardIdentity { name: n.into(), oracle_id: n.to_lowercase(), face: None, set: None }
    }

    #[test]
    fn prints_after_votes_and_only_once() {
        let mut v = Voter::new(VoteConfig::default());
        assert_eq!(v.observe(&id("Fog")), None);
        assert_eq!(v.observe(&id("Fog")), None);
        assert!(matches!(v.observe(&id("Fog")), Some(VoteEvent::Card { votes: 3, .. })));
        for _ in 0..10 {
            assert_eq!(v.observe(&id("Fog")), None);
        }
    }

    #[test]
    fn two_strong_reads_print_early() {
        let mut v = Voter::new(VoteConfig::default());
        assert_eq!(v.observe_read(&id("Essence Filter"), true), None);
        assert!(matches!(v.observe_read(&id("Essence Filter"), true), Some(VoteEvent::Card { votes: 2, .. })));
    }

    #[test]
    fn weak_reads_do_not_take_the_fast_path() {
        let mut v = Voter::new(VoteConfig::default());
        assert_eq!(v.observe_read(&id("Fog"), true), None);
        assert_eq!(v.observe_read(&id("Fog"), false), None, "one strong + one fuzzy is not enough");
        assert!(matches!(v.observe_read(&id("Fog"), false), Some(VoteEvent::Card { votes: 3, .. })), "normal rule still applies");
    }

    #[test]
    fn any_disagreement_blocks_the_fast_path() {
        let mut v = Voter::new(VoteConfig::default());
        assert_eq!(v.observe_read(&id("Lightning Bolt"), true), None);
        assert_eq!(v.observe_read(&id("Lightning Helix"), false), None);
        assert_eq!(v.observe_read(&id("Lightning Bolt"), true), None, "another name was read: wait for the full vote");
        assert!(matches!(v.observe_read(&id("Lightning Bolt"), true), Some(VoteEvent::Card { votes: 3, .. })));
    }

    #[test]
    fn fast_votes_one_and_off() {
        let mut v = Voter::new(VoteConfig { fast_votes: 1, ..Default::default() });
        assert!(v.observe_read(&id("Fog"), true).is_some());
        let mut v = Voter::new(VoteConfig { fast_votes: 0, ..Default::default() });
        assert_eq!(v.observe_read(&id("Fog"), true), None);
        assert_eq!(v.observe_read(&id("Fog"), true), None);
        assert!(v.observe_read(&id("Fog"), true).is_some());
    }

    #[test]
    fn strong_votes_reset_with_the_session() {
        let mut v = Voter::new(VoteConfig::default());
        v.observe_read(&id("Fog"), true);
        v.reset();
        assert_eq!(v.observe_read(&id("Fog"), true), None);
    }

    #[test]
    fn split_votes_wait_for_a_leader() {
        let mut v = Voter::new(VoteConfig::default());
        for n in ["A", "B", "A", "B"] {
            assert_eq!(v.observe(&id(n)), None, "tie must not print");
        }
        assert!(matches!(v.observe(&id("A")), Some(VoteEvent::Card { .. })), "A leads 3-2");
    }

    /// Ryan's scenario: fuzzy frames latch a wrong name, a clear picture later fixes it.
    #[test]
    fn wrong_early_name_is_corrected() {
        let mut v = Voter::new(VoteConfig::default());
        let mut events = vec![];
        for _ in 0..3 {
            events.extend(v.observe(&id("Lightning Helix")));
        }
        for _ in 0..6 {
            events.extend(v.observe(&id("Lightning Bolt")));
        }
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(matches!(&events[0], VoteEvent::Card { id, .. } if id.name == "Lightning Helix"));
        match &events[1] {
            VoteEvent::Corrected { id, previous, votes, previous_votes } => {
                assert_eq!(id.name, "Lightning Bolt");
                assert_eq!(previous, "Lightning Helix");
                assert_eq!((*votes, *previous_votes), (5, 3));
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn occasional_misread_does_not_correct() {
        let mut v = Voter::new(VoteConfig::default());
        for _ in 0..3 {
            v.observe(&id("Fog"));
        }
        for _ in 0..3 {
            assert_eq!(v.observe(&id("Frog")), None);
            assert_eq!(v.observe(&id("Fog")), None);
        }
    }

    #[test]
    fn reset_starts_fresh_session() {
        let mut v = Voter::new(VoteConfig::default());
        for _ in 0..3 {
            v.observe(&id("Fog"));
        }
        v.reset();
        assert_eq!(v.emitted(), None);
        v.observe(&id("Fog"));
        v.observe(&id("Fog"));
        assert!(matches!(v.observe(&id("Fog")), Some(VoteEvent::Card { .. })), "same card again prints again");
    }
}
