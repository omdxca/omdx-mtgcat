// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Keeps the preview overlay steady. The pipeline reports what it saw in each frame it processed
//! (a few times a second, and not at all during a full search, an OCR or a vision read), and that
//! raw stream is jumpy: one frame without a detection removes the outline, a read that flips
//! between "reading" and "poor picture" repaints it every update, a card that moves is redrawn in
//! jumps. The stabilizer sits between the pipeline and the encoder:
//!
//! - persistence: an outline (single card) or a card mark (`--max-card-count K>=2`) stays for [`HOLD`]
//!   after the pipeline last saw it, with its colour and label;
//! - hysteresis: a change of state (colour) must last [`STATE_HOLD`] before it is shown, except
//!   a confident read, which is shown at once;
//! - smoothing: an outline moves a part of the way ([`SMOOTH`]) towards its new position at each
//!   update, and jumps (a different card in the same place) are not smoothed.

use super::overlay::{CardMark, Overlay, PState};
use crate::vision::Quad;
use std::time::{Duration, Instant};

/// How long an outline or mark is kept after the pipeline last saw it.
pub const HOLD: Duration = Duration::from_millis(900);
/// How long a new state must last before it is shown (a confident read is shown at once).
pub const STATE_HOLD: Duration = Duration::from_millis(400);
/// Share of the way an outline moves towards its new position at each update.
pub const SMOOTH: f32 = 0.6;

#[derive(Clone, Debug)]
struct Shown {
    quad: Quad,
    state: PState,
    /// A state that differs from `state`, and since when the pipeline reports it.
    candidate: Option<(PState, Instant)>,
    seen: Instant,
}

impl Shown {
    fn new(quad: Quad, state: PState, now: Instant) -> Self {
        Shown { quad, state, candidate: None, seen: now }
    }

    fn update(&mut self, quad: Quad, state: PState, now: Instant) {
        self.quad = smooth(&self.quad, &quad);
        self.seen = now;
        if state == self.state {
            self.candidate = None;
        } else if state == PState::Confident {
            self.state = state;
            self.candidate = None;
        } else {
            match self.candidate {
                Some((c, since)) if c == state => {
                    if now.duration_since(since) >= STATE_HOLD {
                        self.state = state;
                        self.candidate = None;
                    }
                }
                _ => self.candidate = Some((state, now)),
            }
        }
    }
}

fn centre(q: &Quad) -> (f32, f32) {
    (q.iter().map(|p| p.0).sum::<f32>() / 4.0, q.iter().map(|p| p.1).sum::<f32>() / 4.0)
}

fn extent(q: &Quad) -> f32 {
    let xs = q.iter().map(|p| p.0);
    let ys = q.iter().map(|p| p.1);
    let w = xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min);
    let h = ys.clone().fold(f32::MIN, f32::max) - ys.fold(f32::MAX, f32::min);
    w.max(h).max(1.0)
}

/// Moves `old` part of the way to `new`; a jump of more than half the card's size is taken as is.
fn smooth(old: &Quad, new: &Quad) -> Quad {
    let (a, b) = (centre(old), centre(new));
    let dist = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    if dist > 0.5 * extent(old) {
        return *new;
    }
    let mut q = *new;
    for i in 0..4 {
        q[i] = (old[i].0 + (new[i].0 - old[i].0) * SMOOTH, old[i].1 + (new[i].1 - old[i].1) * SMOOTH);
    }
    q
}

#[derive(Clone, Debug)]
struct HeldMark {
    mark: CardMark,
    shown: Shown,
}

/// See the module documentation. `update` takes the pipeline's overlay, `view` gives the one to draw.
#[derive(Debug, Default)]
pub struct Stabilizer {
    raw: Option<Overlay>,
    single: Option<(Shown, Overlay)>,
    marks: Vec<HeldMark>,
}

impl Stabilizer {
    pub fn update(&mut self, ov: Overlay) {
        self.update_at(ov, Instant::now());
    }

    pub fn view(&self) -> Overlay {
        self.view_at(Instant::now())
    }

    pub fn update_at(&mut self, ov: Overlay, now: Instant) {
        // single card
        match ov.quad {
            Some(q) => match &mut self.single {
                Some((s, last)) => {
                    s.update(q, ov.state, now);
                    *last = ov.clone();
                }
                None => self.single = Some((Shown::new(q, ov.state, now), ov.clone())),
            },
            None => {} // kept (until HOLD is over) by `view_at`
        }
        // several cards: upsert by track
        for m in &ov.cards {
            match self.marks.iter_mut().find(|h| h.mark.track == m.track) {
                Some(h) => {
                    h.shown.update(m.quad, m.state, now);
                    h.mark = m.clone();
                }
                None => self.marks.push(HeldMark { mark: m.clone(), shown: Shown::new(m.quad, m.state, now) }),
            }
        }
        // A card that lost its track number and got a new one (the old mark is not reported any
        // more, and a reported mark sits on it) is one card, not two outlines.
        let reported: Vec<Quad> = ov.cards.iter().map(|m| m.quad).collect();
        let tracks: Vec<u32> = ov.cards.iter().map(|m| m.track).collect();
        self.marks.retain(|h| {
            if tracks.contains(&h.mark.track) {
                return true;
            }
            let c = centre(&h.shown.quad);
            !reported.iter().any(|q| {
                let d = centre(q);
                ((c.0 - d.0).powi(2) + (c.1 - d.1).powi(2)).sqrt() < 0.4 * extent(&h.shown.quad)
            })
        });
        self.marks.retain(|h| now.duration_since(h.shown.seen) < HOLD);
        self.raw = Some(ov);
    }

    pub fn view_at(&self, now: Instant) -> Overlay {
        let Some(raw) = &self.raw else { return Overlay::default() };
        let mut out = raw.clone();
        if let Some((s, last)) = &self.single {
            if raw.quad.is_some() {
                out.quad = Some(s.quad);
                out.state = s.state;
            } else if now.duration_since(s.seen) < HOLD {
                // a frame (or several) without a detection: keep what was shown
                out.quad = Some(s.quad);
                out.state = s.state;
                out.guess = last.guess.clone();
                out.rot180 = last.rot180;
                out.reason = last.reason.clone();
            }
        }
        out.cards = self
            .marks
            .iter()
            .filter(|h| now.duration_since(h.shown.seen) < HOLD)
            .map(|h| CardMark { quad: h.shown.quad, state: h.shown.state, ..h.mark.clone() })
            .collect();
        if out.cards.is_empty() && out.quad.is_none() {
            out.state = PState::Searching;
        } else if !out.cards.is_empty() && raw.cards.is_empty() {
            // marks are being held although the pipeline reports none
            out.state = PState::Reading;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x: f32) -> Quad {
        [(x, 10.0), (x + 100.0, 10.0), (x + 100.0, 150.0), (x, 150.0)]
    }

    fn single(x: Option<f32>, state: PState, t: Instant) -> Overlay {
        Overlay { quad: x.map(quad), state, updated: t, ..Default::default() }
    }

    fn mark(track: u32, x: f32, state: PState) -> CardMark {
        CardMark { track, quad: quad(x), state, rot180: false, name: None, guess: None, price: None, set_tag: String::new(), reason: String::new() }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn outline_survives_frames_without_a_detection_then_goes() {
        let t0 = Instant::now();
        let mut s = Stabilizer::default();
        s.update_at(single(Some(100.0), PState::Reading, t0), t0);
        // detections drop out: the pipeline reports no quad and "searching"
        s.update_at(single(None, PState::Searching, t0 + ms(100)), t0 + ms(100));
        let v = s.view_at(t0 + ms(300));
        assert_eq!(v.quad, Some(quad(100.0)), "outline kept");
        assert_eq!(v.state, PState::Reading, "colour kept, not 'searching'");
        // the card is back: no gap
        s.update_at(single(Some(104.0), PState::Reading, t0 + ms(400)), t0 + ms(400));
        assert!(s.view_at(t0 + ms(410)).quad.is_some());
        // really gone
        s.update_at(single(None, PState::Searching, t0 + ms(500)), t0 + ms(500));
        let v = s.view_at(t0 + ms(400) + HOLD + ms(10));
        assert!(v.quad.is_none() && v.state == PState::Searching, "dropped after HOLD");
    }

    #[test]
    fn colour_changes_need_to_last_but_confident_is_immediate() {
        let t0 = Instant::now();
        let mut s = Stabilizer::default();
        s.update_at(single(Some(0.0), PState::Reading, t0), t0);
        // one blurry frame, then reading again: no flash of orange
        s.update_at(single(Some(0.0), PState::Poor, t0 + ms(100)), t0 + ms(100));
        assert_eq!(s.view_at(t0 + ms(100)).state, PState::Reading);
        s.update_at(single(Some(0.0), PState::Reading, t0 + ms(200)), t0 + ms(200));
        s.update_at(single(Some(0.0), PState::Poor, t0 + ms(300)), t0 + ms(300));
        s.update_at(single(Some(0.0), PState::Poor, t0 + ms(500)), t0 + ms(500));
        assert_eq!(s.view_at(t0 + ms(500)).state, PState::Reading, "not yet");
        s.update_at(single(Some(0.0), PState::Poor, t0 + ms(750)), t0 + ms(750));
        assert_eq!(s.view_at(t0 + ms(750)).state, PState::Poor, "lasted STATE_HOLD");
        s.update_at(single(Some(0.0), PState::Confident, t0 + ms(800)), t0 + ms(800));
        assert_eq!(s.view_at(t0 + ms(800)).state, PState::Confident, "confident at once");
    }

    #[test]
    fn outline_glides_but_a_jump_is_taken_as_is() {
        let t0 = Instant::now();
        let mut s = Stabilizer::default();
        s.update_at(single(Some(100.0), PState::Reading, t0), t0);
        s.update_at(single(Some(110.0), PState::Reading, t0 + ms(100)), t0 + ms(100));
        let x = s.view_at(t0 + ms(100)).quad.unwrap()[0].0;
        assert!(x > 100.0 && x < 110.0, "moved part of the way: {x}");
        s.update_at(single(Some(600.0), PState::Reading, t0 + ms(200)), t0 + ms(200));
        assert_eq!(s.view_at(t0 + ms(200)).quad, Some(quad(600.0)), "another card elsewhere: no glide");
    }

    #[test]
    fn card_marks_are_kept_per_track_and_expire() {
        let t0 = Instant::now();
        let mut s = Stabilizer::default();
        let both = Overlay { cards: vec![mark(1, 0.0, PState::Confident), mark(2, 300.0, PState::Reading)], updated: t0, ..Default::default() };
        s.update_at(both, t0);
        // card 2 is missed in the next frames
        for i in 1..4u64 {
            let only1 = Overlay { cards: vec![mark(1, 0.0, PState::Confident)], updated: t0 + ms(100 * i), ..Default::default() };
            s.update_at(only1, t0 + ms(100 * i));
        }
        let v = s.view_at(t0 + ms(350));
        assert_eq!(v.cards.iter().map(|c| c.track).collect::<Vec<_>>(), [1, 2], "card 2 still marked");
        // card 2 never comes back; card 1 stays
        for i in 4..14u64 {
            let only1 = Overlay { cards: vec![mark(1, 0.0, PState::Confident)], updated: t0 + ms(100 * i), ..Default::default() };
            s.update_at(only1, t0 + ms(100 * i));
        }
        let v = s.view_at(t0 + ms(1350));
        assert_eq!(v.cards.iter().map(|c| c.track).collect::<Vec<_>>(), [1], "card 2 expired");
    }

    #[test]
    fn a_card_that_gets_a_new_track_is_not_drawn_twice() {
        let t0 = Instant::now();
        let mut s = Stabilizer::default();
        s.update_at(Overlay { cards: vec![mark(1, 50.0, PState::Reading)], updated: t0, ..Default::default() }, t0);
        // the card was lost and found again as #2, in the same place; the old mark is not reported
        s.update_at(Overlay { cards: vec![mark(2, 54.0, PState::Reading)], updated: t0 + ms(300), ..Default::default() }, t0 + ms(300));
        let v = s.view_at(t0 + ms(310));
        assert_eq!(v.cards.iter().map(|c| c.track).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn nothing_seen_is_searching() {
        let s = Stabilizer::default();
        let v = s.view_at(Instant::now());
        assert!(v.quad.is_none() && v.cards.is_empty() && v.state == PState::Searching);
    }
}
