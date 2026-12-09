// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Card presence and swap detection: decides when a new card session starts.
//!
//! A session ends when no card has been seen for `absent_secs`, or when the
//! card's appearance (perceptual hash of the art box of the warped card) jumps
//! by more than `swap_bits` for `swap_frames` consecutive frames. That catches a
//! quick swap where one card replaces another with no empty frame in between.
//! Name changes *within* a session are corrections, handled by the voter.

#[derive(Debug, Clone, Copy)]
pub struct TrackConfig {
    pub absent_secs: f64,
    pub swap_bits: u32,
    pub swap_frames: u32,
}

impl Default for TrackConfig {
    fn default() -> Self {
        TrackConfig { absent_secs: 0.8, swap_bits: 20, swap_frames: 3 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    /// No card now and none in the current session.
    Empty,
    /// First sighting of a card (new session).
    NewCard,
    /// Different card replaced the previous one without an empty gap (new session).
    Swapped,
    /// Same card as before.
    Same,
    /// Appearance jumped; might be a swap in progress or one bad frame.
    /// Reads from such frames are not counted for either card.
    Changing,
    /// No card in this frame, but the session is still within the absence grace period.
    Missing,
    /// The card has been gone for `absent_secs`; the session ended.
    Gone,
}

#[derive(Debug, Default)]
pub struct Tracker {
    pub cfg: TrackConfig,
    reference: Option<u64>,
    last_seen: f64,
    pending: u32,
    /// Appearance of the would-be new card; frames must agree with it.
    candidate: Option<u64>,
    pub session: u64,
}

pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

impl Tracker {
    pub fn new(cfg: TrackConfig) -> Self {
        Tracker { cfg, ..Default::default() }
    }

    pub fn reference(&self) -> Option<u64> {
        self.reference
    }

    pub fn in_session(&self) -> bool {
        self.reference.is_some()
    }

    /// `hash` is the card's perceptual hash for this frame, or None if no card was found.
    pub fn update(&mut self, now: f64, hash: Option<u64>) -> Track {
        match (hash, self.reference) {
            (None, None) => Track::Empty,
            (None, Some(_)) => {
                self.pending = 0;
                self.candidate = None;
                if now - self.last_seen >= self.cfg.absent_secs {
                    self.reference = None;
                    Track::Gone
                } else {
                    Track::Missing
                }
            }
            (Some(h), None) => {
                self.reference = Some(h);
                self.last_seen = now;
                self.pending = 0;
                self.session += 1;
                Track::NewCard
            }
            (Some(h), Some(r)) => {
                self.last_seen = now;
                if hamming(h, r) > self.cfg.swap_bits {
                    // A real swap shows the SAME new card for several frames;
                    // detection jitter gives hashes that disagree with each other.
                    match self.candidate {
                        Some(c) if hamming(h, c) <= self.cfg.swap_bits => self.pending += 1,
                        _ => {
                            self.candidate = Some(h);
                            self.pending = 1;
                        }
                    }
                    if self.pending >= self.cfg.swap_frames {
                        self.reference = Some(h);
                        self.pending = 0;
                        self.candidate = None;
                        self.session += 1;
                        return Track::Swapped;
                    }
                    Track::Changing
                } else {
                    // follow slow drift (lighting, small moves)
                    self.reference = Some(h);
                    self.pending = 0;
                    self.candidate = None;
                    Track::Same
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: u64 = 0x0f0f_0f0f_0f0f_0f0f;
    const B: u64 = 0xf0f0_f0f0_f0f0_f0f0; // 64 bits away from A
    const A2: u64 = A ^ 0b1011; // 3 bits of noise

    #[test]
    fn appear_stay_leave() {
        let mut t = Tracker::new(TrackConfig::default());
        assert_eq!(t.update(0.0, None), Track::Empty);
        assert_eq!(t.update(0.1, Some(A)), Track::NewCard);
        assert_eq!(t.update(0.2, Some(A2)), Track::Same);
        assert_eq!(t.update(0.3, None), Track::Missing);
        assert_eq!(t.update(0.5, Some(A)), Track::Same, "brief dropout keeps the session");
        assert_eq!(t.update(0.9, None), Track::Missing);
        assert_eq!(t.update(1.4, None), Track::Gone);
        assert_eq!(t.update(1.5, None), Track::Empty);
        assert_eq!(t.update(1.6, Some(A)), Track::NewCard);
        assert_eq!(t.session, 2);
    }

    #[test]
    fn jittery_frames_that_disagree_are_not_a_swap() {
        let mut t = Tracker::new(TrackConfig::default());
        t.update(0.0, Some(A));
        let noise = [0x1234_5678_9abc_def0u64, 0xfedc_ba98_7654_3210, 0x0ff0_0ff0_f00f_f00f, 0x5555_aaaa_5555_aaaa];
        for (i, n) in noise.iter().enumerate() {
            assert_ne!(t.update(0.1 * (i + 1) as f64, Some(*n)), Track::Swapped);
        }
        assert_eq!(t.session, 1);
    }

    #[test]
    fn one_odd_frame_is_not_a_swap() {
        let mut t = Tracker::new(TrackConfig::default());
        t.update(0.0, Some(A));
        assert_eq!(t.update(0.1, Some(B)), Track::Changing, "motion blur / glare frame");
        assert_eq!(t.update(0.2, Some(A2)), Track::Same);
        assert_eq!(t.session, 1);
    }
}
