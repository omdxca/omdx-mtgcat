// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! `--max-card-count K>=2`: every card in view, each followed on its own.
//!
//! Each frame the detector follows the outlines of the cards seen in the previous frame (cheap)
//! and, every second or when a card was lost, searches the whole frame for new ones. Detections
//! are matched to the cards being followed by position and size; each followed card ("slot") has
//! its own tracker and voter (a `CardStream`), so it gets its own session, votes, corrections and
//! swap detection, exactly like the single card. A card that is not found for `--absent` seconds
//! is gone.
//!
//! One card is read per frame (OCR is the slow part): the cards without a printed name first, the
//! one read longest ago first; cards with a name are read again every few seconds (for
//! corrections). Vision-model answers are tagged with the card's session and go to that card.
//! Still images (`--input` without `--sequence`): every card in the image is read.

use crate::capture::{Frame, FrameSource};
use crate::cli::Method;
use crate::output::{now_ts, Output};
use crate::pipeline::{confirm, link_for, preview_prices, price_lookup, record, suppressed, whole_is_card, Attempt, Pipeline, PriceCtx, PriceMeta};
use crate::preview::overlay::{self, CardMark, Overlay, PState};
use crate::stream::{CardStream, StreamEvent};
use crate::tracker::{Track, TrackConfig};
use crate::unique::Unique;
use crate::vision::detect::{self, DetectConfig};
use crate::vision::quality;
use crate::vision::warp::{self, Orient, ART_BOX};
use crate::vision::{hash, Quad};
use crate::vote::VoteConfig;
use anyhow::Result;
use std::time::Instant;

/// Seconds between full searches for new cards while cards are being followed.
const FULL_EVERY: f64 = 1.0;
/// After a card was lost by the cheap follow, search again this soon.
const FULL_AFTER_LOSS: f64 = 0.3;
/// A card with a printed name is read again (for corrections) at most this often.
const REREAD_PRINTED: f64 = 2.0;

struct Slot {
    track: u32,
    quad: Quad,
    stream: CardStream,
    /// The stream's own session number this slot's `session` belongs to.
    inner: u64,
    /// Global card session (unique across slots, in events and for --unique).
    session: u64,
    last_read: f64,
    /// Matched in this frame.
    seen_now: bool,
    track_state: Track,
    state: PState,
    reason: String,
    rot180: bool,
    printed: Option<String>,
    price: Option<String>,
    /// Preview set tag of the printed name (" (mh3 #71)", " (mh3 #71?)", " (?)").
    set_tag: String,
    /// Latest picture-match set tag per name read in this slot's session.
    pic_sets: std::collections::HashMap<String, String>,
    crosschecked: bool,
    seen: (Option<String>, Option<String>),
    card: Option<image::RgbImage>,
}

fn centre(q: &Quad) -> (f32, f32) {
    (q.iter().map(|p| p.0).sum::<f32>() / 4.0, q.iter().map(|p| p.1).sum::<f32>() / 4.0)
}

fn size(q: &Quad) -> f32 {
    let b = detect::bbox(q);
    ((b.2 - b.0) * (b.3 - b.1)).max(1.0).sqrt()
}

/// Match detections to followed cards: nearest centres first, within 40% of the card's size and
/// at most 1.6x bigger or smaller. Returns, per detection, the slot index it belongs to.
fn match_slots(slots: &[Quad], dets: &[Quad]) -> Vec<Option<usize>> {
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (si, s) in slots.iter().enumerate() {
        for (di, d) in dets.iter().enumerate() {
            let (a, b) = (centre(s), centre(d));
            let dist = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
            let (ss, ds) = (size(s), size(d));
            if dist <= 0.4 * ss && (ss / ds).max(ds / ss) <= 1.6 {
                pairs.push((dist / ss, si, di));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let mut out = vec![None; dets.len()];
    let mut used = vec![false; slots.len()];
    for (_, si, di) in pairs {
        if !used[si] && out[di].is_none() {
            used[si] = true;
            out[di] = Some(si);
        }
    }
    out
}

fn bbox_i(q: &Quad) -> [i32; 4] {
    let b = detect::bbox(q);
    [b.0.round() as i32, b.1.round() as i32, b.2.round() as i32, b.3.round() as i32]
}

/// Which slots to read this frame: all due ones for still images; else the one most in need.
fn pick_reads(slots: &[Slot], t: f64, read_interval: f64, all: bool) -> Vec<usize> {
    let mut due: Vec<(bool, f64, usize)> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.seen_now && s.card.is_some() && matches!(s.track_state, Track::NewCard | Track::Swapped | Track::Same))
        .filter(|(_, s)| {
            let gap = if s.stream.voter.emitted().is_some() { REREAD_PRINTED.max(read_interval) } else { read_interval };
            all || t - s.last_read >= gap
        })
        .map(|(i, s)| (s.stream.voter.emitted().is_some(), s.last_read, i))
        .collect();
    due.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.partial_cmp(&b.1).unwrap()));
    let n = if all { due.len() } else { 1 };
    due.into_iter().take(n).map(|d| d.2).collect()
}

/// Preview set tag for `name` in this slot: the picture match's set when picture matching named
/// this card in the slot's session; " (?)" when picture matching is on but gave no printing for
/// it; empty with `--method text` (no picture matching, so no set is known).
fn slot_set_tag(picture_on: bool, s: &Slot, name: &str) -> String {
    if !picture_on {
        return String::new();
    }
    s.pic_sets.get(name).cloned().unwrap_or_else(|| " (?)".to_string())
}

pub fn run_loop(p: &mut Pipeline, src: &mut dyn FrameSource, out: &mut Output, live: bool, prices: &mut Option<PriceCtx>, mut unique: Option<&mut Unique>) -> Result<i32> {
    let a = p.args.clone();
    let per_file = !live && !a.sequence;
    let tcfg = TrackConfig { absent_secs: a.absent, swap_bits: a.swap_bits, ..Default::default() };
    let vcfg = VoteConfig { votes_to_print: if per_file { 1 } else { a.votes }, correction_margin: a.correction_margin, fast_votes: a.fast_votes };
    let dcfg = DetectConfig::multi();
    let started = Instant::now();
    let hub = p.preview.clone();
    let show_prices = preview_prices(p);
    let mut ov = Overlay::default();
    let mut slots: Vec<Slot> = Vec::new();
    let mut next_session: u64 = 0;
    let mut next_track: u32 = 0;
    let mut last_full = f64::NEG_INFINITY;
    let mut lost = false;
    let mut focus_roi: Option<Quad> = None;
    let mut focus_last: Option<Quad> = None;
    let mut last_status: Option<String> = None;
    if live && !a.quiet {
        eprintln!("mtgcat: watching the camera for several cards (Ctrl-C to stop)");
    }
    let picture_on = p.art.is_some();
    let push = |ov: &mut Overlay, slots: &[Slot]| {
        if let Some(h) = &hub {
            ov.cards = slots
                .iter()
                .filter(|s| s.seen_now)
                .map(|s| CardMark {
                    track: s.track,
                    quad: s.quad,
                    state: s.state,
                    rot180: s.rot180,
                    name: s.printed.clone(),
                    guess: if s.printed.is_none() { s.stream.voter.leader().map(|(n, v)| (n.to_string(), v)) } else { None },
                    price: s.price.clone(),
                    set_tag: match (&s.printed, s.stream.voter.leader()) {
                        (Some(_), _) => s.set_tag.clone(),
                        (None, Some((g, _))) => slot_set_tag(picture_on, s, g),
                        (None, None) => String::new(),
                    },
                    reason: s.reason.clone(),
                })
                .collect();
            ov.state = if ov.cards.is_empty() { PState::Searching } else { PState::Reading };
            ov.updated = Instant::now();
            h.set_overlay(ov.clone());
        }
    };
    loop {
        if a.timeout > 0.0 && started.elapsed().as_secs_f64() > a.timeout {
            if !a.quiet {
                eprintln!("mtgcat: no card recognized within {:.0}s (frames {}, with cards {}, OCR reads {})", a.timeout, p.stats.frames, p.stats.with_card, p.stats.ocr_calls);
            }
            if let serde_json::Value::Object(m) = serde_json::json!({"event": "timeout", "frames": p.stats.frames, "with_card": p.stats.with_card, "ts": (now_ts() * 1000.0).round() / 1000.0}) {
                out.emit_event(m)?;
            }
            return Ok(5);
        }
        let Some(Frame { img, t, label }) = src.next_frame()? else { break };
        p.shots.new_frame();
        if let Some(pc) = prices.as_mut() {
            for (session, _name, text) in pc.poll(out)? {
                if let Some(s) = slots.iter_mut().find(|s| s.session == session) {
                    s.price = Some(text);
                }
            }
        }
        if live && t < a.warmup {
            continue;
        }
        if crate::INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        p.stats.frames += 1;
        if per_file {
            for s in slots.drain(..) {
                if let Some(u) = unique.as_deref_mut() {
                    u.end_session(s.session);
                }
            }
            next_track = 0;
        }
        // --- detect
        let t0 = Instant::now();
        let dets: Vec<Quad> = if per_file && whole_is_card(&img) {
            let (w, h) = (img.width() as f32, img.height() as f32);
            vec![[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]]
        } else {
            let full = per_file || slots.is_empty() || t - last_full >= FULL_EVERY || (lost && t - last_full >= FULL_AFTER_LOSS);
            if full {
                last_full = t;
            }
            let prevs: Vec<Quad> = slots.iter().map(|s| s.quad).collect();
            detect::detect_multi(&img, &dcfg, &prevs, full, a.max_card_count as usize).into_iter().map(|d| d.quad).collect()
        };
        if a.verbose >= 2 {
            eprintln!("mtgcat: detect {} card(s) in {} ms", dets.len(), t0.elapsed().as_millis());
        }
        if !dets.is_empty() {
            p.stats.with_card += 1;
        }
        // --- match to followed cards
        let slot_quads: Vec<Quad> = slots.iter().map(|s| s.quad).collect();
        let m = match_slots(&slot_quads, &dets);
        for s in slots.iter_mut() {
            s.seen_now = false;
            s.card = None;
        }
        let mut new_card = false;
        for (di, q) in dets.iter().enumerate() {
            let si = match m[di] {
                Some(si) => si,
                None => {
                    if slots.len() >= a.max_card_count as usize {
                        continue;
                    }
                    next_track += 1;
                    slots.push(Slot {
                        track: next_track,
                        quad: *q,
                        stream: CardStream::new(tcfg, vcfg),
                        inner: 0,
                        session: 0,
                        last_read: f64::NEG_INFINITY,
                        seen_now: false,
                        track_state: Track::Empty,
                        state: PState::Reading,
                        reason: String::new(),
                        rot180: false,
                        printed: None,
                        price: None,
                        set_tag: String::new(),
                        pic_sets: Default::default(),
                        crosschecked: false,
                        seen: (None, None),
                        card: None,
                    });
                    slots.len() - 1
                }
            };
            let s = &mut slots[si];
            s.quad = *q;
            s.seen_now = true;
            s.card = warp::warp_card(&img, q);
        }
        lost = false;
        let mut gone: Vec<usize> = Vec::new();
        for (si, s) in slots.iter_mut().enumerate() {
            let h = s.card.as_ref().map(|c| hash::dhash(&warp::crop_frac(c, ART_BOX)));
            let prev_ref = s.stream.tracker.reference();
            let (track, ev) = s.stream.track(t, h);
            if a.verbose >= 2 {
                let diff = h.zip(prev_ref).map(|(h, r)| crate::tracker::hamming(h, r));
                eprintln!("mtgcat: t={t:.2} card #{} {track:?} hash-diff {diff:?} box {:?}", s.track, bbox_i(&s.quad));
            }
            s.track_state = track;
            if !s.seen_now && s.stream.tracker.in_session() {
                lost = true;
            }
            match ev {
                Some(StreamEvent::Session { session: inner, swapped }) => {
                    if let Some(u) = unique.as_deref_mut() {
                        u.end_session(s.session);
                    }
                    next_session += 1;
                    s.inner = inner;
                    s.session = next_session;
                    s.printed = None;
                    s.price = None;
                    s.set_tag.clear();
                    s.pic_sets.clear();
                    s.crosschecked = false;
                    s.seen = (None, None);
                    new_card = true;
                    if (live || a.sequence) && !a.quiet {
                        eprintln!("mtgcat: card #{} {} (session {})", s.track, if swapped { "swapped for a new one" } else { "in view" }, s.session);
                    }
                }
                Some(StreamEvent::Gone { .. }) => {
                    if (live || a.sequence) && !a.quiet {
                        eprintln!("mtgcat: card #{} removed", s.track);
                    }
                    gone.push(si);
                }
                _ => {}
            }
            if s.seen_now && s.state == PState::Searching {
                s.state = PState::Reading;
            }
        }
        if p.scans.is_some() {
            for s in slots.iter().filter(|s| s.seen_now && s.session != 0) {
                if let Some(c) = &s.card {
                    p.shots.seen(s.session, &img, &s.quad, c);
                }
            }
        }
        for si in gone.into_iter().rev() {
            let s = slots.remove(si);
            p.shots.forget(s.session);
            if let Some(u) = unique.as_deref_mut() {
                u.end_session(s.session);
            }
        }
        // Slots that never got a session (seen once, then lost) are dropped with the tracker's
        // own Empty state.
        slots.retain(|s| s.seen_now || s.stream.tracker.in_session());
        if slots.is_empty() {
            next_track = 0;
        }
        push(&mut ov, &slots);
        // --- focus: on the biggest card
        if let Some(f) = p.focus.as_mut() {
            let cur_roi = slots.iter().filter(|s| s.seen_now && s.card.is_some()).map(|s| s.quad).max_by(|a, b| size(a).partial_cmp(&size(b)).unwrap());
            let was_sweeping = f.is_sweeping();
            let roi_was_none = focus_roi.is_none();
            if !was_sweeping {
                focus_roi = None;
                if cur_roi.is_some() {
                    focus_last = cur_roi;
                }
            } else if focus_roi.is_none() {
                focus_roi = cur_roi.or(focus_last);
            }
            let card_arrived = new_card && was_sweeping && roi_was_none && cur_roi.is_some();
            if card_arrived {
                focus_roi = cur_roi;
            }
            let new_session = new_card && (!was_sweeping || card_arrived);
            let measure_roi = if was_sweeping { focus_roi } else { cur_roi };
            let strip = match measure_roi {
                Some(q) => warp::warp_card(&img, &q).map(|c| warp::crop_frac(&c, warp::TITLE_BOX)),
                None => Some(warp::crop_frac(&img, (0.3, 0.3, 0.7, 0.7))),
            };
            let sharp = strip.map(|s| quality::measure(&s).sharpness as f64).unwrap_or(0.0);
            for l in f.on_frame(t, Some(sharp), new_session, cur_roi.is_some()) {
                if !a.quiet {
                    eprintln!("mtgcat: {l}");
                }
            }
            ov.focus = Some(format!("{} sharp {:.0}", f.status(), sharp));
        }
        if dets.is_empty() {
            if per_file && !a.quiet {
                eprintln!("mtgcat: {label}: no card found");
            }
            if live {
                let st = "no card in view".to_string();
                if last_status.as_ref() != Some(&st) && !a.quiet {
                    eprintln!("mtgcat: {st}");
                }
                last_status = Some(st);
            }
        } else {
            last_status = None;
        }
        if p.focus.as_ref().map_or(false, |f| f.is_sweeping()) {
            continue;
        }
        // --- reads: vision-model answers that came back, then OCR for the card(s) most in need
        let mut atts: Vec<(u64, Attempt)> = Vec::new();
        if live {
            atts.extend(p.poll_vlm_any(false));
        }
        for si in pick_reads(&slots, t, a.read_interval, per_file) {
            let s = &mut slots[si];
            s.last_read = t;
            let Some(card) = s.card.clone() else { continue };
            let crosscheck = a.method == Method::Both && !s.crosschecked && s.stream.voter.emitted().is_some();
            if crosscheck {
                s.crosschecked = true;
            }
            let (session, printed) = (s.session, s.stream.voter.emitted().is_some());
            let mut got = p.read_any(&card, crosscheck);
            p.settle_sets(&mut got, &card, Some((&img, &s.quad)), session);
            p.debug_save(&card, got.first());
            if p.scans.is_some() {
                p.shots.read(session, &img, &s.quad, &card);
            }
            let vlm_before = p.vlm_busy();
            p.submit_vlm(&card, session, printed);
            if p.scans.is_some() && !vlm_before && p.vlm_busy() {
                p.shots.vlm_sent(session, &img, &s.quad, &card);
            }
            atts.extend(got.into_iter().map(|g| (session, g)));
            if !live {
                atts.extend(p.poll_vlm_any(true));
            }
        }
        let sessions: Vec<u64> = atts.iter().map(|x| x.0).collect();
        for (ai, (session, att)) in atts.into_iter().enumerate() {
            let Some(si) = slots.iter().position(|s| s.session == session) else { continue }; // that card left
            if let Some(h) = att.art.as_ref() {
                if h.accepted {
                    slots[si].pic_sets.insert(h.id.name.clone(), overlay::set_tag(h.set.as_ref()));
                }
            }
            {
                let s = &mut slots[si];
                s.rot180 = att.orient == Orient::Rot180;
                s.state = match (att.confident, att.reject) {
                    (true, _) => PState::Confident,
                    (false, Some(r)) => {
                        s.reason = r.as_str().to_string();
                        PState::Poor
                    }
                    _ => PState::Reading,
                };
            }
            if a.verbose >= 1 {
                eprintln!(
                    "mtgcat: {label} t={t:.2} card #{} {}{} {:?} conf {:.0} -> {} score {:.3}{}",
                    slots[si].track,
                    att.orient.name(),
                    att.art.as_ref().map_or(String::new(), |h| format!(" picture {} inliers (runner-up {})", h.inliers, h.runner_up)),
                    att.read.as_ref().map_or("", |r| r.text.as_str()),
                    att.read.as_ref().map_or(0.0, |r| r.confidence),
                    att.id().map_or("-", |i| i.name.as_str()),
                    att.score(),
                    if att.confident { " CONFIDENT" } else { att.reject.map_or("", |r| r.as_str()) }
                );
            }
            if !att.confident {
                // still images: one note per card, after its last attempt
                if per_file && !a.quiet && sessions.get(ai + 1) != Some(&session) {
                    eprintln!("mtgcat: {label}: card #{} not confident (best guess {:?}, score {:.3})", slots[si].track, att.id().map_or("-", |i| i.name.as_str()), att.score());
                }
                push(&mut ov, &slots);
                continue;
            }
            p.stats.confident += 1;
            let id = att.id().unwrap().clone();
            if a.method == Method::Both {
                let s = &mut slots[si];
                let slot = if att.method() == "image" { &mut s.seen.0 } else { &mut s.seen.1 };
                let first = slot.is_none();
                *slot = Some(id.name.clone());
                if let (Some(pi), Some(tx)) = (&s.seen.0, &s.seen.1) {
                    if pi != tx && first {
                        p.stats.disagreements += 1;
                        if !a.quiet {
                            eprintln!("mtgcat: card #{}: picture and title disagree: picture says {pi:?}, title says {tx:?}", s.track);
                        }
                        if let serde_json::Value::Object(m) = serde_json::json!({"event": "disagree", "session": s.session, "track": s.track, "image": pi, "text": tx, "ts": (now_ts() * 1000.0).round() / 1000.0}) {
                            out.emit_event(m)?;
                        }
                    }
                }
            }
            let strong = p.is_strong(&att);
            let ev = slots[si].stream.observe_read(&id, strong);
            push(&mut ov, &slots);
            let Some(ev) = ev else { continue };
            let source = (!live).then_some(label.as_str());
            let (track, quad) = (slots[si].track, slots[si].quad);
            let (kind, id, previous, votes) = match ev {
                StreamEvent::Card { id, votes, .. } => ("card", id, None, votes),
                StreamEvent::Corrected { id, previous, votes, .. } => ("corrected", id, Some(previous), votes),
                _ => continue,
            };
            if a.confirm && !confirm(&id.name) {
                slots[si].stream.voter.reset();
                continue;
            }
            slots[si].printed = Some(id.name.clone());
            slots[si].set_tag = slot_set_tag(picture_on, &slots[si], &id.name);
            slots[si].price = None;
            ov.last_printed = Some(id.name.clone());
            // The status panel's "set:" line for the last printed card (same tag as its label).
            ov.printed_set = slots[si].set_tag.clone();
            push(&mut ov, &slots);
            let link = a.link.then(|| link_for(p.catalog, &id, &att));
            let mut rec = record(kind, &id, previous.as_deref(), &att, votes, session, source, a.set, link.clone());
            rec.track = Some(track);
            rec.bbox = Some(bbox_i(&quad));
            let repeat = suppressed(unique.as_deref_mut(), &rec, previous.as_deref(), a.verbose);
            let print = !repeat && a.price;
            if let Some(pc) = prices.as_mut().filter(|_| print || show_prices) {
                pc.submit(price_lookup(&a, &id, &att), PriceMeta { session, name: id.name.clone(), oracle_id: id.oracle_id.clone(), link, source: source.map(str::to_string), print });
            }
            if repeat {
                continue;
            }
            if kind == "card" {
                p.stats.printed += 1;
            } else {
                p.stats.corrected += 1;
            }
            crate::pipeline::save_scan(p, &mut rec, Some(track), att.read.as_ref().is_some_and(|r| r.reader == "vlm"));
            out.emit(&rec)?;
            crate::pipeline::note_printed(p, &rec, previous.as_deref());
            if a.once {
                return Ok(0);
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Quad {
        [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
    }

    #[test]
    fn max_card_count_caps_the_cards_kept() {
        // four separate card-shaped outlines, best-scoring first
        let cands: Vec<(Quad, f32)> = (0..4).map(|i| (rect(i as f32 * 100.0, 0.0, 63.0, 88.0), 2.0 - i as f32 * 0.1)).collect();
        for k in 1..=5usize {
            let got = detect::select_cards(&cands, k);
            assert_eq!(got.len(), k.min(4), "K = {k}");
            assert_eq!(got, (0..k.min(4)).collect::<Vec<_>>(), "best-scoring first");
        }
    }

    #[test]
    fn detections_match_the_nearest_card_of_similar_size() {
        let slots = vec![rect(0.0, 0.0, 63.0, 88.0), rect(100.0, 0.0, 63.0, 88.0)];
        // moved a little, in the other order, plus a new card far away
        let dets = vec![rect(104.0, 3.0, 63.0, 88.0), rect(300.0, 0.0, 63.0, 88.0), rect(-3.0, 2.0, 62.0, 87.0)];
        assert_eq!(match_slots(&slots, &dets), vec![Some(1), None, Some(0)]);
        // much smaller outline in the same place (an art box): not the same card
        assert_eq!(match_slots(&slots[..1], &[rect(10.0, 10.0, 30.0, 40.0)]), vec![None]);
        // two detections near one card: only the nearer one gets it
        assert_eq!(match_slots(&slots[..1], &[rect(20.0, 0.0, 63.0, 88.0), rect(2.0, 0.0, 63.0, 88.0)]), vec![None, Some(0)]);
    }
}
