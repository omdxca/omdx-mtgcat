// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Focus control. The C920's continuous autofocus tends to focus on the
//! background when a card is held 15 cm from the lens, which leaves the title
//! blurry. `Sweeper` is the pure search logic (no camera, no clock: it is fed
//! timestamps and sharpness numbers); `FocusCtl` connects it to the camera.
//!
//! The search: switch autofocus off, visit a coarse grid of focus positions
//! (from the near end, where cards are), wait for the lens to settle after
//! every move, take a few sharpness samples at each position and keep the
//! median, stop early once the sharpness has clearly fallen away after a
//! peak, refine in single steps around the peak, then move to the best
//! position and lock. It starts over when a new card session begins and the
//! locked position is no longer sharp, or when sharpness collapses.
//!
//! The locked position is remembered (a small state file). Next start goes
//! straight there, so the first read does not wait for a search; a short
//! fine-tune (a few positions either side) runs while reading continues, and
//! the full search only happens if nothing near the remembered position is
//! sharp.

use crate::capture::controls::{Cam, CID_FOCUS_ABSOLUTE, CID_FOCUS_AUTO};
use std::collections::VecDeque;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusMode {
    /// Leave the camera's continuous autofocus on.
    Auto,
    /// Autofocus off, search for the sharpest position (default).
    Sweep,
    /// Autofocus off, this focus_absolute value.
    Fixed(i64),
}

impl FromStr for FocusMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(FocusMode::Auto),
            "sweep" => Ok(FocusMode::Sweep),
            n => n.parse::<i64>().map(FocusMode::Fixed).map_err(|_| format!("expected auto, sweep or a number, got {s:?}")),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub min: i64,
    pub max: i64,
    pub step: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct SweepConfig {
    /// Distance between coarse positions.
    pub coarse: i64,
    /// Refine this far each side of the coarse peak, in single steps.
    pub fine_span: i64,
    /// Seconds to wait after moving the lens before measuring.
    pub settle: f64,
    /// Measurements per position (the median is used).
    pub samples: usize,
    /// Stop the coarse pass after two positions in a row below this fraction of the best.
    pub stop_ratio: f64,
    /// Locked sharpness below this fraction of the reference counts as lost focus.
    pub relock_ratio: f64,
    /// ... for this many measurements in a row.
    pub relock_after: usize,
    /// On a new card, keep the lock when sharpness is at least this fraction of the reference.
    pub keep_ratio: f64,
    /// Fine-tune this far each side of a remembered position (0 = just use it).
    pub tune_span: i64,
    /// Sharpness that counts as good enough to keep a remembered position.
    pub min_good: f64,
}

impl Default for SweepConfig {
    fn default() -> Self {
        SweepConfig { coarse: 25, fine_span: 10, settle: 0.45, samples: 3, stop_ratio: 0.5, relock_ratio: 0.5, relock_after: 8, keep_ratio: 0.6, tune_span: 10, min_good: 20.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Coarse,
    Fine,
    /// Short check around a remembered position (reading continues meanwhile).
    Tune,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Sample,
    /// After moving to the winner: measure it to set the reference, then lock.
    Confirm,
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    Moving { until: f64, then: Then },
    Sampling { got: Vec<f64>, then: Then },
    /// New card: measure at the current position before deciding to search.
    Verify { got: Vec<f64> },
    Locked { low: usize },
}

pub struct Sweeper {
    cfg: SweepConfig,
    range: Range,
    phase: Phase,
    stage: Stage,
    queue: VecDeque<i64>,
    results: Vec<(i64, f64)>,
    current: i64,
    reference: f64,
    total: usize,
    started: f64,
    pub sweeps: u32,
    /// A remembered position is being checked (reads are not paused).
    tuning: bool,
    /// Messages for the caller to print (drained by `take_log`).
    log: Vec<String>,
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[s.len() / 2]
}

impl Sweeper {
    pub fn new(cfg: SweepConfig, range: Range, current: i64) -> Sweeper {
        Sweeper { cfg, range, phase: Phase::Idle, stage: Stage::Coarse, queue: VecDeque::new(), results: Vec::new(), current, reference: 0.0, total: 0, started: 0.0, sweeps: 0, tuning: false, log: Vec::new() }
    }

    /// Start from a remembered position: the caller sets the lens there now; the
    /// first card frames fine-tune around it instead of a full search.
    pub fn remembered(cfg: SweepConfig, range: Range, v: i64) -> Sweeper {
        let mut s = Sweeper::new(cfg, range, v);
        s.current = s.snap(v);
        s.tuning = true;
        s
    }

    pub fn is_tuning(&self) -> bool {
        self.tuning
    }

    /// Locked position and its sharpness, when locked on something sharp.
    pub fn locked_at(&self) -> Option<(i64, f64)> {
        (matches!(self.phase, Phase::Locked { .. }) && self.reference >= self.cfg.min_good).then_some((self.current, self.reference))
    }

    #[cfg(test)]
    pub fn current(&self) -> i64 {
        self.current
    }

    #[cfg(test)]
    pub fn reference(&self) -> f64 {
        self.reference
    }

    /// Searching in a way that should pause reading (not the fine-tune).
    pub fn is_sweeping(&self) -> bool {
        !self.tuning && (matches!(self.phase, Phase::Moving { .. } | Phase::Sampling { .. } | Phase::Verify { .. }) || self.phase == Phase::Idle)
    }

    #[cfg(test)]
    pub fn is_locked(&self) -> bool {
        matches!(self.phase, Phase::Locked { .. })
    }

    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    pub fn status(&self) -> String {
        match &self.phase {
            Phase::Locked { .. } => format!("focus {} (locked)", self.current),
            _ if self.tuning => format!("focus {} (fine-tune)", self.current),
            Phase::Idle => "focus: waiting".to_string(),
            _ => format!("focus {} (searching {}/{})", self.current, self.results.len() + 1, self.results.len() + 1 + self.queue.len()),
        }
    }

    fn snap(&self, v: i64) -> i64 {
        let r = self.range;
        let v = v.clamp(r.min, r.max);
        r.min + ((v - r.min) as f64 / r.step as f64).round() as i64 * r.step
    }

    /// Move the lens; returns the value to set.
    fn goto(&mut self, t: f64, v: i64, then: Then) -> Option<i64> {
        self.goto_forced(t, v, then, false)
    }

    /// `force`: wait for the lens even if the value is unchanged (it may still be drifting, e.g. just after autofocus was switched off).
    fn goto_forced(&mut self, t: f64, v: i64, then: Then, force: bool) -> Option<i64> {
        let moved = force || v != self.current;
        self.current = v;
        self.phase = Phase::Moving { until: if moved { t + self.cfg.settle } else { t }, then };
        Some(v)
    }

    fn start_sweep(&mut self, t: f64) -> Option<i64> {
        self.sweeps += 1;
        self.started = t;
        self.stage = Stage::Coarse;
        self.results.clear();
        let r = self.range;
        let mut q = VecDeque::new();
        let mut v = r.max;
        while v > r.min {
            q.push_back(self.snap(v));
            v -= self.cfg.coarse;
        }
        q.push_back(r.min);
        self.queue = q;
        self.total = self.queue.len();
        let first = self.queue.pop_front().unwrap();
        self.log.push(format!("focus sweep {} started ({} coarse positions)", self.sweeps, self.total));
        self.goto_forced(t, first, Then::Sample, true)
    }

    fn start_tune(&mut self, t: f64) -> Option<i64> {
        self.started = t;
        self.stage = Stage::Tune;
        self.results.clear();
        let (v, step) = (self.current, self.range.step.max(1));
        let mut q = VecDeque::new();
        let mut d = step;
        // remembered position first (the read is already running there), then below, then above
        let mut below = Vec::new();
        let mut above = Vec::new();
        while d <= self.cfg.tune_span {
            below.push(self.snap(v - d));
            above.push(self.snap(v + d));
            d += step;
        }
        for c in below.into_iter().chain(above) {
            if c != v && !q.contains(&c) {
                q.push_back(c);
            }
        }
        self.queue = q;
        self.total = self.queue.len() + 1;
        self.log.push(format!("focus: starting at remembered position {v}; fine-tuning ±{} while reading", self.cfg.tune_span));
        self.goto_forced(t, v, Then::Sample, true)
    }

    /// A new card session began (or a swap). Search again unless the current
    /// position is still sharp.
    pub fn restart(&mut self, t: f64) -> Option<i64> {
        if self.tuning {
            return None; // keep checking the remembered position
        }
        match self.phase {
            Phase::Locked { .. } if self.reference > 0.0 => {
                self.phase = Phase::Verify { got: Vec::new() };
                None
            }
            Phase::Idle => None, // the first measurement starts the first sweep
            _ => self.start_sweep(t),
        }
    }

    fn best(&self) -> Option<(i64, f64)> {
        self.results.iter().copied().fold(None, |b, r| match b {
            Some(x) if x.1 >= r.1 => Some(x),
            _ => Some(r),
        })
    }

    fn advance(&mut self, t: f64) -> Option<i64> {
        if self.stage == Stage::Tune && self.queue.is_empty() {
            let best = self.best().unwrap_or((self.current, 0.0));
            if best.1 < self.cfg.min_good {
                self.tuning = false;
                self.log.push(format!("focus: nothing sharp near the remembered position (best {}:{:.1}); full search", best.0, best.1));
                return self.start_sweep(t);
            }
            return self.finish(t);
        }
        if self.stage == Stage::Coarse {
            let best = self.best().map_or(0.0, |b| b.1);
            let n = self.results.len();
            let fallen = n >= 3 && best > 0.0 && self.results[n - 1].1 < self.cfg.stop_ratio * best && self.results[n - 2].1 < self.cfg.stop_ratio * best;
            if fallen || self.queue.is_empty() {
                // Refine around the coarse peak.
                let (b, _) = self.best().unwrap();
                let step = self.range.step;
                let mut v: Vec<i64> = Vec::new();
                let mut d = step;
                while d <= self.cfg.fine_span {
                    for c in [b - d, b + d] {
                        let c = self.snap(c);
                        if c != b && !v.contains(&c) && !self.results.iter().any(|r| r.0 == c) && c >= self.range.min && c <= self.range.max {
                            v.push(c);
                        }
                    }
                    d += step;
                }
                // Visit in the direction of travel to keep lens motion short.
                if self.current < b {
                    v.sort();
                } else {
                    v.sort_by(|a, b| b.cmp(a));
                }
                self.queue = v.into();
                self.stage = Stage::Fine;
            }
        }
        match self.queue.pop_front() {
            Some(v) => self.goto(t, v, Then::Sample),
            None => self.finish(t),
        }
    }

    fn finish(&mut self, t: f64) -> Option<i64> {
        let (v, s) = self.best().unwrap_or((self.current, 0.0));
        if s <= 0.0 {
            // No signal anywhere (nothing to look at): stay where we are.
            self.log.push("focus sweep found no sharp position; keeping the current focus".to_string());
            self.reference = 0.0;
            self.phase = Phase::Locked { low: 0 };
            return None;
        }
        let mut curve = self.results.clone();
        curve.sort_by_key(|r| r.0);
        self.log.push(format!("focus sweep {} sharpness by position: {}", self.sweeps, curve.iter().map(|(p, s)| format!("{p}:{s:.1}")).collect::<Vec<_>>().join(" ")));
        self.log.push(format!("focus sweep {}: best {v} (sharpness {s:.1}) after {} positions, {:.1} s", self.sweeps, self.results.len(), t - self.started));
        self.reference = s;
        self.goto(t, v, Then::Confirm)
    }

    /// Feed one frame: time `t` (s) and the sharpness of the region of interest
    /// (None when nothing can be measured). Returns a focus value to set.
    pub fn feed(&mut self, t: f64, sharp: Option<f64>) -> Option<i64> {
        let sharp = sharp?;
        match self.phase.clone() {
            Phase::Idle if self.tuning => self.start_tune(t),
            Phase::Idle => self.start_sweep(t),
            Phase::Moving { until, then } => {
                if t >= until {
                    self.phase = Phase::Sampling { got: Vec::new(), then };
                    return self.feed(t, Some(sharp));
                }
                None
            }
            Phase::Sampling { mut got, then } => {
                got.push(sharp);
                if got.len() < self.cfg.samples {
                    self.phase = Phase::Sampling { got, then };
                    return None;
                }
                let m = median(&got);
                match then {
                    Then::Sample => {
                        self.results.push((self.current, m));
                        self.advance(t)
                    }
                    Then::Confirm => {
                        // Measured at the final position; this is what later frames are compared to.
                        self.reference = m.max(self.reference * 0.5);
                        self.phase = Phase::Locked { low: 0 };
                        self.tuning = false;
                        None
                    }
                }
            }
            Phase::Verify { mut got } => {
                got.push(sharp);
                if got.len() < self.cfg.samples {
                    self.phase = Phase::Verify { got };
                    return None;
                }
                if median(&got) >= self.cfg.keep_ratio * self.reference {
                    self.log.push(format!("focus {} still sharp ({:.1}); keeping it", self.current, median(&got)));
                    self.phase = Phase::Locked { low: 0 };
                    None
                } else {
                    self.start_sweep(t)
                }
            }
            Phase::Locked { low } => {
                if self.reference > 0.0 && sharp < self.cfg.relock_ratio * self.reference {
                    if low + 1 >= self.cfg.relock_after {
                        self.log.push(format!("sharpness fell to {sharp:.1} (was {:.1}); searching again", self.reference));
                        return self.start_sweep(t);
                    }
                    self.phase = Phase::Locked { low: low + 1 };
                } else {
                    self.phase = Phase::Locked { low: 0 };
                }
                None
            }
        }
    }
}

/// Where the last good focus position is kept: one line per camera, "<device>\t<value>".
pub fn default_memory_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/state")))?;
    Some(base.join("mtgcat").join("focus.tsv"))
}

pub fn recall(path: &std::path::Path, device: &str) -> Option<i64> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().filter_map(|l| l.split_once('\t')).filter(|(d, _)| *d == device).filter_map(|(_, v)| v.trim().parse().ok()).last()
}

pub fn remember(path: &std::path::Path, device: &str, v: i64) -> std::io::Result<()> {
    let mut lines: Vec<String> = std::fs::read_to_string(path).unwrap_or_default().lines().filter(|l| l.split_once('\t').map_or(false, |(d, _)| d != device)).map(String::from).collect();
    lines.push(format!("{device}\t{v}"));
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, lines.join("\n") + "\n")?;
    std::fs::rename(tmp, path)
}

/// Sweeper plus the camera it drives.
pub struct FocusCtl {
    cam: Cam,
    sweeper: Sweeper,
    /// (state file, device key) for remembering the locked position.
    memory: Option<(std::path::PathBuf, String)>,
    saved: Option<i64>,
}

impl FocusCtl {
    /// Switch autofocus off and prepare to search; with a remembered position, go
    /// there right away. None if the camera has no manual focus.
    pub fn start_sweep(cam: Cam, cfg: SweepConfig, memory: Option<(std::path::PathBuf, String)>) -> Option<FocusCtl> {
        let (min, max, step) = cam.focus_range()?;
        cam.set(CID_FOCUS_AUTO, 0).ok()?;
        let range = Range { min, max, step };
        let known = memory.as_ref().and_then(|(p, d)| recall(p, d)).filter(|v| (min..=max).contains(v));
        let sweeper = match known {
            Some(v) => {
                let _ = cam.set(CID_FOCUS_ABSOLUTE, v);
                Sweeper::remembered(cfg, range, v)
            }
            None => {
                let cur = cam.get(CID_FOCUS_ABSOLUTE).unwrap_or(max);
                Sweeper::new(cfg, range, cur)
            }
        };
        Some(FocusCtl { sweeper, cam, memory, saved: known })
    }

    pub fn remembered(&self) -> Option<i64> {
        self.saved
    }

    pub fn is_sweeping(&self) -> bool {
        self.sweeper.is_sweeping()
    }

    pub fn status(&self) -> String {
        self.sweeper.status()
    }

    /// Feed a frame; moves the lens when the search says so. Returns log lines.
    /// `has_card`: a card is in view (a fine-tune only measures cards).
    pub fn on_frame(&mut self, t: f64, sharp: Option<f64>, new_session: bool, has_card: bool) -> Vec<String> {
        if self.sweeper.is_tuning() && !has_card {
            return self.sweeper.take_log();
        }
        if new_session {
            if let Some(v) = self.sweeper.restart(t) {
                self.set(v);
            }
        }
        if let Some(v) = self.sweeper.feed(t, sharp) {
            self.set(v);
        }
        // Only a position locked on a card is worth remembering (not the background).
        if let (Some((v, _)), Some((path, dev)), true) = (self.sweeper.locked_at(), self.memory.as_ref(), has_card) {
            if self.saved != Some(v) {
                match remember(path, dev, v) {
                    Ok(()) => self.sweeper.log.push(format!("focus {v} remembered in {}", path.display())),
                    Err(e) => self.sweeper.log.push(format!("could not save focus to {}: {e}", path.display())),
                }
                self.saved = Some(v);
            }
        }
        self.sweeper.take_log()
    }

    fn set(&mut self, v: i64) {
        if let Err(e) = self.cam.set(CID_FOCUS_ABSOLUTE, v) {
            self.sweeper.log.push(format!("could not set focus {v}: {e}"));
        }
    }
}

/// Apply `--focus auto|N` at startup (sweep is handled by `FocusCtl::start_sweep`).
pub fn apply_fixed(cam: &Cam, mode: FocusMode) -> anyhow::Result<Option<String>> {
    match mode {
        FocusMode::Auto => {
            if cam.has(CID_FOCUS_AUTO) {
                cam.set(CID_FOCUS_AUTO, 1)?;
            }
            Ok(None)
        }
        FocusMode::Fixed(n) => {
            if !cam.has(CID_FOCUS_ABSOLUTE) {
                anyhow::bail!("this camera has no manual focus");
            }
            cam.set(CID_FOCUS_AUTO, 0)?;
            cam.set(CID_FOCUS_ABSOLUTE, n)?;
            Ok(Some(format!("focus fixed at {}", cam.get(CID_FOCUS_ABSOLUTE).unwrap_or(n))))
        }
        FocusMode::Sweep => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Range = Range { min: 0, max: 250, step: 5 };

    /// Sharpness model: a peak at `peak`, falling off both sides, plus a floor.
    fn gauss(peak: i64, width: f64) -> impl Fn(i64) -> f64 {
        move |f| 5.0 + 100.0 * (-(((f - peak) as f64) / width).powi(2)).exp()
    }

    /// Drive a sweeper with a fake camera. The lens takes `lag` seconds to arrive:
    /// frames in that window show the previous position's blur level (very low).
    /// Returns (sweeper, settings made, time taken).
    fn drive(sw: &mut Sweeper, sharp: &dyn Fn(i64) -> f64, lag: f64, until: f64, dt: f64) -> (Vec<i64>, f64) {
        let (mut t, mut lens, mut arrive) = (0.0, sw.current(), 0.0);
        let mut sets = Vec::new();
        let mut done_at = until;
        while t < until {
            t += dt;
            let s = if t < arrive { 1.0 } else { sharp(lens) };
            if let Some(v) = sw.feed(t, Some(s)) {
                sets.push(v);
                lens = v;
                arrive = t + lag;
            }
            if sw.is_locked() && done_at == until {
                done_at = t;
                break;
            }
        }
        (sets, done_at)
    }

    #[test]
    fn finds_the_peak_within_one_step() {
        for peak in [20, 85, 135, 140, 205, 245] {
            let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
            let (sets, t) = drive(&mut sw, &gauss(peak, 25.0), 0.3, 60.0, 0.1);
            assert!(sw.is_locked(), "peak {peak}: locked");
            assert!((sw.current() - peak).abs() <= 5, "peak {peak}: chose {} (sets {sets:?})", sw.current());
            assert!(t < 25.0, "peak {peak}: took {t} s");
        }
    }

    #[test]
    fn positions_are_valid_and_the_search_is_bounded() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 100);
        let (sets, _) = drive(&mut sw, &gauss(130, 30.0), 0.3, 60.0, 0.1);
        assert!(sets.iter().all(|v| *v >= 0 && *v <= 250 && v % 5 == 0), "{sets:?}");
        assert!(sets.len() <= 11 + 4 + 1, "{} moves: {sets:?}", sets.len());
    }

    #[test]
    fn stops_the_coarse_pass_early_after_the_peak() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        let (sets, _) = drive(&mut sw, &gauss(225, 12.0), 0.3, 60.0, 0.1);
        // Peak near the start of the descending coarse pass: far positions are never visited.
        assert!(!sets.contains(&0) && !sets.contains(&25), "{sets:?}");
    }

    #[test]
    fn blur_while_the_lens_moves_is_ignored() {
        // Sharpness at the right position is high, but frames during the move are blurry (1.0).
        // With samples taken only after settling, the peak is still found.
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        let (_, _) = drive(&mut sw, &gauss(150, 20.0), 0.4, 60.0, 0.1);
        assert!((sw.current() - 150).abs() <= 5, "{}", sw.current());
        assert!(sw.reference() > 80.0, "reference measured at the lock, got {}", sw.reference());
    }

    #[test]
    fn no_measurement_means_no_progress() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        for i in 0..100 {
            assert_eq!(sw.feed(i as f64 * 0.1, None), None);
        }
        assert!(!sw.is_locked());
        assert_eq!(sw.sweeps, 0);
    }

    #[test]
    fn flat_scene_keeps_the_current_focus() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 120);
        let _ = drive(&mut sw, &|_| 0.0, 0.3, 60.0, 0.1);
        assert!(sw.is_locked());
        assert_eq!(sw.reference(), 0.0);
        assert!(sw.take_log().iter().any(|l| l.contains("no sharp position")));
    }

    #[test]
    fn new_card_at_a_still_sharp_position_keeps_the_lock() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        let f = gauss(150, 25.0);
        drive(&mut sw, &f, 0.3, 60.0, 0.1);
        let before = (sw.sweeps, sw.current());
        assert_eq!(sw.restart(100.0), None);
        let mut t = 100.0;
        for _ in 0..5 {
            t += 0.1;
            assert_eq!(sw.feed(t, Some(f(sw.current()))), None);
        }
        assert!(sw.is_locked());
        assert_eq!((sw.sweeps, sw.current()), before, "no new sweep for an equally sharp card");
    }

    #[test]
    fn new_card_at_a_blurry_position_searches_again_and_finds_the_new_peak() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        drive(&mut sw, &gauss(150, 25.0), 0.3, 60.0, 0.1);
        assert!((sw.current() - 150).abs() <= 5);
        let f2 = gauss(90, 25.0); // the next card is held at a different distance
        assert_eq!(sw.restart(100.0), None);
        let (mut t, mut lens, mut arrive) = (100.0, sw.current(), 0.0);
        for _ in 0..600 {
            t += 0.1;
            let s = if t < arrive { 1.0 } else { f2(lens) };
            if let Some(v) = sw.feed(t, Some(s)) {
                lens = v;
                arrive = t + 0.3;
            }
            if sw.is_locked() && sw.sweeps == 2 {
                break;
            }
        }
        assert_eq!(sw.sweeps, 2);
        assert!((sw.current() - 90).abs() <= 5, "{}", sw.current());
    }

    #[test]
    fn restart_before_any_sweep_waits_for_a_measurement() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        assert_eq!(sw.restart(0.0), None);
        assert!(sw.feed(0.1, Some(30.0)).is_some(), "first measurement starts the sweep");
    }

    #[test]
    fn restart_mid_sweep_starts_over() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        sw.feed(0.0, Some(10.0));
        assert_eq!(sw.sweeps, 1);
        assert!(sw.restart(2.0).is_some());
        assert_eq!(sw.sweeps, 2);
    }

    #[test]
    fn lost_focus_triggers_a_new_sweep_but_blips_do_not() {
        let mut sw = Sweeper::new(SweepConfig::default(), R, 250);
        let f = gauss(150, 25.0);
        drive(&mut sw, &f, 0.3, 60.0, 0.1);
        let mut t = 100.0;
        // A few blurry frames (a hand passing): ignored.
        for _ in 0..4 {
            t += 0.1;
            assert_eq!(sw.feed(t, Some(2.0)), None);
        }
        t += 0.1;
        assert_eq!(sw.feed(t, Some(f(150))), None);
        assert!(sw.is_locked());
        assert_eq!(sw.sweeps, 1);
        // Sustained loss: searches again.
        let mut started = false;
        for _ in 0..20 {
            t += 0.1;
            if sw.feed(t, Some(2.0)).is_some() {
                started = true;
                break;
            }
        }
        assert!(started && sw.sweeps == 2);
    }

    #[test]
    fn remembered_position_tunes_nearby_without_a_full_search() {
        let mut sw = Sweeper::remembered(SweepConfig::default(), R, 30);
        assert!(!sw.is_sweeping(), "reads continue during the fine-tune");
        let (sets, t) = drive(&mut sw, &gauss(35, 15.0), 0.3, 60.0, 0.1);
        assert!(sw.is_locked());
        assert_eq!(sw.sweeps, 0, "no full search");
        assert!((sw.current() - 35).abs() <= 5, "{} {sets:?}", sw.current());
        assert!(sets.iter().all(|v| (20..=40).contains(v)), "{sets:?}");
        assert!(t < 5.0, "{t}");
        assert_eq!(sw.locked_at().map(|l| l.0), Some(sw.current()));
    }

    #[test]
    fn remembered_position_far_off_falls_back_to_a_full_search() {
        let mut sw = Sweeper::remembered(SweepConfig::default(), R, 30);
        let (_, _) = drive(&mut sw, &gauss(180, 15.0), 0.3, 80.0, 0.1);
        assert!(sw.is_locked());
        assert_eq!(sw.sweeps, 1);
        assert!((sw.current() - 180).abs() <= 5, "{}", sw.current());
    }

    #[test]
    fn new_card_during_the_fine_tune_does_not_restart() {
        let mut sw = Sweeper::remembered(SweepConfig::default(), R, 30);
        sw.feed(0.0, Some(50.0));
        assert_eq!(sw.restart(0.1), None);
        assert_eq!(sw.sweeps, 0);
    }

    #[test]
    fn memory_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("mtgcat-focus-{}", std::process::id()));
        let p = dir.join("focus.tsv");
        assert_eq!(recall(&p, "/dev/a"), None);
        remember(&p, "/dev/a", 30).unwrap();
        remember(&p, "/dev/b", 90).unwrap();
        remember(&p, "/dev/a", 35).unwrap();
        assert_eq!(recall(&p, "/dev/a"), Some(35));
        assert_eq!(recall(&p, "/dev/b"), Some(90));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mode_parsing() {
        assert_eq!("auto".parse(), Ok(FocusMode::Auto));
        assert_eq!("SWEEP".parse(), Ok(FocusMode::Sweep));
        assert_eq!("135".parse(), Ok(FocusMode::Fixed(135)));
        assert!("blurry".parse::<FocusMode>().is_err());
    }

    #[test]
    fn works_with_a_coarser_step_range() {
        let r = Range { min: 0, max: 255, step: 1 };
        let mut sw = Sweeper::new(SweepConfig::default(), r, 255);
        drive(&mut sw, &gauss(101, 20.0), 0.3, 60.0, 0.1);
        assert!((sw.current() - 101).abs() <= 2, "{}", sw.current());
    }
}
