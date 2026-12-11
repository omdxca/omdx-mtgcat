// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! `--hires-still`: when a card's set stays ambiguous, take a few frames in the camera's largest
//! mode (2304x1536 on the C920) and read the collector line there. This module is the trigger
//! logic only (no camera, no clock: it is fed frame times), so it can be tested on its own.

use std::collections::HashMap;

/// When a still is taken and how often.
#[derive(Debug, Clone, Copy)]
pub struct PolicyConfig {
    /// The set must have stayed ambiguous for this long (seconds, on the frame clock).
    pub after: f64,
    /// No new still sooner than this after the last one ended.
    pub cooldown: f64,
    /// The same card name, after a still that did not settle it, waits this long before another
    /// try in a later card session (the card was put down and picked up again).
    pub retry_same: f64,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        PolicyConfig { after: 1.0, cooldown: 8.0, retry_same: 30.0 }
    }
}

/// Decides when to take a hi-res still. One per card session and card name; a cooldown between
/// stills; a card name that a still could not settle is not tried again for `retry_same` seconds.
#[derive(Debug, Default)]
pub struct Policy {
    pub cfg: PolicyConfig,
    /// (session, name) whose set is ambiguous, and since when.
    amb: Option<(u64, String, f64)>,
    /// (session, name) already tried.
    tried: Vec<(u64, String)>,
    /// Card name -> end time of a still that did not settle it.
    failed: HashMap<String, f64>,
    last_end: Option<f64>,
}

impl Policy {
    pub fn new(cfg: PolicyConfig) -> Policy {
        Policy { cfg, ..Default::default() }
    }

    /// A read at time `t` in card `session`: `ambiguous` is the card's name when its picture match
    /// has an ambiguous set, None when the set is known. Returns true when a still should be taken.
    pub fn observe(&mut self, t: f64, session: u64, ambiguous: Option<&str>) -> bool {
        let Some(name) = ambiguous else {
            self.amb = None;
            return false;
        };
        match &self.amb {
            Some((s, n, _)) if *s == session && n == name => {}
            _ => self.amb = Some((session, name.to_string(), t)),
        }
        let since = self.amb.as_ref().map_or(t, |a| a.2);
        if t - since < self.cfg.after {
            return false;
        }
        if self.tried.iter().any(|(s, n)| *s == session && n == name) {
            return false;
        }
        if self.last_end.is_some_and(|e| t - e < self.cfg.cooldown) {
            return false;
        }
        if self.failed.get(name).is_some_and(|&e| t - e < self.cfg.retry_same) {
            return false;
        }
        true
    }

    /// A still was taken for (session, name) and ended at `t`; `settled`: it settled the set.
    pub fn done(&mut self, t: f64, session: u64, name: &str, settled: bool) {
        if self.tried.len() > 256 {
            self.tried.clear();
        }
        self.tried.push((session, name.to_string()));
        self.last_end = Some(t);
        if settled {
            self.failed.remove(name);
        } else {
            self.failed.insert(name.to_string(), t);
        }
        self.amb = None;
    }
}

/// What a hi-res still found, for the log and the summary.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// Frames read (after the settle time) and how many showed the card.
    pub frames: u32,
    pub with_card: u32,
    /// The printing chosen ("mm2 #4"), if any.
    pub label: Option<String>,
    /// Card height in the hi-res frames (pixels), the largest seen.
    pub card_px: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_until_ambiguous_for_a_while() {
        let mut p = Policy::new(PolicyConfig { after: 1.0, cooldown: 8.0, retry_same: 30.0 });
        assert!(!p.observe(0.0, 1, Some("Karn Liberated")));
        assert!(!p.observe(0.5, 1, Some("Karn Liberated")));
        assert!(p.observe(1.0, 1, Some("Karn Liberated")));
    }

    #[test]
    fn a_known_set_or_another_card_restarts_the_wait() {
        let mut p = Policy::new(PolicyConfig::default());
        assert!(!p.observe(0.0, 1, Some("Karn Liberated")));
        assert!(!p.observe(0.8, 1, None), "set known");
        assert!(!p.observe(1.2, 1, Some("Karn Liberated")), "wait starts again");
        assert!(!p.observe(1.9, 1, Some("Fog")), "another name");
        assert!(!p.observe(2.5, 1, Some("Fog")));
        assert!(p.observe(2.9, 1, Some("Fog")));
        assert!(!p.observe(3.0, 2, Some("Fog")), "new session: wait again");
    }

    #[test]
    fn once_per_card_with_cooldown_and_no_endless_retries() {
        let mut p = Policy::new(PolicyConfig { after: 1.0, cooldown: 8.0, retry_same: 30.0 });
        p.observe(0.0, 1, Some("Karn Liberated"));
        assert!(p.observe(1.0, 1, Some("Karn Liberated")));
        p.done(4.0, 1, "Karn Liberated", false);
        for i in 0..100 {
            assert!(!p.observe(4.0 + i as f64 * 0.25, 1, Some("Karn Liberated")), "same card session: never again");
        }
        // same card, new session (picked up again): not before retry_same after a failed still
        p.observe(20.0, 2, Some("Karn Liberated"));
        assert!(!p.observe(25.0, 2, Some("Karn Liberated")));
        assert!(p.observe(34.0, 2, Some("Karn Liberated")));
        // another card soon after a still: cooldown
        p.done(36.0, 2, "Karn Liberated", true);
        p.observe(37.0, 3, Some("Fog"));
        assert!(!p.observe(38.5, 3, Some("Fog")), "cooldown");
        assert!(p.observe(44.0, 3, Some("Fog")));
        // a settled card in a new session may be tried again after the cooldown
        p.done(46.0, 3, "Fog", true);
        p.observe(60.0, 4, Some("Karn Liberated"));
        assert!(p.observe(61.0, 4, Some("Karn Liberated")));
    }
}
