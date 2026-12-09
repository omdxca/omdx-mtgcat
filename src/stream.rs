// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Pure per-frame state machine combining the tracker (which physical card is
//! in view) and the voter (what its name is). No I/O, so it is unit tested with
//! scripted frame sequences.

use crate::catalog::CardIdentity;
use crate::tracker::{Track, TrackConfig, Tracker};
use crate::vote::{VoteConfig, VoteEvent, Voter};

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// A card came into view (first sighting) or replaced another (swap).
    Session { session: u64, swapped: bool },
    /// The card left the view.
    Gone { session: u64 },
    /// Print: a card name decided for this session.
    Card { session: u64, id: CardIdentity, votes: u32 },
    /// Print: the same physical card turned out to be a different name.
    Corrected { session: u64, id: CardIdentity, previous: String, votes: u32 },
}

pub struct CardStream {
    pub tracker: Tracker,
    pub voter: Voter,
}

impl CardStream {
    pub fn new(t: TrackConfig, v: VoteConfig) -> Self {
        CardStream { tracker: Tracker::new(t), voter: Voter::new(v) }
    }

    /// Update presence for this frame. Call before `observe`.
    pub fn track(&mut self, now: f64, hash: Option<u64>) -> (Track, Option<StreamEvent>) {
        let prev_session = self.tracker.session;
        let mut t = self.tracker.update(now, hash);
        // Before anything was printed, a "swap" is far more likely the detector
        // settling on a better outline of the same card than a real swap. Keep
        // the votes; the tracker has re-anchored on the new appearance.
        if t == Track::Swapped && self.voter.emitted().is_none() {
            self.tracker.session = prev_session;
            t = Track::Same;
        }
        let ev = match t {
            Track::NewCard | Track::Swapped => {
                self.voter.reset();
                Some(StreamEvent::Session { session: self.tracker.session, swapped: t == Track::Swapped })
            }
            Track::Gone => {
                self.voter.reset();
                Some(StreamEvent::Gone { session: prev_session })
            }
            _ => None,
        };
        (t, ev)
    }

    /// Feed a confident read for the card currently in view.
    pub fn observe(&mut self, id: &CardIdentity) -> Option<StreamEvent> {
        self.observe_read(id, false)
    }

    /// As `observe`; `strong` reads can print early (see `VoteConfig::fast_votes`).
    pub fn observe_read(&mut self, id: &CardIdentity, strong: bool) -> Option<StreamEvent> {
        if !self.tracker.in_session() {
            return None;
        }
        let session = self.tracker.session;
        self.voter.observe_read(id, strong).map(|e| match e {
            VoteEvent::Card { id, votes } => StreamEvent::Card { session, id, votes },
            VoteEvent::Corrected { id, previous, votes, .. } => StreamEvent::Corrected { session, id, previous, votes },
        })
    }

    /// Run one frame: track, then (optionally) observe. Returns all events.
    /// (The live pipeline calls `track`/`observe` separately to skip OCR on
    /// frames that don't need it; tests use this.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn step(&mut self, now: f64, hash: Option<u64>, read: Option<&CardIdentity>) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        let (t, ev) = self.track(now, hash);
        out.extend(ev);
        if matches!(t, Track::NewCard | Track::Swapped | Track::Same) {
            if let Some(id) = read {
                out.extend(self.observe(id));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: &str) -> CardIdentity {
        CardIdentity { name: n.into(), oracle_id: n.into(), face: None, set: None }
    }
    const HA: u64 = 0x0123_4567_89ab_cdef;
    const HB: u64 = !HA; // completely different art
    const HC: u64 = 0xffff_0000_ffff_0000;

    fn printed(ev: &[StreamEvent]) -> Vec<String> {
        ev.iter()
            .filter_map(|e| match e {
                StreamEvent::Card { id, session, .. } => Some(format!("card {session} {}", id.name)),
                StreamEvent::Corrected { id, previous, session, .. } => Some(format!("corrected {session} {} <- {previous}", id.name)),
                _ => None,
            })
            .collect()
    }

    /// Cards swapped back to back: no empty frame between A, B, C, then A again.
    #[test]
    fn back_to_back_swaps_are_new_cards() {
        let mut s = CardStream::new(TrackConfig::default(), VoteConfig::default());
        let mut ev = vec![];
        let mut t = 0.0;
        for (h, n) in [(HA, "Fog"), (HB, "Lightning Bolt"), (HC, "Counterspell"), (HA, "Fog")] {
            for _ in 0..5 {
                t += 0.25;
                ev.extend(s.step(t, Some(h), Some(&id(n))));
            }
        }
        assert_eq!(printed(&ev), vec!["card 1 Fog", "card 2 Lightning Bolt", "card 3 Counterspell", "card 4 Fog"]);
        let swaps = ev.iter().filter(|e| matches!(e, StreamEvent::Session { swapped: true, .. })).count();
        assert_eq!(swaps, 3);
        assert!(!ev.iter().any(|e| matches!(e, StreamEvent::Corrected { .. })), "a swap is never a correction");
    }

    /// Swap happens while the new card's title is still unreadable (no reads):
    /// the old name must not carry over and the new one prints after its own votes.
    #[test]
    fn swap_with_unreadable_frames_between() {
        let mut s = CardStream::new(TrackConfig::default(), VoteConfig::default());
        let mut ev = vec![];
        for i in 0..4 {
            ev.extend(s.step(i as f64 * 0.25, Some(HA), Some(&id("Fog"))));
        }
        for i in 4..8 {
            ev.extend(s.step(i as f64 * 0.25, Some(HB), None));
        }
        for i in 8..11 {
            ev.extend(s.step(i as f64 * 0.25, Some(HB), Some(&id("Fog"))));
        }
        // A second copy of the same card swapped in prints again (new session).
        assert_eq!(printed(&ev), vec!["card 1 Fog", "card 2 Fog"]);
    }

    /// Same physical card, early reads wrong, later reads right -> corrected, same session.
    #[test]
    fn correction_stays_in_session() {
        let mut s = CardStream::new(TrackConfig::default(), VoteConfig::default());
        let mut ev = vec![];
        let mut t = 0.0;
        for n in ["Lightning Helix"; 3].into_iter().chain(["Lightning Bolt"; 6]) {
            t += 0.25;
            ev.extend(s.step(t, Some(HA), Some(&id(n))));
        }
        assert_eq!(printed(&ev), vec!["card 1 Lightning Helix", "corrected 1 Lightning Bolt <- Lightning Helix"]);
    }

    #[test]
    fn early_reanchor_keeps_votes() {
        let mut s = CardStream::new(TrackConfig::default(), VoteConfig::default());
        let mut ev = vec![];
        // two reads on a poor first outline, then the outline (hash) changes
        ev.extend(s.step(0.1, Some(HA), Some(&id("Fog"))));
        ev.extend(s.step(0.2, Some(HA), Some(&id("Fog"))));
        for i in 0..4 {
            ev.extend(s.step(0.3 + i as f64 * 0.1, Some(HB), None));
        }
        ev.extend(s.step(0.8, Some(HB), Some(&id("Fog"))));
        assert_eq!(printed(&ev), vec!["card 1 Fog"]);
        assert!(!ev.iter().any(|e| matches!(e, StreamEvent::Session { swapped: true, .. })));
    }

    #[test]
    fn remove_and_present_again_prints_twice() {
        let mut s = CardStream::new(TrackConfig::default(), VoteConfig::default());
        let mut ev = vec![];
        let mut t = 0.0;
        for h in [Some(HA); 4].into_iter().chain([None; 6]).chain([Some(HA); 4]) {
            t += 0.25;
            ev.extend(s.step(t, h, h.map(|_| id("Fog")).as_ref()));
        }
        assert_eq!(printed(&ev), vec!["card 1 Fog", "card 2 Fog"]);
        assert!(ev.iter().any(|e| matches!(e, StreamEvent::Gone { session: 1 })));
    }
}
