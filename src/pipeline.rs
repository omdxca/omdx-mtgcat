// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Wires source -> detector -> tracker -> quality gate -> reader -> matcher ->
//! confidence rule -> voter -> output.

use crate::capture::{Frame, FrameSource};
use crate::catalog::{matcher, CardIdentity, Catalog};
use crate::art;
use std::collections::HashMap;
use crate::cli::{Flip, Method, ReaderMode, RunArgs};
use crate::output::{now_ts, Output, PriceEvent, Record};
use crate::price::{self, Done, Job, PriceClient, PriceService};
use crate::read::{tesseract, vlm::{self, Vlm, VlmWorker}, RawRead};
use crate::stream::{CardStream, StreamEvent};
use crate::preview::overlay::{Overlay, PState};
use crate::tracker::{Track, TrackConfig};
use crate::vision::detect::{self, DetectConfig, CARD_ASPECT};
use crate::vision::quality::{self, QualityConfig, Reject};
use crate::vision::warp::{self, Orient, ART_BOX, TITLE_CROPS};
use crate::vision::{hash, Quad};
use crate::vote::VoteConfig;
use crate::unique::{key_of, Decision, Unique};
use anyhow::Result;
use image::RgbImage;
use std::io::BufRead;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Confidence {
    pub min_score: f32,
    pub min_margin: f32,
    pub min_ocr_conf: f32,
    /// Second, looser rule for stylised (old-frame) titles that OCR garbles:
    /// a lower match score is accepted when the lead over the next card is wide
    /// and the text is long enough to mean something. 0 = off.
    pub loose_score: f32,
    pub loose_margin: f32,
}

impl Default for Confidence {
    fn default() -> Self {
        Confidence { min_score: 0.85, min_margin: 0.06, min_ocr_conf: 25.0, loose_score: 0.72, loose_margin: 0.15 }
    }
}

/// tesseract word confidence still required by the loose rule (it rejects pure noise).
pub const LOOSE_MIN_OCR_CONF: f32 = 5.0;

/// The confidence rule: OCR confidence high AND match score high AND a clear
/// lead over the best *different* card. An exact hit only needs to beat the
/// runner-up at all (real names one letter apart, e.g. Lightning Bolt / Colt).
pub fn is_confident(ocr_conf: f32, m: &matcher::MatchResult, c: &Confidence) -> bool {
    let exact = m.score() >= 0.999 && m.margin() > 0.0;
    let strict = ocr_conf >= c.min_ocr_conf && m.score() >= c.min_score && (m.margin() >= c.min_margin || exact);
    let letters = m.query.chars().filter(|ch| ch.is_alphabetic()).count();
    let loose = c.loose_score > 0.0 && m.score() >= c.loose_score && m.margin() >= c.loose_margin && letters >= 8 && ocr_conf >= LOOSE_MIN_OCR_CONF;
    m.best.is_some() && (strict || loose)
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
    /// Picture match (--method image|both). For a title read it is only set when
    /// the picture named the same card (then it supplies the set for --set).
    pub art: Option<ArtHit>,
}

/// Result of one picture match.
#[derive(Debug, Clone)]
pub struct ArtHit {
    pub id: CardIdentity,
    pub inliers: u32,
    pub runner_up: u32,
    pub accepted: bool,
    pub set: Option<art::SetInfo>,
    /// The printing whose image matched best (its page is the --link target).
    pub print: art::PrintRef,
    pub ms: f64,
}

impl Attempt {
    /// Title reads: fuzzy-match score. Picture matches: lead over the runner-up
    /// (1 - runner-up inliers / best inliers).
    pub(crate) fn score(&self) -> f32 {
        match (&self.matched, &self.art) {
            (Some(m), _) => m.score(),
            (None, Some(h)) if h.inliers > 0 => 1.0 - h.runner_up as f32 / h.inliers as f32,
            _ => 0.0,
        }
    }
    pub fn id(&self) -> Option<&CardIdentity> {
        match &self.matched {
            Some(m) => m.best.as_ref().map(|c| &c.id),
            None => self.art.as_ref().map(|h| &h.id),
        }
    }
    /// "image" for a picture match, "text" for a title read.
    pub fn method(&self) -> &'static str {
        if self.matched.is_none() && self.art.is_some() {
            "image"
        } else {
            "text"
        }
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
    vlm: Option<VlmWorker>,
    /// Orientation and crop the vision model should read next (set by `read_card`).
    vlm_want: Option<(Orient, usize)>,
    debug_n: u64,
    prev_quad: Option<Quad>,
    locate_n: u64,
    pub preview: Option<std::sync::Arc<crate::preview::Hub>>,
    pub focus: Option<crate::focus::FocusCtl>,
    pub stats: Stats,
    /// Picture index (--method image|both).
    pub art: Option<art::ArtIndex>,
    pub art_cfg: art::MatchConfig,
    /// Saved scan images (none with --no-save-scans).
    pub scans: Option<crate::scans::ScanSaver>,
    /// Candidate images of the card sessions.
    pub shots: crate::scans::Shots,
    /// --set: settles ambiguous sets from the card itself (None with --no-settle-set).
    settler: Option<art::settle::Settler>,
    /// Per (card session, candidates): tries so far and the printing chosen.
    settled: HashMap<(u64, String), (u8, Option<(String, &'static str)>)>,
    /// `--hires-still`: printing a hi-res still chose, per (card session, card name).
    hires_settled: HashMap<(u64, String), String>,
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
    pub art_calls: u64,
    pub art_ms: f64,
    pub disagreements: u64,
    /// Ambiguous sets looked at / settled, and the time it took.
    pub settle_calls: u64,
    pub settle_ms: f64,
    pub settled: u64,
    /// `--hires-still`: stills taken, sets they settled, total pause of the normal stream (ms).
    pub hires_stills: u64,
    pub hires_settled: u64,
    pub hires_ms: f64,
}

impl<'a> Pipeline<'a> {
    pub fn new(catalog: &'a Catalog, args: RunArgs) -> Result<Self> {
        let conf = Confidence { min_score: args.min_score, min_margin: args.min_margin, min_ocr_conf: args.min_ocr_conf, loose_score: args.loose_score, loose_margin: args.loose_margin };
        let qcfg = QualityConfig { min_sharpness: args.min_sharpness, max_glare: args.max_glare, ..Default::default() };
        let art = if args.method != Method::Text {
            let dir = args.data_dir.clone().unwrap_or_else(crate::catalog::index::default_data_dir);
            let t0 = Instant::now();
            let ix = art::ArtIndex::load(&dir)?;
            if !args.quiet {
                eprintln!("mtgcat: picture index: {} images, loaded in {} ms", ix.len(), t0.elapsed().as_millis());
            }
            if args.set && !ix.meta.printings_known && !args.quiet {
                eprintln!("mtgcat: --set: the index does not know which printings share an artwork; sets are marked \"?\" (see `mtgcat index info`)");
            }
            Some(ix)
        } else {
            None
        };
        let art_cfg = args.art.config();
        let settler = match &art {
            Some(ix) if args.set && !args.no_settle_set && ix.meta.printings_known => {
                let dir = args.data_dir.clone().unwrap_or_else(crate::catalog::index::default_data_dir);
                Some(art::settle::Settler::new(&art::index::images_dir(&dir, &ix.meta.bulk), &ix.cards))
            }
            _ => None,
        };
        let vlm = match args.reader {
            _ if args.method == Method::Image => None,
            ReaderMode::Tesseract => None,
            mode => {
                let v = Vlm::new(&args.endpoint, &args.model, Duration::from_secs(30));
                if v.reachable() {
                    if !args.quiet {
                        eprintln!("mtgcat: vision model on ({} {})", args.model, args.endpoint);
                    }
                    Some(VlmWorker::spawn(v, args.vlm_width, args.input.is_none()))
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
        if args.method != Method::Image && args.reader != ReaderMode::Vlm && !tesseract::available() {
            anyhow::bail!("tesseract not found; install the tesseract-ocr and tesseract-ocr-eng packages");
        }
        if let Some(d) = &args.debug_dir {
            std::fs::create_dir_all(d)?;
        }
        Ok(Pipeline { catalog, args, conf, qcfg, dcfg: DetectConfig::default(), vlm, vlm_want: None, debug_n: 0, prev_quad: None, locate_n: 0, preview: None, focus: None, stats: Stats::default(), art, art_cfg, scans: None, shots: Default::default(), settler, settled: HashMap::new(), hires_settled: HashMap::new() })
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
        let mut a = Attempt { orient: o, crop, reject: None, vlm_ok: false, sharpness: q.sharpness, read: None, matched: None, confident: false, art: None };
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
        if let (Some(d), true) = (&self.args.debug_dir, self.args.verbose >= 2) {
            let _ = prepared.save(d.join(format!("{:05}-try-{}-crop{crop}.png", self.debug_n + 1, o.name())));
        }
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
        self.vlm_want = None;
        if best.as_ref().map_or(false, |b| self.is_strong(b)) {
            return best;
        }
        // Ask the vision model too (in the background) unless tesseract already has an
        // exact read; only for strips that passed its sharpness gate.
        let gated_ok: Vec<&Attempt> = all.iter().filter(|a| a.vlm_ok).collect();
        if self.vlm.is_some() && !gated_ok.is_empty() {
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
            self.vlm_want = Some(pick.map_or((Orient::Upright, 0), |a| (a.orient, a.crop)));
        }
        best
    }

    /// Match the card's picture against the index, in the orientations --flip allows
    /// (upright and turned; mirrored too with --flip auto when nothing is accepted).
    pub fn read_art(&mut self, card: &RgbImage) -> Option<Attempt> {
        let ix = self.art.as_ref()?;
        let mut orients = self.orients(false).to_vec();
        if self.args.flip == Flip::Auto {
            orients.extend(self.orients(true));
        }
        let (o, m) = ix.query_oriented(card, &orients, &self.art_cfg);
        self.stats.art_calls += 1;
        self.stats.art_ms += m.ms();
        let best = m.best()?;
        let c = &ix.cards[best.idx];
        let hit = ArtHit {
            id: CardIdentity { name: c.name.clone(), oracle_id: c.oracle_id.clone(), face: c.face.clone(), set: None },
            inliers: m.inliers(),
            runner_up: m.runner_up,
            accepted: m.accepted,
            set: ix.set_info(&m),
            print: c.print_ref(),
            ms: m.ms(),
        };
        if self.args.verbose >= 2 {
            for (i, cd) in m.candidates.iter().take(3).enumerate() {
                let a = &ix.cards[cd.idx];
                eprintln!("mtgcat:   picture #{} {} [{}] {} inliers (coarse #{})", i + 1, a.name, a.print_label(), cd.inliers, cd.coarse_rank);
            }
        }
        Some(Attempt { orient: o, crop: 0, reject: None, vlm_ok: false, sharpness: 0.0, read: None, matched: None, confident: m.accepted, art: Some(hit) })
    }

    /// --set: settle ambiguous picture-match sets of these reads from the card itself, choosing
    /// only among the candidates (see `art::settle`). `frame`: the camera frame and the card's
    /// outline in it (for the collector line at full resolution). At most 3 tries per card session
    /// and candidate group; a printing once chosen stays chosen for the session.
    pub fn settle_sets(&mut self, atts: &mut [Attempt], card: &RgbImage, frame: Option<(&RgbImage, &Quad)>, session: u64) {
        const TRIES: u8 = 3;
        if self.settler.is_none() {
            return;
        }
        for att in atts.iter_mut() {
            let orient = att.orient;
            let Some(h) = att.art.as_mut().filter(|h| h.accepted) else { continue };
            let Some(si) = h.set.as_mut().filter(|s| s.set_confidence == "ambiguous" && s.set_candidates.len() > 1) else { continue };
            // A hi-res still chose the printing for this card (only among these candidates).
            if let Some(label) = self.hires_settled.get(&(session, h.id.name.clone())).filter(|l| si.set_candidates.contains(l)) {
                let ix = self.art.as_ref().unwrap();
                if let Some(c) = ix.cards.iter().find(|c| &c.print_label() == label) {
                    apply_printing(si, c, HIRES_RESOLVED_BY);
                    h.print = c.print_ref();
                }
                continue;
            }
            // Still images (not --sequence) are each their own card, whatever the session number.
            let per_file = self.args.input.is_some() && !self.args.sequence;
            let key = (if per_file { self.stats.frames | 1 << 63 } else { session }, si.set_candidates.join("|"));
            if self.settled.len() > 512 {
                self.settled.clear();
            }
            let entry = self.settled.entry(key).or_insert((0, None));
            if entry.1.is_none() && entry.0 < TRIES {
                entry.0 += 1;
                let t0 = Instant::now();
                let up = orient.apply(card);
                let hires = frame.and_then(|(img, q)| collector_card(img, q, orient));
                if let (Some(d), Some(h), Some((_, q))) = (&self.args.debug_dir, &hires, frame) {
                    if self.args.verbose >= 2 {
                        eprintln!("mtgcat:   set check outline {:?} -> {}x{}", q.map(|p| (p.0.round() as i32, p.1.round() as i32)), h.width(), h.height());
                        let _ = h.save(d.join(format!("{:05}-settle-card.png", self.debug_n + 1)));
                    }
                }
                let ix = self.art.as_ref().unwrap();
                let got = self.settler.as_mut().unwrap().settle(&si.set_candidates, &ix.cards, &up, hires.as_ref());
                // only a printing the index has (its id is needed for the price and the link)
                entry.1 = got.filter(|g| ix.labels.contains(&g.label)).map(|g| (g.label, g.by));
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                self.stats.settle_calls += 1;
                self.stats.settle_ms += ms;
                if entry.1.is_some() {
                    self.stats.settled += 1;
                }
                if self.args.verbose >= 1 {
                    eprintln!("mtgcat:   set check {} -> {} ({ms:.0} ms{})", si.set_candidates.join(", "), entry.1.as_ref().map_or("still ambiguous", |e| e.0.as_str()), if hires.is_some() { ", collector line read" } else { "" });
                }
            }
            if let Some((label, by)) = entry.1.clone() {
                let ix = self.art.as_ref().unwrap();
                if let Some(c) = ix.cards.iter().find(|c| c.print_label() == label) {
                    apply_printing(si, c, by);
                    h.print = c.print_ref();
                }
            }
        }
    }

    /// `--hires-still` can work: picture matching with settling on (--set, not --no-settle-set).
    pub fn can_settle(&self) -> bool {
        self.settler.is_some()
    }

    /// `--hires-still`: one frame of the hi-res still. Finds the card (a full search; the outline
    /// in the normal frames is in other pixels and field of view), checks the picture still names
    /// `name`, and settles `cands` from it. Returns the card height in pixels (None: no card found)
    /// and the printing chosen.
    pub fn hires_read(&mut self, img: &RgbImage, name: &str, cands: &[String]) -> (Option<f32>, Option<String>) {
        let Some(q) = detect::detect(img, &self.dcfg, None).map(|d| d.quad) else { return (None, None) };
        let Some(card) = warp::warp_card(img, &q) else { return (None, None) };
        let px = card_height_px(&q);
        let Some(att) = self.read_art(&card) else { return (Some(px), None) };
        let same = att.art.as_ref().is_some_and(|h| h.accepted && h.id.name == name);
        if self.args.verbose >= 1 {
            eprintln!("mtgcat:   hi-res frame {}x{}: card {px:.0} px tall, picture {}", img.width(), img.height(), att.art.as_ref().map_or("-".to_string(), |h| format!("{} ({} inliers{})", h.id.name, h.inliers, if h.accepted { "" } else { ", not accepted" })));
        }
        if !same {
            return (Some(px), None);
        }
        let t0 = Instant::now();
        let up = att.orient.apply(&card);
        let big = collector_card(img, &q, att.orient);
        if let (Some(d), Some(b), true) = (&self.args.debug_dir, &big, self.args.verbose >= 2) {
            let _ = b.save(d.join(format!("{:05}-hires-settle-card.png", self.debug_n + 1)));
        }
        let ix = self.art.as_ref().unwrap();
        let got = self.settler.as_mut().and_then(|s| s.settle(cands, &ix.cards, &up, big.as_ref()));
        let got = got.map(|g| g.label).filter(|l| ix.labels.contains(l) && cands.contains(l));
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.stats.settle_calls += 1;
        self.stats.settle_ms += ms;
        if self.args.verbose >= 1 {
            eprintln!("mtgcat:   hi-res set check {} -> {} ({ms:.0} ms{})", cands.join(", "), got.as_deref().unwrap_or("still ambiguous"), if big.is_some() { ", collector line read" } else { ", card below the collector-line size" });
        }
        (Some(px), got)
    }

    /// `--hires-still` chose `label` for card `name` in `session`: later reads of it get that
    /// printing. Returns its set info (for the preview and the `set` event).
    pub fn hires_apply(&mut self, session: u64, name: &str, label: &str, cands: &[String]) -> Option<art::SetInfo> {
        self.stats.hires_settled += 1;
        self.hires_settled.insert((session, name.to_string()), label.to_string());
        let ix = self.art.as_ref()?;
        let c = ix.cards.iter().find(|c| c.print_label() == label)?;
        let mut si = art::SetInfo { set: String::new(), collector_number: String::new(), set_exact: false, set_confidence: "ambiguous", set_candidates: cands.to_vec(), set_resolved_by: None };
        apply_printing(&mut si, c, HIRES_RESOLVED_BY);
        Some(si)
    }

    /// One read with the chosen --method. `crosscheck` (--method both, after the
    /// picture printed a name): also read the title once so disagreements show up.
    pub fn read_any(&mut self, card: &RgbImage, crosscheck: bool) -> Vec<Attempt> {
        match self.args.method {
            Method::Text => self.read_card(card).into_iter().collect(),
            Method::Image => {
                self.vlm_want = None;
                self.read_art(card).into_iter().collect()
            }
            Method::Both => {
                let img = self.read_art(card);
                if img.as_ref().is_some_and(|a| a.confident) {
                    self.vlm_want = None;
                    if !crosscheck {
                        return img.into_iter().collect();
                    }
                    let txt = self.read_card(card);
                    self.vlm_want = None;
                    return img.into_iter().chain(txt).collect();
                }
                // Picture not conclusive: read the title. When both name the same
                // card, keep the picture's set.
                let mut txt = self.read_card(card);
                if let (Some(t), Some(h)) = (txt.as_mut(), img.as_ref().and_then(|i| i.art.as_ref())) {
                    if t.id().is_some_and(|id| id.name == h.id.name) {
                        t.art = Some(h.clone());
                    }
                }
                match txt {
                    Some(t) => vec![t],
                    None => img.into_iter().collect(),
                }
            }
        }
    }

    /// An exact match of a real card name with a clear lead (fast-accept rule).
    /// A picture match is strong with twice the inliers the accept rule needs and
    /// three times the runner-up.
    pub fn is_strong(&self, a: &Attempt) -> bool {
        if let (None, Some(h)) = (&a.matched, &a.art) {
            return h.accepted && h.inliers >= 2 * self.art_cfg.min_inliers && h.inliers as f32 >= 3.0 * h.runner_up as f32;
        }
        a.confident && a.matched.as_ref().map_or(false, |m| m.score() >= 0.999 && m.margin() >= self.args.fast_margin)
    }

    /// Start a vision-model read of the strip `read_card` asked for, if the model is
    /// idle and due. Before a name is printed it runs back to back; after, at most
    /// every --vlm-interval seconds (it only matters for corrections then).
    pub fn submit_vlm(&mut self, card: &RgbImage, tag: u64, printed: bool) {
        let (Some(w), Some((o, crop))) = (self.vlm.as_mut(), self.vlm_want) else { return };
        if w.busy() {
            return;
        }
        let gap = if printed { self.args.vlm_interval } else { 0.0 };
        if w.last_start.map_or(false, |t| t.elapsed().as_secs_f64() < gap) {
            return;
        }
        // A taller strip covering both crop positions.
        let strip = warp::crop_frac(&o.apply(card), (0.02, 0.0, 0.88, 0.2));
        w.submit(vlm::Job { strip, tag, orient: o, crop });
    }

    /// A vision-model request is in flight (scan images: did `submit_vlm` send this frame?).
    pub(crate) fn vlm_busy(&self) -> bool {
        self.vlm.as_ref().is_some_and(|w| w.busy())
    }

    /// The vision model's answer for card session `tag`, if one is ready
    /// (`wait`: block until the request in flight finishes).
    pub fn poll_vlm(&mut self, tag: u64, wait: bool) -> Option<Attempt> {
        self.poll_vlm_any(wait).filter(|(t, _)| *t == tag).map(|(_, a)| a)
    }

    /// The vision model's answer if one is ready, with the session tag it was asked for.
    pub fn poll_vlm_any(&mut self, wait: bool) -> Option<(u64, Attempt)> {
        let d = self.vlm.as_mut()?.poll(wait)?;
        let r = match d.res {
            Ok(r) => r,
            Err(e) => {
                eprintln!("mtgcat: vision model failed: {e}");
                return None;
            }
        };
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
        Some((d.tag, Attempt { orient: d.orient, crop: d.crop, reject: None, vlm_ok: true, sharpness: 0.0, read: Some(r), matched: Some(m), confident, art: None }))
    }

    pub(crate) fn debug_save(&mut self, card: &RgbImage, a: Option<&Attempt>) {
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
        let t0 = Instant::now();
        // Track the previous outline, with a full search every few frames anyway
        // so a wrong lock cannot stick.
        self.locate_n += 1;
        let prev = if allow_whole || self.locate_n % 8 == 0 { None } else { self.prev_quad.as_ref() };
        let q = detect::detect(img, &self.dcfg, prev).map(|d| d.quad);
        if self.args.verbose >= 2 {
            eprintln!("mtgcat: detect {} ms", t0.elapsed().as_millis());
        }
        self.prev_quad = q;
        q
    }
}

/// `set_resolved_by` for a set a `--hires-still` settled (read from the collector line there).
pub const HIRES_RESOLVED_BY: &str = "collector_line_hires";

fn apply_printing(si: &mut art::SetInfo, c: &art::index::ArtCard, by: &'static str) {
    si.set = c.set.clone();
    si.collector_number = c.collector_number.clone();
    si.set_exact = true;
    si.set_confidence = "exact";
    si.set_resolved_by = Some(by);
}

/// Card height in pixels from its outline (the longer side: the outline may start on a long side).
pub(crate) fn card_height_px(q: &Quad) -> f32 {
    let side = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let hpx = (side(q[0], q[3]) + side(q[1], q[2])) / 2.0;
    let wpx = (side(q[0], q[1]) + side(q[3], q[2])) / 2.0;
    hpx.max(wpx)
}

/// The card at its size in the frame, padded past the outline, for the collector line; None when it
/// is below the collector-line size (`art::settle::min_card_px_for_ocr`).
pub(crate) fn collector_card(img: &RgbImage, q: &Quad, orient: Orient) -> Option<RgbImage> {
    let hpx = card_height_px(q);
    if hpx < art::settle::min_card_px_for_ocr() {
        return None;
    }
    // padded so the collector band can look past an outline that is off at the bottom
    let pad = art::settle::COLLECTOR_PAD;
    let pq: Quad = [(-pad, -pad), (1.0 + pad, -pad), (1.0 + pad, 1.0 + pad), (-pad, 1.0 + pad)].map(|(u, v)| crate::vision::detect::card_point(q, u, v));
    let h = (hpx.min(1600.0) * (1.0 + 2.0 * pad)) as u32;
    crate::vision::warp::warp_card_sized(img, &pq, h * 630 / 880, h).map(|c| orient.apply(&c))
}

pub(crate) fn whole_is_card(img: &RgbImage) -> bool {
    let ar = img.height() as f32 / img.width() as f32;
    (ar / CARD_ASPECT - 1.0).abs() < 0.06
}

/// `--link`: the page of the matched printing when a picture matched this card, else the card's own page.
pub(crate) fn link_for(cat: &Catalog, id: &CardIdentity, a: &Attempt) -> String {
    match a.art.as_ref().filter(|h| h.id.name == id.name) {
        Some(h) => crate::link::print_url(&h.print.set, &h.print.collector_number, &h.print.name),
        None => cat.card_url(id),
    }
}

pub(crate) fn record<'b>(event: &'b str, id: &'b CardIdentity, previous: Option<&'b str>, a: &'b Attempt, votes: u32, session: u64, source: Option<&'b str>, want_set: bool, link: Option<String>) -> Record<'b> {
    let pic = a.art.as_ref().filter(|h| h.id.name == id.name);
    Record {
        scryfall_uri: link,
        method: a.method(),
        inliers: pic.map(|h| h.inliers),
        runner_up: pic.map(|h| h.runner_up),
        set: pic.filter(|_| want_set).and_then(|h| h.set.as_ref()),
        event,
        id,
        previous,
        score: (a.score() as f64 * 1000.0).round() / 1000.0,
        ocr_conf: a.read.as_ref().map_or(0.0, |r| (r.confidence as f64 * 10.0).round() / 10.0),
        votes,
        reader: a.read.as_ref().map_or(if a.method() == "image" { "image" } else { "none" }, |r| r.reader),
        orient: a.orient.name(),
        session,
        track: None,
        bbox: None,
        source,
        image: None,
        ts: (now_ts() * 1000.0).round() / 1000.0,
    }
}

/// Prompt on stderr / read stdin. Returns true to accept.
pub(crate) fn confirm(name: &str) -> bool {
    eprint!("mtgcat: {name}?  [Enter = accept, r = re-read] ");
    let mut s = String::new();
    match std::io::stdin().lock().read_line(&mut s) {
        Ok(0) | Err(_) => true,
        Ok(_) => !s.trim().eq_ignore_ascii_case("r"),
    }
}

/// A card that was printed and is waiting for its price (`--price`), or whose price the preview
/// shows (`--include-price-preview`).
pub(crate) struct PriceMeta {
    pub session: u64,
    pub name: String,
    pub oracle_id: String,
    pub link: Option<String>,
    pub source: Option<String>,
    /// Write a `price` event (--price); false: for the preview only.
    pub print: bool,
}

/// A price for the preview: (card session, card name, short USD text).
pub(crate) type PreviewPrice = (u64, String, String);

/// `--price`: lookups run on a worker thread; answers are printed as `price` events when they
/// arrive. `--include-price-preview`: answers also go to the preview.
pub(crate) struct PriceCtx {
    svc: PriceService,
    meta: std::collections::HashMap<u64, PriceMeta>,
    next: u64,
    quiet: bool,
}

impl PriceCtx {
    pub(crate) fn new(a: &RunArgs) -> Self {
        let cache = match a.price_cache.as_deref() {
            Some("none") => None,
            Some(d) => Some(std::path::PathBuf::from(d)),
            None => price::default_cache_dir(),
        };
        PriceCtx { svc: PriceService::start(PriceClient::new(cache).with_source(a.price_source.into(), None)), meta: Default::default(), next: 0, quiet: a.quiet }
    }

    pub(crate) fn submit(&mut self, lookup: price::Lookup, meta: PriceMeta) {
        self.next += 1;
        self.meta.insert(self.next, meta);
        self.svc.submit(Job { tag: self.next, lookup });
    }

    fn emit(&mut self, out: &mut Output, done: Vec<Done>) -> Result<Vec<PreviewPrice>> {
        let mut shown = Vec::new();
        for d in done {
            let Some(m) = self.meta.remove(&d.job.tag) else { continue };
            match d.result {
                Ok(report) if !m.print => shown.push((m.session, m.name.clone(), report.short_usd())),
                Ok(report) => {
                    shown.push((m.session, m.name.clone(), report.short_usd()));
                    let text = report.text();
                    out.emit_price(&PriceEvent {
                        event: "price",
                        session: m.session,
                        name: &m.name,
                        oracle_id: &m.oracle_id,
                        scryfall_uri: m.link.as_deref(),
                        fields: report.fields(),
                        source: m.source.as_deref(),
                        ts: (now_ts() * 1000.0).round() / 1000.0,
                        text: &text,
                    })?;
                }
                Err(e) if d.silent || !m.print => {
                    let _ = e;
                    if m.print {
                        out.price_failed(m.session, &m.name)?;
                    }
                }
                Err(e) => {
                    out.price_failed(m.session, &m.name)?;
                    if !self.quiet {
                        eprintln!("mtgcat: no price for {}: {e}", m.name);
                    }
                }
            }
        }
        Ok(shown)
    }

    pub(crate) fn poll(&mut self, out: &mut Output) -> Result<Vec<PreviewPrice>> {
        let d = self.svc.poll();
        out.tick()?;
        self.emit(out, d)
    }

    pub(crate) fn drain(&mut self, out: &mut Output) -> Result<()> {
        // Only lookups that print are waited for.
        if self.meta.values().all(|m| !m.print) {
            return Ok(());
        }
        let idle = if crate::INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) { 3 } else { 12 };
        let d = self.svc.drain(Duration::from_secs(idle));
        self.emit(out, d).map(|_| ())
    }
}

/// What to look up for a printed card: the matched printing when a picture match named the card
/// and its set is known exactly (whether or not `--set` prints it), else every printing (the spread).
/// An ambiguous set whose candidates are all in one set also counts as that set matched: the price
/// is then the matched printing's, or the set's choice when the matched printing is not a candidate.
pub(crate) fn price_lookup(_a: &RunArgs, id: &CardIdentity, att: &Attempt) -> price::Lookup {
    let Some(h) = att.art.as_ref().filter(|h| h.id.name == id.name) else {
        return price::lookup_for(&id.name, None);
    };
    let Some(si) = h.set.as_ref().filter(|s| !s.set.is_empty()) else {
        return price::lookup_for(&id.name, None);
    };
    match si.set_confidence {
        "exact" if !h.print.id.is_empty() => price::Lookup::Print(h.print.id.clone()),
        "ambiguous" if one_set(&si.set_candidates) => {
            let me = format!("{} #{}", h.print.set, h.print.collector_number);
            if !h.print.id.is_empty() && (si.set_candidates.is_empty() || si.set_candidates.contains(&me)) {
                price::Lookup::Print(h.print.id.clone())
            } else {
                price::Lookup::Set { name: id.name.clone(), set: si.set.clone(), collector_number: Some(si.collector_number.clone()).filter(|c| !c.is_empty()) }
            }
        }
        _ => price::lookup_for(&id.name, None),
    }
}

/// True when every candidate label ("mh3 #71") names the same set.
fn one_set(cands: &[String]) -> bool {
    let set_of = |c: &String| c.split(" #").next().unwrap_or("").to_ascii_lowercase();
    cands.first().is_some_and(|first| cands.iter().all(|c| set_of(c) == set_of(first)))
}

/// Save the scan image of a printed card (or correction) and put its path in the record's `image`.
/// `track`: the card's number with --max-card-count K>=2 (then it names the file), else the session.
/// Called only for events that are written (not --unique repeats).
pub(crate) fn save_scan(p: &mut Pipeline, rec: &mut Record, track: Option<u32>, vlm: bool) {
    if p.scans.is_none() {
        return;
    }
    let Some(shot) = p.shots.pick(rec.session, vlm) else {
        if p.args.verbose > 0 {
            eprintln!("mtgcat: no image of {} to save (session {})", rec.id.name, rec.session);
        }
        return;
    };
    let orient = Orient::from_name(rec.orient);
    let set = rec.set.map(|s| (s.set.as_str(), s.collector_number.as_str()));
    let id = track.map_or(rec.session, u64::from);
    let path = p.scans.as_mut().and_then(|s| s.save(shot, orient, id, &rec.id.name, set));
    rec.image = path.map(|p| p.display().to_string());
}

/// Preview set tag for a card name (single-card mode), see `multi::slot_set_tag`.
fn preview_set_tag(p: &Pipeline, pic_sets: &std::collections::HashMap<String, String>, name: &str) -> String {
    if p.art.is_none() {
        return String::new();
    }
    pic_sets.get(name).cloned().unwrap_or_else(|| " (?)".to_string())
}

/// `--unique`: true when this card or corrected event is a repeat and must not be written
/// (nor priced). `previous` is set for corrections.
/// --include-price-preview with a preview to show it on.
pub(crate) fn preview_prices(p: &Pipeline) -> bool {
    p.args.include_price_preview && p.preview.is_some()
}

/// The preview's "Unique: N": a `card` (previous None) or `corrected` event was written.
pub(crate) fn note_printed(p: &Pipeline, rec: &Record, previous: Option<&str>) {
    if let Some(h) = &p.preview {
        h.note_printed(rec.session, key_of(&rec.id.name, p.args.set, rec.set), previous);
    }
}

pub(crate) fn suppressed(unique: Option<&mut Unique>, rec: &Record, previous: Option<&str>, verbose: u8) -> bool {
    let Some(u) = unique else { return false };
    let key = key_of(&rec.id.name, u.by_set(), rec.set);
    let d = match previous {
        Some(prev) => u.corrected_in(rec.session, key.clone(), prev),
        None => u.card_in(rec.session, key.clone()),
    };
    if d == Decision::Suppress {
        if verbose >= 1 {
            let what = if previous.is_some() { format!("{} (corrected)", rec.id.name) } else { rec.id.name.clone() };
            let set = rec.set.filter(|_| u.by_set()).map_or(String::new(), |s| s.suffix());
            eprintln!("mtgcat: --unique: {what}{set} already seen (session {}), not printed", rec.session);
        }
        return true;
    }
    false
}

/// Most frames of one hi-res still read (it stops at the first that settles the set).
pub const HIRES_FRAMES: u32 = 3;
/// Longest time spent reading hi-res frames (after the settle time), seconds.
pub const HIRES_MAX_SECS: f64 = 3.0;

/// How long a hi-res still paused the normal stream, in parts (ms).
#[derive(Debug, Default, Clone, Copy)]
pub struct HiresTiming {
    pub to_hires: f64,
    pub reading: f64,
    pub back: f64,
    pub total: f64,
}

/// `--hires-still`: switch `src` to its largest mode, read up to [`HIRES_FRAMES`] frames after the
/// settle time and settle `cands` for card `name` from them, then switch back. `notice` shows a
/// note on the preview (None clears it). Ok(None): the source has no larger mode.
pub fn hires_still(p: &mut Pipeline, src: &mut dyn FrameSource, name: &str, cands: &[String], notice: &mut dyn FnMut(Option<String>)) -> Result<Option<(crate::hires::Outcome, HiresTiming)>> {
    let Some((w, h)) = src.hires_mode() else { return Ok(None) };
    let t0 = Instant::now();
    notice(Some(format!("hi-res still {w}x{h}...")));
    let sw = match src.hires_begin() {
        Ok(Some(sw)) => sw,
        Ok(None) => {
            notice(None);
            return Ok(None);
        }
        Err(e) => {
            notice(None);
            return Err(e);
        }
    };
    let began = Instant::now();
    let mut tm = HiresTiming { to_hires: sw.switch.as_secs_f64() * 1000.0, ..Default::default() };
    if p.args.verbose >= 1 {
        eprintln!("mtgcat: hi-res still: {}x{} in {:.0} ms{}", sw.width, sw.height, tm.to_hires, if sw.notes.is_empty() { String::new() } else { format!("; put back {}", sw.notes.join(", ")) });
    }
    let mut o = crate::hires::Outcome::default();
    let mut got = None;
    let read_from = began + sw.settle;
    let deadline = read_from + Duration::from_secs_f64(HIRES_MAX_SECS);
    let mut err = None;
    while o.frames < HIRES_FRAMES && Instant::now() < deadline && !crate::INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) {
        let fr = match src.next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                err = Some(e);
                break;
            }
        };
        if Instant::now() < read_from {
            continue;
        }
        o.frames += 1;
        let (px, label) = p.hires_read(&fr.img, name, cands);
        if let Some(px) = px {
            o.with_card += 1;
            o.card_px = o.card_px.max(px);
        }
        if label.is_some() {
            got = label;
            break;
        }
    }
    let t_back = Instant::now();
    let back = src.hires_end();
    notice(None);
    let back = back?;
    if let Some(e) = err {
        return Err(e);
    }
    tm.back = t_back.elapsed().as_secs_f64() * 1000.0;
    tm.reading = (t_back - began).as_secs_f64() * 1000.0;
    tm.total = t0.elapsed().as_secs_f64() * 1000.0;
    if p.args.verbose >= 1 && !back.notes.is_empty() {
        eprintln!("mtgcat: hi-res still: back to the normal mode, put back {}", back.notes.join(", "));
    }
    o.label = got;
    p.stats.hires_stills += 1;
    p.stats.hires_ms += tm.total;
    Ok(Some((o, tm)))
}

pub fn run(p: &mut Pipeline, src: &mut dyn FrameSource, out: &mut Output, live: bool, unique: Option<&mut Unique>) -> Result<i32> {
    let mut prices = (p.args.price || preview_prices(p)).then(|| PriceCtx::new(&p.args));
    let r = if p.args.multi_mode() { crate::multi::run_loop(p, src, out, live, &mut prices, unique) } else { run_loop(p, src, out, live, &mut prices, unique) };
    // Prices still on their way arrive after the last card (also after Ctrl-C, briefly).
    if let Some(pc) = prices.as_mut() {
        let _ = pc.drain(out);
    }
    r
}

fn run_loop(p: &mut Pipeline, src: &mut dyn FrameSource, out: &mut Output, live: bool, prices: &mut Option<PriceCtx>, mut unique: Option<&mut Unique>) -> Result<i32> {
    let a = p.args.clone();
    let per_file = !live && !a.sequence;
    let tcfg = TrackConfig { absent_secs: a.absent, swap_bits: a.swap_bits, ..Default::default() };
    let vcfg = VoteConfig { votes_to_print: if per_file { 1 } else { a.votes }, correction_margin: a.correction_margin, fast_votes: a.fast_votes };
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
    // --method both: title read once more after the picture printed; names each method gave this session.
    let mut crosschecked = false;
    let mut seen: (Option<String>, Option<String>) = (None, None);
    // Preview set tags: the latest accepted picture match's set per card name, this card session.
    let mut pic_sets: std::collections::HashMap<String, String> = Default::default();
    let mut focus_roi: Option<Quad> = None;
    let mut focus_last: Option<Quad> = None;
    // --hires-still: on for the camera (and --sequence replays) with set settling, when the source
    // has a bigger mode. `hires_due`: (session, card name, candidates) to take a still for.
    let mut hires_on = a.hires_still == "auto" && (live || a.sequence) && p.can_settle() && src.hires_mode().is_some();
    let mut hires_policy = crate::hires::Policy::new(crate::hires::PolicyConfig { after: a.hires_still_after.max(0.0), ..Default::default() });
    let mut hires_due: Option<(u64, String, Vec<String>)> = None;
    // After a still the lens is moving back for a moment: the focus search ignores those frames.
    let mut focus_hold: Option<Instant> = None;
    let mut last_t = 0.0f64;
    if hires_on && a.verbose >= 1 {
        let (w, h) = src.hires_mode().unwrap();
        eprintln!("mtgcat: --hires-still auto: a set still ambiguous after {:.1}s gets a {w}x{h} still", a.hires_still_after);
    }
    let hub = p.preview.clone();
    let show_prices = preview_prices(p);
    let mut ov = Overlay::default();
    let push = |ov: &mut Overlay| {
        if let Some(h) = &hub {
            ov.updated = Instant::now();
            h.set_overlay(ov.clone());
        }
    };
    loop {
        if let Some((session, name, cands)) = hires_due.take() {
            let r = {
                let mut note = |n: Option<String>| {
                    ov.notice = n;
                    push(&mut ov);
                };
                hires_still(p, src, &name, &cands, &mut note)
            };
            match r {
                Ok(Some((o, tm))) => {
                    hires_policy.done(last_t + tm.total / 1000.0, session, &name, o.label.is_some());
                    focus_hold = Some(Instant::now() + Duration::from_millis(600));
                    if !a.quiet {
                        eprintln!(
                            "mtgcat: hi-res still for {name}: {} ({} of {} frames with the card, {:.0} px tall; stream paused {:.1} s: {:.0} ms switch, {:.0} ms reading, {:.0} ms back)",
                            o.label.as_deref().map_or("set still ambiguous".to_string(), |l| format!("set {l}")),
                            o.with_card,
                            o.frames,
                            o.card_px,
                            tm.total / 1000.0,
                            tm.to_hires,
                            tm.reading,
                            tm.back
                        );
                    }
                    if let Some(label) = &o.label {
                        if let Some(si) = p.hires_apply(session, &name, label, &cands) {
                            let tag = crate::preview::overlay::set_tag(Some(&si));
                            pic_sets.insert(name.clone(), tag.clone());
                            if session == stream.tracker.session {
                                if ov.guess.as_ref().is_some_and(|(n, _)| *n == name) {
                                    ov.guess_set = tag.clone();
                                }
                                // Already printed with the ambiguous set: say which printing it is.
                                if stream.voter.emitted() == Some(name.as_str()) {
                                    if ov.last_printed.as_deref() == Some(name.as_str()) {
                                        ov.printed_set = tag.clone();
                                    }
                                    let q = crate::link::search_query(&name, &si.set, &si.collector_number);
                                    if !a.quiet {
                                        eprintln!("mtgcat: {name}: printing {} #{} ({q})", si.set, si.collector_number);
                                    }
                                    if let serde_json::Value::Object(m) = serde_json::json!({"event": "set", "session": session, "name": name, "set": si.set, "collector_number": si.collector_number, "set_exact": true, "set_confidence": "exact", "set_candidates": si.set_candidates, "set_resolved_by": HIRES_RESOLVED_BY, "scryfall": q, "scryfall_url": crate::link::card_url(&si.set, &si.collector_number), "ts": (now_ts() * 1000.0).round() / 1000.0}) {
                                        out.emit_event(m)?;
                                    }
                                }
                            }
                            push(&mut ov);
                        }
                    }
                }
                Ok(None) => hires_on = false,
                Err(e) => {
                    // The normal stream is back (or the error says it is not, and the next frame fails).
                    eprintln!("mtgcat: hi-res still failed: {e:#}; --hires-still is off for the rest of this run");
                    hires_on = false;
                }
            }
        }
        if a.timeout > 0.0 && started.elapsed().as_secs_f64() > a.timeout {
            if !a.quiet {
                eprintln!(
                    "mtgcat: no card recognized within {:.0}s (frames {}, with card {}, OCR reads {})",
                    a.timeout, p.stats.frames, p.stats.with_card, p.stats.ocr_calls
                );
            }
            if let serde_json::Value::Object(m) = serde_json::json!({"event": "timeout", "frames": p.stats.frames, "with_card": p.stats.with_card, "ts": (now_ts() * 1000.0).round() / 1000.0}) {
                out.emit_event(m)?;
            }
            return Ok(5);
        }
        let Some(Frame { img, t, label }) = src.next_frame()? else { break };
        last_t = t;
        if let Some(pc) = prices.as_mut() {
            for (session, name, text) in pc.poll(out)? {
                if session == stream.tracker.session && show_prices {
                    ov.price = Some(format!("{name}: {text}"));
                    push(&mut ov);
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
            stream = CardStream::new(tcfg, vcfg);
            if let Some(u) = unique.as_deref_mut() {
                u.new_session();
            }
            last_read = f64::NEG_INFINITY;
        }
        p.shots.new_frame();
        let quad = p.locate(&img, per_file);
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
        if p.scans.is_some() {
            if let (Some(q), Some(c)) = (&quad, &card) {
                if stream.tracker.in_session() {
                    p.shots.seen(stream.tracker.session, &img, q, c);
                }
            }
        }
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
            let held = focus_hold.is_some_and(|h| Instant::now() < h);
            for l in if held { Vec::new() } else { f.on_frame(t, Some(sharp), new_session, cur_roi.is_some()) } {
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
        if matches!(ev, Some(StreamEvent::Session { .. } | StreamEvent::Gone { .. })) {
            if let Some(u) = unique.as_deref_mut() {
                u.new_session();
            }
            p.shots.keep_only(stream.tracker.session);
            ov.price = None;
            ov.guess_set.clear();
            ov.printed_set.clear();
            pic_sets.clear();
            crosschecked = false;
            seen = (None, None);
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
        if !matches!(track, Track::NewCard | Track::Swapped | Track::Same) {
            continue;
        }
        if p.focus.as_ref().map_or(false, |f| f.is_sweeping()) {
            status(&mut last_status, "focusing", a.quiet);
            continue;
        }
        // Reads for this frame: the vision model's answer if one came back (it runs in
        // the background), then tesseract's, rate limited by --read-interval.
        let tag = stream.tracker.session;
        let mut atts: Vec<Attempt> = Vec::new();
        if live {
            atts.extend(p.poll_vlm(tag, false));
        }
        if t - last_read >= a.read_interval {
            last_read = t;
            let crosscheck = a.method == Method::Both && !crosschecked && stream.voter.emitted().is_some();
            if crosscheck {
                crosschecked = true;
            }
            let mut got = p.read_any(&card, crosscheck);
            p.settle_sets(&mut got, &card, quad.as_ref().map(|q| (&img, q)), tag);
            if hires_on && matches!(track, Track::Same) {
                // A picture match this read: is its set (still) ambiguous?
                let pic = got.iter().filter_map(|g| g.art.as_ref()).find(|h| h.accepted);
                if let Some(h) = pic {
                    let amb = h.set.as_ref().filter(|s| s.set_confidence == "ambiguous" && s.set_candidates.len() > 1);
                    if hires_policy.observe(t, tag, amb.map(|_| h.id.name.as_str())) {
                        hires_due = Some((tag, h.id.name.clone(), amb.unwrap().set_candidates.clone()));
                    }
                }
            }
            p.debug_save(&card, got.first());
            if p.scans.is_some() {
                if let Some(q) = &quad {
                    p.shots.read(tag, &img, q, &card);
                }
            }
            let vlm_before = p.vlm_busy();
            p.submit_vlm(&card, tag, stream.voter.emitted().is_some());
            if p.scans.is_some() && !vlm_before && p.vlm_busy() {
                if let Some(q) = &quad {
                    p.shots.vlm_sent(tag, &img, q, &card);
                }
            }
            atts.extend(got);
            if !live {
                // Files: wait for the answer so results don't depend on timing.
                atts.extend(p.poll_vlm(tag, true));
            }
        }
        let n_atts = atts.len();
        for (ai, att) in atts.into_iter().enumerate() {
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
                    "mtgcat: {label} t={t:.2} {}{} {:?} conf {:.0} -> {} score {:.3} margin {:.3}{}",
                    att.orient.name(),
                    att.art.as_ref().map_or(String::new(), |h| format!(" picture {} inliers (runner-up {}, {:.0} ms)", h.inliers, h.runner_up, h.ms)),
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
                } else if per_file && !a.quiet && ai + 1 == n_atts {
                    eprintln!(
                        "mtgcat: {label}: not confident (best guess {:?}, score {:.3}{})",
                        att.id().map_or("-", |i| i.name.as_str()),
                        att.score(),
                        att.reject.map_or(String::new(), |r| format!(", {}", r.as_str()))
                    );
                }
                continue;
            }
            if let Some(h) = att.art.as_ref() {
                if h.accepted {
                    pic_sets.insert(h.id.name.clone(), crate::preview::overlay::set_tag(h.set.as_ref()));
                }
            }
            p.stats.confident += 1;
            let id = att.id().unwrap().clone();
            if a.method == Method::Both {
                let slot = if att.method() == "image" { &mut seen.0 } else { &mut seen.1 };
                let first = slot.is_none();
                *slot = Some(id.name.clone());
                if let (Some(pi), Some(tx)) = (&seen.0, &seen.1) {
                    if pi != tx && first {
                        p.stats.disagreements += 1;
                        if !a.quiet {
                            eprintln!("mtgcat: picture and title disagree: picture says {pi:?}, title says {tx:?}");
                        }
                        if let serde_json::Value::Object(m) = serde_json::json!({"event": "disagree", "session": stream.tracker.session, "image": pi, "text": tx, "ts": (now_ts() * 1000.0).round() / 1000.0}) {
                            out.emit_event(m)?;
                        }
                    }
                }
            }
            let ev = stream.observe_read(&id, p.is_strong(&att));
            ov.guess = stream.voter.leader().map(|(n, v)| (n.to_string(), v));
            ov.guess_set = ov.guess.as_ref().map_or(String::new(), |(n, _)| preview_set_tag(p, &pic_sets, n));
            push(&mut ov);
            let Some(ev) = ev else { continue };
            let source = (!live).then_some(label.as_str());
            let accepted = |name: &str| !a.confirm || confirm(name);
            let mut repeat = false;
            match ev {
                StreamEvent::Card { session, id, votes } => {
                    if !accepted(&id.name) {
                        stream.voter.reset();
                        continue;
                    }
                    ov.last_printed = Some(id.name.clone());
                    ov.printed_set = preview_set_tag(p, &pic_sets, &id.name);
                    push(&mut ov);
                    let link = a.link.then(|| link_for(p.catalog, &id, &att));
                    let mut rec = record("card", &id, None, &att, votes, session, source, a.set, link.clone());
                    repeat = suppressed(unique.as_deref_mut(), &rec, None, a.verbose);
                    let print = !repeat && a.price;
                    if let Some(pc) = prices.as_mut().filter(|_| print || show_prices) {
                        pc.submit(price_lookup(&a, &id, &att), PriceMeta { session, name: id.name.clone(), oracle_id: id.oracle_id.clone(), link, source: source.map(str::to_string), print });
                    }
                    if repeat {
                        continue;
                    }
                    p.stats.printed += 1;
                    save_scan(p, &mut rec, None, att.read.as_ref().is_some_and(|r| r.reader == "vlm"));
                    out.emit(&rec)?;
                    note_printed(p, &rec, None);
                }
                StreamEvent::Corrected { session, id, previous, votes } => {
                    if !accepted(&id.name) {
                        stream.voter.reset();
                        continue;
                    }
                    ov.last_printed = Some(id.name.clone());
                    ov.printed_set = preview_set_tag(p, &pic_sets, &id.name);
                    push(&mut ov);
                    let link = a.link.then(|| link_for(p.catalog, &id, &att));
                    let mut rec = record("corrected", &id, Some(&previous), &att, votes, session, source, a.set, link.clone());
                    repeat = suppressed(unique.as_deref_mut(), &rec, Some(&previous), a.verbose);
                    let print = !repeat && a.price;
                    ov.price = None;
                    if let Some(pc) = prices.as_mut().filter(|_| print || show_prices) {
                        pc.submit(price_lookup(&a, &id, &att), PriceMeta { session, name: id.name.clone(), oracle_id: id.oracle_id.clone(), link, source: source.map(str::to_string), print });
                    }
                    if repeat {
                        continue;
                    }
                    p.stats.corrected += 1;
                    save_scan(p, &mut rec, None, att.read.as_ref().is_some_and(|r| r.reader == "vlm"));
                    out.emit(&rec)?;
                    note_printed(p, &rec, Some(&previous));
                }
                _ => {}
            }
            if a.once && !repeat {
                return Ok(0);
            }
        }
        }
    Ok(0)
}

pub fn summary(p: &Pipeline, elapsed: Duration) -> String {
    let s = &p.stats;
    let pics = if s.art_calls > 0 { format!(" | picture matches {} (avg {:.0} ms)", s.art_calls, s.art_ms / s.art_calls as f64) } else { String::new() };
    let pics = if s.settle_calls > 0 { format!("{pics} | set checks {} (settled {}, avg {:.0} ms)", s.settle_calls, s.settled, s.settle_ms / s.settle_calls as f64) } else { pics };
    let pics = if s.hires_stills > 0 { format!("{pics} | hi-res stills {} (settled {}, avg pause {:.1} s)", s.hires_stills, s.hires_settled, s.hires_ms / s.hires_stills as f64 / 1000.0) } else { pics };
    let dis = if s.disagreements > 0 { format!(" | disagreements {}", s.disagreements) } else { String::new() };
    format!(
        "frames {} | with card {} | gated {} | OCR calls {} (avg {} ms) | VLM calls {} (avg {} ms){pics} | confident reads {} | printed {} | corrected {}{dis} | {:.1}s",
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

    fn att_with_print(conf: &'static str) -> (CardIdentity, Attempt) {
        let id = CardIdentity { name: "Strix Serenade".into(), oracle_id: "o".into(), face: None, set: None };
        let print = art::PrintRef { id: "pid".into(), name: "Strix Serenade".into(), set: "mh3".into(), collector_number: "71".into() };
        let set = art::SetInfo { set: "mh3".into(), collector_number: "71".into(), set_exact: conf == "exact", set_confidence: conf, set_candidates: vec![], set_resolved_by: None };
        let hit = ArtHit { id: id.clone(), inliers: 100, runner_up: 5, accepted: true, set: Some(set), print, ms: 1.0 };
        (id, Attempt { orient: Orient::Upright, crop: 0, reject: None, vlm_ok: false, sharpness: 0.0, read: None, matched: None, confident: true, art: Some(hit) })
    }

    #[test]
    fn price_is_for_the_printing_only_when_known_exactly_and_asked_for() {
        use crate::price::Lookup;
        let mut a = <crate::cli::Cli as clap::Parser>::parse_from(["mtgcat"]).run;
        let (id, att) = att_with_print("exact");
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Print("pid".into()), "set matched exactly: that printing, also without --set");
        a.set = true;
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Print("pid".into()));
        let (id, att) = att_with_print("ambiguous");
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Name("Strix Serenade".into()));
        let (id, att) = att_with_print("unknown");
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Name("Strix Serenade".into()));
        let (mut id, att) = att_with_print("exact");
        id.name = "Other".into();
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Name("Other".into()), "picture named another card");
    }

    #[test]
    fn price_for_an_ambiguous_set_only_when_all_candidates_share_one_set() {
        use crate::price::Lookup;
        let a = <crate::cli::Cli as clap::Parser>::parse_from(["mtgcat"]).run;
        let with = |cands: &[&str]| {
            let (id, mut att) = att_with_print("ambiguous");
            let si = att.art.as_mut().unwrap().set.as_mut().unwrap();
            si.set_candidates = cands.iter().map(|c| c.to_string()).collect();
            (id, att)
        };
        // Same set, two collector numbers: the set is matched; the matched printing (mh3 #71) prices it.
        let (id, att) = with(&["mh3 #71", "mh3 #300"]);
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Print("pid".into()));
        // Same set, but the matched printing is not one of the candidates: choose within the set.
        let (id, att) = with(&["mh3 #300", "mh3 #301"]);
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Set { name: "Strix Serenade".into(), set: "mh3".into(), collector_number: Some("71".into()) });
        // Candidates in different sets: the set is not matched, so the spread stays.
        let (id, att) = with(&["mh3 #71", "sld #5"]);
        assert_eq!(price_lookup(&a, &id, &att), Lookup::Name("Strix Serenade".into()));
        assert!(!one_set(&[]));
    }

    #[test]
    fn confidence_rule_needs_all_three() {
        let c = fixture();
        let cfg = Confidence { loose_score: 0.0, ..Confidence::default() };
        let clear = best_matches(&c, "Lightning Bolt");
        assert!(is_confident(90.0, &clear, &cfg));
        assert!(!is_confident(15.0, &clear, &cfg), "low OCR confidence");
        let fuzzy = best_matches(&c, "Lghtnxng Bxlt");
        assert!(!is_confident(90.0, &fuzzy, &cfg), "low score {fuzzy:?}");
        let ambiguous = best_matches(&c, "Lightning");
        assert!(!is_confident(90.0, &ambiguous, &cfg), "small margin {ambiguous:?}");
    }

    #[test]
    fn loose_rule_takes_a_garbled_old_title_only_with_a_wide_lead() {
        let c = fixture();
        let cfg = Confidence::default();
        let garbled = best_matches(&c, "Lightnlng Boit");
        assert!(is_confident(12.0, &garbled, &cfg), "{garbled:?}");
        assert!(!is_confident(2.0, &garbled, &cfg), "noise-level OCR confidence");
        let short = best_matches(&c, "Bolf");
        assert!(!is_confident(12.0, &short, &Confidence { min_score: 2.0, ..cfg }), "too short {short:?}");
        let off = Confidence { loose_score: 0.0, ..cfg };
        assert!(!is_confident(12.0, &garbled, &off));
    }
}
