//! Wires source -> detector -> tracker -> quality gate -> reader -> matcher ->
//! confidence rule -> voter -> output.

use crate::capture::{Frame, FrameSource};
use crate::catalog::{matcher, CardIdentity, Catalog};
use crate::cli::{Flip, ReaderMode, RunArgs};
use crate::output::{now_ts, Output, Record};
use crate::read::{tesseract, vlm::Vlm, RawRead};
use crate::stream::{CardStream, StreamEvent};
use crate::preview::overlay::{Overlay, PState};
use crate::tracker::{Track, TrackConfig};
use crate::vision::detect::{self, DetectConfig, CARD_ASPECT};
use crate::vision::quality::{self, QualityConfig, Reject};
use crate::vision::warp::{self, Orient, ART_BOX, TITLE_CROPS};
use crate::vision::{hash, Quad};
use crate::vote::VoteConfig;
use anyhow::Result;
use image::RgbImage;
use std::io::BufRead;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Confidence {
    pub min_score: f32,
    pub min_margin: f32,
    pub min_ocr_conf: f32,
}

impl Default for Confidence {
    fn default() -> Self {
        Confidence { min_score: 0.85, min_margin: 0.06, min_ocr_conf: 25.0 }
    }
}

/// The confidence rule: OCR confidence high AND match score high AND a clear
/// lead over the best *different* card. An exact hit only needs to beat the
/// runner-up at all (real names one letter apart, e.g. Lightning Bolt / Colt).
pub fn is_confident(ocr_conf: f32, m: &matcher::MatchResult, c: &Confidence) -> bool {
    let exact = m.score() >= 0.999 && m.margin() > 0.0;
    m.best.is_some() && ocr_conf >= c.min_ocr_conf && m.score() >= c.min_score && (m.margin() >= c.min_margin || exact)
}

#[derive(Debug, Clone)]
pub struct Attempt {
    pub orient: Orient,
    /// Index into TITLE_CROPS (0 = outer-border strip, 1 = inner-frame strip, 2 = top band, 3 = outer strip lower).
    pub crop: usize,
    pub reject: Option<Reject>,
    /// Passed the (looser) gate for the vision model.
    pub vlm_ok: bool,
    pub sharpness: f32,
    pub read: Option<RawRead>,
    pub matched: Option<matcher::MatchResult>,
    pub confident: bool,
}

impl Attempt {
    fn score(&self) -> f32 {
        self.matched.as_ref().map_or(0.0, |m| m.score())
    }
    pub fn id(&self) -> Option<&CardIdentity> {
        self.matched.as_ref().and_then(|m| m.best.as_ref()).map(|c| &c.id)
    }
}

fn pick_best(v: Vec<Attempt>) -> Option<Attempt> {
    v.into_iter().max_by(|a, b| (a.confident, a.score()).partial_cmp(&(b.confident, b.score())).unwrap())
}

pub struct Pipeline<'a> {
    pub catalog: &'a Catalog,
    pub args: RunArgs,
    pub conf: Confidence,
    pub qcfg: QualityConfig,
    pub dcfg: DetectConfig,
    vlm: Option<Vlm>,
    last_vlm: Option<Instant>,
    debug_n: u64,
    prev_quad: Option<Quad>,
    pub preview: Option<std::sync::Arc<crate::preview::Hub>>,
    pub focus: Option<crate::focus::FocusCtl>,
    pub stats: Stats,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub frames: u64,
    pub with_card: u64,
    pub gated: u64,
    pub ocr_calls: u64,
    pub ocr_ms: u128,
    pub vlm_calls: u64,
    pub vlm_ms: u128,
    pub confident: u64,
    pub printed: u64,
    pub corrected: u64,
}

impl<'a> Pipeline<'a> {
    pub fn new(catalog: &'a Catalog, args: RunArgs) -> Result<Self> {
        let conf = Confidence { min_score: args.min_score, min_margin: args.min_margin, min_ocr_conf: args.min_ocr_conf };
        let qcfg = QualityConfig { min_sharpness: args.min_sharpness, max_glare: args.max_glare, ..Default::default() };
        let vlm = match args.reader {
            ReaderMode::Tesseract => None,
            mode => {
                let v = Vlm::new(&args.endpoint, &args.model, Duration::from_secs(30));
                if v.reachable() {
                    if !args.quiet {
                        eprintln!("mtgcat: vision fallback on ({} {})", args.model, args.endpoint);
                    }
                    Some(v)
                } else if mode == ReaderMode::Vlm {
                    anyhow::bail!("--reader vlm but {} is not reachable (start it with `models serve {} --port 8081`)", args.endpoint, args.model);
                } else {
                    if args.verbose > 0 {
                        eprintln!("mtgcat: vision fallback off ({} not reachable)", args.endpoint);
                    }
                    None
                }
            }
        };
        if args.reader != ReaderMode::Vlm && !tesseract::available() {
            anyhow::bail!("tesseract not found; install the tesseract-ocr and tesseract-ocr-eng packages");
        }
        if let Some(d) = &args.debug_dir {
            std::fs::create_dir_all(d)?;
        }
        Ok(Pipeline { catalog, args, conf, qcfg, dcfg: DetectConfig::default(), vlm, last_vlm: None, debug_n: 0, prev_quad: None, preview: None, focus: None, stats: Stats::default() })
    }

    fn orients(&self, mirrored: bool) -> [Orient; 2] {
        let mirror_first = matches!(self.args.flip, Flip::H | Flip::V);
        if mirrored != mirror_first {
            [Orient::MirrorH, Orient::MirrorV]
        } else {
            [Orient::Upright, Orient::Rot180]
        }
    }

    fn attempt(&self, card: &RgbImage, o: Orient, crop: usize) -> Attempt {
        let oc = o.apply(card);
        let strip = warp::crop_frac(&oc, TITLE_CROPS[crop].rect);
        let q = quality::measure(&strip);
        let mut a = Attempt { orient: o, crop, reject: None, vlm_ok: false, sharpness: q.sharpness, read: None, matched: None, confident: false };
        let vlm_gate = QualityConfig { min_sharpness: self.args.vlm_min_sharpness, ..self.qcfg };
        a.vlm_ok = self.vlm.is_some() && quality::check(&q, &vlm_gate).is_ok();
        if let Err(r) = quality::check(&q, &self.qcfg) {
            a.reject = Some(r);
            return a;
        }
        if self.args.reader == ReaderMode::Vlm {
            return a;
        }
        let tc = &TITLE_CROPS[crop];
        let prepared = warp::prepare_title(&oc, tc);
        match tesseract::read(&prepared, tc.psm) {
            Ok(mut r) => {
                // Match every line; keep the best (confident first, then score).
                let mut best: Option<(bool, matcher::MatchResult, String, f32)> = None;
                for (text, conf) in &r.lines {
                    if text.chars().filter(|c| c.is_alphabetic()).count() < 3 {
                        continue;
                    }
                    let m = matcher::best_matches(self.catalog, text);
                    let c = is_confident(*conf, &m, &self.conf);
                    if best.as_ref().map_or(true, |b| (c, m.score()) > (b.0, b.1.score())) {
                        best = Some((c, m, text.clone(), *conf));
                    }
                }
                if let Some((c, m, text, conf)) = best {
                    r.text = text;
                    r.confidence = conf;
                    a.confident = c;
                    a.matched = Some(m);
                }
                a.read = Some(r);
            }
            Err(e) => eprintln!("mtgcat: {e:#}"),
        }
        a
    }

    fn attempts(&self, card: &RgbImage, orients: &[Orient]) -> Vec<Attempt> {
        std::thread::scope(|s| {
            let hs: Vec<_> = orients
                .iter()
                .flat_map(|&o| (0..TITLE_CROPS.len()).map(move |c| (o, c)))
                .map(|(o, c)| s.spawn(move || self.attempt(card, o, c)))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        })
    }

    /// Read the title of a warped card: both rotations in parallel; mirrored
    /// variants when --flip auto and nothing confident; VLM if still nothing.
    pub fn read_card(&mut self, card: &RgbImage) -> Option<Attempt> {
        let mut all = self.attempts(card, &self.orients(false));
        if self.args.flip == Flip::Auto && !all.iter().any(|a| a.confident) {
            all.extend(self.attempts(card, &self.orients(true)));
        }
        for a in &all {
            if let Some(r) = &a.read {
                self.stats.ocr_calls += 1;
                self.stats.ocr_ms += r.millis;
            }
        }
        if self.args.verbose >= 2 {
            for a in &all {
                eprintln!(
                    "mtgcat:   {:8} crop{} sharp {:7.1} {} {:?} conf {:.0} score {:.3} margin {:.3}",
                    a.orient.name(),
                    a.crop,
                    a.sharpness,
                    a.reject.map_or("ok", |r| r.as_str()),
                    a.read.as_ref().map_or("", |r| r.text.as_str()),
                    a.read.as_ref().map_or(0.0, |r| r.confidence),
                    a.score(),
                    a.matched.as_ref().map_or(0.0, |m| m.margin())
                );
            }
        }
        if all.iter().all(|a| a.reject.is_some()) {
            self.stats.gated += 1;
        }
        let best = pick_best(all.clone());
        if best.as_ref().map_or(false, |b| b.confident) {
            return best;
        }
        // Vision fallback: only on frames that passed the gate, rate limited.
        let gated_ok: Vec<&Attempt> = all.iter().filter(|a| a.vlm_ok).collect();
        if let (Some(v), false) = (&self.vlm, gated_ok.is_empty()) {
            let due = self.last_vlm.map_or(true, |t| t.elapsed().as_secs_f64() >= self.args.vlm_interval);
            if due {
                self.last_vlm = Some(Instant::now());
                // Prefer the orientation tesseract liked best; default upright.
                // Ties (e.g. no tesseract text at all) keep the first, i.e. upright.
                // A turned or mirrored orientation is only trusted when tesseract is clearly
                // better there; junk reads of a stylised title can fuzzy-match something at
                // 0.7 in the wrong orientation and would send the vision model a mirrored strip.
                let mut pick: Option<&Attempt> = gated_ok.iter().copied().find(|a| a.orient == Orient::Upright);
                for a in &gated_ok {
                    let base = pick.map_or(0.0, |p| p.score());
                    let needed = if pick.map_or(false, |p| p.orient == Orient::Upright) { (base + 0.15).max(0.8) } else { base };
                    if pick.is_none() && a.score() > base || a.score() > needed {
                        pick = Some(a);
                    }
                }
                let (o, crop) = pick.map_or((Orient::Upright, 0), |a| (a.orient, a.crop));
                // Send a taller strip covering both crop positions.
                let strip = warp::crop_frac(&o.apply(card), (0.02, 0.0, 0.88, 0.2));
                match v.read(&strip) {
                    Ok(r) => {
                        self.stats.vlm_calls += 1;
                        self.stats.vlm_ms += r.millis;
                        // No word-prefix leniency: a VLM doesn't add OCR junk, but it
                        // can invent a plausible name ("Ghastly Golem" must not
                        // become the real card "Ghastly").
                        let m = matcher::best_matches_strict(self.catalog, &r.text);
                        let confident = is_confident(r.confidence, &m, &self.conf);
                        if self.args.verbose >= 1 {
                            eprintln!("mtgcat: vlm read {:?} in {} ms -> score {:.3} margin {:.3}", r.text, r.millis, m.score(), m.margin());
                        }
                        return Some(Attempt { orient: o, crop, reject: None, vlm_ok: true, sharpness: 0.0, read: Some(r), matched: Some(m), confident });
                    }
                    Err(e) => eprintln!("mtgcat: vision fallback failed: {e:#}"),
                }
            }
        }
        best
    }

    fn debug_save(&mut self, card: &RgbImage, a: Option<&Attempt>) {
        let Some(d) = self.args.debug_dir.clone() else { return };
        self.debug_n += 1;
        let n = self.debug_n;
        let _ = card.save(d.join(format!("{n:05}-card.jpg")));
        if let Some(a) = a {
            let _ = warp::prepare_title(&a.orient.apply(card), &TITLE_CROPS[a.crop]).save(d.join(format!("{n:05}-title-{}-crop{}.png", a.orient.name(), a.crop)));
        }
    }

    /// Find the card in a frame; for still images that are themselves a card
    /// scan (no background), use the whole image.
    pub fn locate(&mut self, img: &RgbImage, allow_whole: bool) -> Option<Quad> {
        // A still image that is itself a card scan (card aspect, no background).
        if allow_whole && whole_is_card(img) {
            let (w, h) = (img.width() as f32, img.height() as f32);
            return Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
        }
        let q = detect::detect(img, &self.dcfg, if allow_whole { None } else { self.prev_quad.as_ref() }).map(|d| d.quad);
        self.prev_quad = q;
        q
    }
}

fn whole_is_card(img: &RgbImage) -> bool {
    let ar = img.height() as f32 / img.width() as f32;
    (ar / CARD_ASPECT - 1.0).abs() < 0.06
}

fn record<'b>(event: &'b str, id: &'b CardIdentity, previous: Option<&'b str>, a: &'b Attempt, votes: u32, session: u64, source: Option<&'b str>) -> Record<'b> {
    Record {
        event,
        id,
        previous,
        score: (a.score() * 1000.0).round() / 1000.0,
        ocr_conf: a.read.as_ref().map_or(0.0, |r| (r.confidence * 10.0).round() / 10.0),
        votes,
        reader: a.read.as_ref().map_or("none", |r| r.reader),
        orient: a.orient.name(),
        session,
        source,
        ts: (now_ts() * 1000.0).round() / 1000.0,
    }
}

/// Prompt on stderr / read stdin. Returns true to accept.
fn confirm(name: &str) -> bool {
    eprint!("mtgcat: {name}?  [Enter = accept, r = re-read] ");
    let mut s = String::new();
    match std::io::stdin().lock().read_line(&mut s) {
        Ok(0) | Err(_) => true,
        Ok(_) => !s.trim().eq_ignore_ascii_case("r"),
    }
}

pub fn run(p: &mut Pipeline, src: &mut dyn FrameSource, out: &mut Output, live: bool) -> Result<i32> {
    let a = p.args.clone();
    let per_file = !live && !a.sequence;
    let tcfg = TrackConfig { absent_secs: a.absent, swap_bits: a.swap_bits, ..Default::default() };
    let vcfg = VoteConfig { votes_to_print: if per_file { 1 } else { a.votes }, correction_margin: a.correction_margin };
    let mut stream = CardStream::new(tcfg, vcfg);
    let started = Instant::now();
    let mut last_read = f64::NEG_INFINITY;
    let mut last_status: Option<&'static str> = None;
    fn status(last: &mut Option<&'static str>, s: &'static str, quiet: bool) {
        if *last != Some(s) {
            if !quiet {
                eprintln!("mtgcat: {s}");
            }
            *last = Some(s);
        }
    }
    if live && !a.quiet {
        eprintln!("mtgcat: watching the camera; hold a card up (Ctrl-C to stop)");
    }
    let mut focus_roi: Option<Quad> = None;
    let mut focus_last: Option<Quad> = None;
    let hub = p.preview.clone();
    let mut ov = Overlay::default();
    let push = |ov: &mut Overlay| {
        if let Some(h) = &hub {
            ov.updated = Instant::now();
            h.set_overlay(ov.clone());
        }
    };
    loop {
        if a.timeout > 0.0 && started.elapsed().as_secs_f64() > a.timeout {
            if !a.quiet {
                eprintln!(
                    "mtgcat: no card recognized within {:.0}s (frames {}, with card {}, OCR reads {})",
                    a.timeout, p.stats.frames, p.stats.with_card, p.stats.ocr_calls
                );
            }
            if a.json {
                println!("{}", serde_json::json!({"event": "timeout", "frames": p.stats.frames, "with_card": p.stats.with_card}));
            }
            return Ok(5);
        }
        let Some(Frame { img, t, label }) = src.next_frame()? else { break };
        if live && t < a.warmup {
            continue;
        }
        if crate::INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        p.stats.frames += 1;
        if per_file {
            stream = CardStream::new(tcfg, vcfg);
            last_read = f64::NEG_INFINITY;
        }
        let quad = p.locate(&img, !live);
        let card = quad.as_ref().and_then(|q| warp::warp_card(&img, q));
        let h = card.as_ref().map(|c| hash::dhash(&warp::crop_frac(c, ART_BOX)));
        ov.quad = quad.filter(|_| card.is_some());
        if ov.quad.is_none() {
            ov.state = PState::Searching;
            ov.guess = None;
        } else if ov.state == PState::Searching {
            ov.state = PState::Reading;
        }
        push(&mut ov);
        if card.is_some() {
            p.stats.with_card += 1;
        }
        let prev_ref = stream.tracker.reference();
        let (track, ev) = stream.track(t, h);
        if let Some(f) = p.focus.as_mut() {
            // Sharpness of the title strip. While the lens is searching, the card can drop out of
            // detection (it is blurry at most positions), so the search measures a region frozen
            // at its start: the card's last known outline, or the middle of the frame if no card
            // has been seen.
            let cur_roi = quad.filter(|_| card.is_some());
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
            let session = matches!(ev, Some(StreamEvent::Session { .. }));
            // A card appearing during a middle-of-frame search starts a proper search for it.
            let card_arrived = session && was_sweeping && roi_was_none && cur_roi.is_some();
            if card_arrived {
                focus_roi = cur_roi;
            }
            let new_session = session && (!was_sweeping || card_arrived);
            let measure_roi = if was_sweeping { focus_roi } else { cur_roi };
            let strip = match measure_roi {
                Some(q) if Some(q) == cur_roi => card.as_ref().map(|c| warp::crop_frac(c, warp::TITLE_BOX)),
                Some(q) => warp::warp_card(&img, &q).map(|c| warp::crop_frac(&c, warp::TITLE_BOX)),
                None => Some(warp::crop_frac(&img, (0.3, 0.3, 0.7, 0.7))),
            };
            let sharp = strip.map(|s| quality::measure(&s).sharpness as f64).unwrap_or(0.0);
            for l in f.on_frame(t, Some(sharp), new_session) {
                if !a.quiet {
                    eprintln!("mtgcat: {l}");
                }
            }
            ov.focus = Some(format!("{} sharp {:.0}", f.status(), sharp));
        }
        if a.verbose >= 2 {
            if let (Some(h), Some(r)) = (h, prev_ref) {
                eprintln!("mtgcat: frame t={t:.2} track {track:?} hash-diff {} quad {:?}", crate::tracker::hamming(h, r), quad.map(|q| q.map(|p| (p.0 as i32, p.1 as i32))));
            }
        }
        if let Some(ev) = ev {
            match ev {
                StreamEvent::Session { session, swapped } if live || a.sequence => {
                    if !a.quiet {
                        eprintln!("mtgcat: {} (session {session})", if swapped { "new card swapped in" } else { "card in view" });
                    }
                    last_status = None;
                }
                StreamEvent::Gone { .. } if !a.quiet => {
                    eprintln!("mtgcat: card removed");
                    last_status = None;
                }
                _ => {}
            }
        }
        if card.is_none() && live {
            status(&mut last_status, "no card in view", a.quiet);
        }
        let Some(card) = card else {
            if per_file && !a.quiet {
                eprintln!("mtgcat: {label}: no card found");
            }
            continue;
        };
        if !matches!(track, Track::NewCard | Track::Swapped | Track::Same) || t - last_read < a.read_interval {
            continue;
        }
        if p.focus.as_ref().map_or(false, |f| f.is_sweeping()) {
            status(&mut last_status, "focusing", a.quiet);
            continue;
        }
        last_read = t;
        let att = p.read_card(&card);
        p.debug_save(&card, att.as_ref());
        let Some(att) = att else { continue };
        ov.rot180 = att.orient == Orient::Rot180;
        ov.state = match (att.confident, att.reject) {
            (true, _) => PState::Confident,
            (false, Some(r)) => {
                ov.reason = r.as_str().to_string();
                PState::Poor
            }
            _ => PState::Reading,
        };
        push(&mut ov);
        if a.verbose >= 1 {
            eprintln!(
                "mtgcat: {label} t={t:.2} {} {:?} conf {:.0} -> {} score {:.3} margin {:.3}{}",
                att.orient.name(),
                att.read.as_ref().map_or("", |r| r.text.as_str()),
                att.read.as_ref().map_or(0.0, |r| r.confidence),
                att.id().map_or("-", |i| i.name.as_str()),
                att.score(),
                att.matched.as_ref().map_or(0.0, |m| m.margin()),
                if att.confident { " CONFIDENT" } else { att.reject.map_or("", |r| r.as_str()) }
            );
        }
        if !att.confident {
            if live {
                status(&mut last_status, if att.reject.is_some() { "card in view, waiting for a clear picture" } else { "card in view, reading" }, a.quiet);
            } else if per_file && !a.quiet {
                eprintln!(
                    "mtgcat: {label}: not confident (best guess {:?}, score {:.3}{})",
                    att.id().map_or("-", |i| i.name.as_str()),
                    att.score(),
                    att.reject.map_or(String::new(), |r| format!(", {}", r.as_str()))
                );
            }
            continue;
        }
        p.stats.confident += 1;
        let id = att.id().unwrap().clone();
        let ev = stream.observe(&id);
        ov.guess = stream.voter.leader().map(|(n, v)| (n.to_string(), v));
        push(&mut ov);
        let Some(ev) = ev else { continue };
        let source = (!live).then_some(label.as_str());
        let accepted = |name: &str| !a.confirm || confirm(name);
        match ev {
            StreamEvent::Card { session, id, votes } => {
                if !accepted(&id.name) {
                    stream.voter.reset();
                    continue;
                }
                p.stats.printed += 1;
                ov.last_printed = Some(id.name.clone());
                push(&mut ov);
                out.emit(&record("card", &id, None, &att, votes, session, source))?;
            }
            StreamEvent::Corrected { session, id, previous, votes } => {
                if !accepted(&id.name) {
                    stream.voter.reset();
                    continue;
                }
                p.stats.corrected += 1;
                ov.last_printed = Some(id.name.clone());
                push(&mut ov);
                out.emit(&record("corrected", &id, Some(&previous), &att, votes, session, source))?;
            }
            _ => {}
        }
        if a.once {
            return Ok(0);
        }
    }
    Ok(0)
}

pub fn summary(p: &Pipeline, elapsed: Duration) -> String {
    let s = &p.stats;
    format!(
        "frames {} | with card {} | gated {} | OCR calls {} (avg {} ms) | VLM calls {} (avg {} ms) | confident reads {} | printed {} | corrected {} | {:.1}s",
        s.frames,
        s.with_card,
        s.gated,
        s.ocr_calls,
        if s.ocr_calls > 0 { s.ocr_ms / s.ocr_calls as u128 } else { 0 },
        s.vlm_calls,
        if s.vlm_calls > 0 { s.vlm_ms / s.vlm_calls as u128 } else { 0 },
        s.confident,
        s.printed,
        s.corrected,
        elapsed.as_secs_f64()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::matcher::{best_matches, tests::fixture};

    #[test]
    fn confidence_rule_needs_all_three() {
        let c = fixture();
        let cfg = Confidence::default();
        let clear = best_matches(&c, "Lightning Bolt");
        assert!(is_confident(90.0, &clear, &cfg));
        assert!(!is_confident(15.0, &clear, &cfg), "low OCR confidence");
        let fuzzy = best_matches(&c, "Lghtnxng Bxlt");
        assert!(!is_confident(90.0, &fuzzy, &cfg), "low score {fuzzy:?}");
        let ambiguous = best_matches(&c, "Lightning");
        assert!(!is_confident(90.0, &ambiguous, &cfg), "small margin {ambiguous:?}");
    }
}
