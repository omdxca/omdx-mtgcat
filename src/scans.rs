// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Saved scan images: a JPEG of each printed card, so scans can be revisited later.
//!
//! On by default; `--no-save-scans` turns it off, `--save-scans DIR` picks the folder. The default
//! folder is `$XDG_DATA_HOME/mtgcat/scans/<run start, local time YYYY-MM-DD_HHMMSS>/`, one per run
//! (created with the first saved image). Files are named
//! `<seq>-<track or session>-<slug of the name>[-<set>-<collector number>].jpg`: `seq` counts the
//! saved images of this run from 1, the middle number is the card's `track` with --max-card-count K>=2
//! and its `session` otherwise, and set and collector number are added when the event has them
//! (--set). A correction gets its own new file under the corrected name; earlier files are kept, so
//! the `image` path of an earlier event stays valid. With --unique only printed cards are saved.
//!
//! The image is the perspective-corrected card, turned upright (the orientation the read used), at
//! the size the card has in the frame (never upscaled past the 630x880 working image). It comes
//! from the frame the naming read used (the frame sent to the vision model when its late answer
//! printed the card); when that frame is not known, the sharpest frame of the card's session.
//!
//! The recognition loop only keeps references (Arc) to frames; the perspective correction, JPEG
//! encoding and file write run on a background thread fed by a bounded queue. When the queue is
//! full the image is dropped with a warning (and the event gets no `image` field).

use crate::vision::warp::{self, Orient};
use crate::vision::Quad;
use image::codecs::jpeg::JpegEncoder;
use image::RgbImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;

/// JPEG quality of the saved images.
pub const JPEG_QUALITY: u8 = 90;
/// Images waiting for the writer thread.
pub const QUEUE: usize = 16;

/// A card in one frame: the frame and the card's outline in it.
#[derive(Clone)]
pub struct Shot {
    pub frame: Arc<RgbImage>,
    pub quad: Quad,
    /// Sharpness of the warped card (variance of the Laplacian, as the quality gate).
    pub sharp: f32,
}

/// One card session's candidate images.
#[derive(Default)]
struct SessionShots {
    /// Sharpest frame of the session.
    best: Option<Shot>,
    /// Frame of the latest title/picture read.
    read: Option<Shot>,
    /// Frame sent to the vision model (its answer comes back later).
    vlm: Option<Shot>,
}

/// Images of the card sessions, to pick the one saved for a printed card.
#[derive(Default)]
pub struct Shots {
    sessions: HashMap<u64, SessionShots>,
    /// The current frame, shared by all cards seen in it (cloned once per frame at most).
    frame: Option<Arc<RgbImage>>,
}

impl Shots {
    /// Start a new frame.
    pub fn new_frame(&mut self) {
        self.frame = None;
    }

    fn frame_of(&mut self, img: &RgbImage) -> Arc<RgbImage> {
        self.frame.get_or_insert_with(|| Arc::new(img.clone())).clone()
    }

    fn shot(&mut self, img: &RgbImage, quad: &Quad, card: &RgbImage) -> Shot {
        Shot { frame: self.frame_of(img), quad: *quad, sharp: crate::vision::quality::measure(card).sharpness }
    }

    /// A card was found in this frame: keep it when it is the sharpest of its session.
    pub fn seen(&mut self, session: u64, img: &RgbImage, quad: &Quad, card: &RgbImage) {
        let sharp = crate::vision::quality::measure(card).sharpness;
        let better = self.sessions.get(&session).and_then(|s| s.best.as_ref()).is_none_or(|b| sharp > b.sharp);
        if better {
            let s = self.shot(img, quad, card);
            self.sessions.entry(session).or_default().best = Some(s);
        }
    }

    /// The title or picture of this card was read from this frame.
    pub fn read(&mut self, session: u64, img: &RgbImage, quad: &Quad, card: &RgbImage) {
        let s = self.shot(img, quad, card);
        self.sessions.entry(session).or_default().read = Some(s);
    }

    /// This frame's card was sent to the vision model.
    pub fn vlm_sent(&mut self, session: u64, img: &RgbImage, quad: &Quad, card: &RgbImage) {
        let s = self.shot(img, quad, card);
        self.sessions.entry(session).or_default().vlm = Some(s);
    }

    /// The card session ended: forget its images.
    pub fn forget(&mut self, session: u64) {
        self.sessions.remove(&session);
    }

    /// Forget every session but `session` (single-card mode: a new card or the card left).
    pub fn keep_only(&mut self, session: u64) {
        self.sessions.retain(|k, _| *k == session);
    }

    /// The image for a printed card: the frame of the naming read (`vlm`: the vision model's
    /// answer), else the sharpest of the session.
    pub fn pick(&self, session: u64, vlm: bool) -> Option<Shot> {
        let s = self.sessions.get(&session)?;
        let named = if vlm { s.vlm.as_ref().or(s.read.as_ref()) } else { s.read.as_ref() };
        named.or(s.best.as_ref()).cloned()
    }
}

/// `<seq>-<track or session>-<name>[-<set>-<collector>].jpg`
pub fn file_name(seq: u64, track_or_session: u64, name: &str, set: Option<(&str, &str)>) -> String {
    let mut slug = crate::link::slug(name);
    if slug.is_empty() {
        slug = "card".into();
    }
    let mut s = format!("{seq:03}-{track_or_session}-{slug}");
    if let Some((set, no)) = set {
        let (set, no) = (crate::link::slug(set), crate::link::slug(no));
        if !set.is_empty() {
            s.push('-');
            s.push_str(&set);
        }
        if !no.is_empty() {
            s.push('-');
            s.push_str(&no);
        }
    }
    s.push_str(".jpg");
    s
}

/// `YYYY-MM-DD_HHMMSS` in local time, now.
pub fn local_stamp() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// Default folder of this run: `<data dir>/scans/<run start>/`.
pub fn default_run_dir(stamp: &str) -> PathBuf {
    crate::catalog::index::default_data_dir().join("scans").join(stamp)
}

/// 1 + the highest `<seq>-` prefix of the .jpg files in `dir` (1 when there are none).
fn next_seq(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 1 };
    let max = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let (num, _) = n.split_once('-')?;
            if !n.ends_with(".jpg") {
                return None;
            }
            num.parse::<u64>().ok()
        })
        .max();
    max.map_or(1, |m| m + 1)
}

struct Job {
    path: PathBuf,
    shot: Shot,
    orient: Orient,
}

/// Size of the card in the frame, in pixels (average of opposite edges), within the working
/// 630x880 image and at least 63x88.
pub fn native_size(q: &Quad) -> (u32, u32) {
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let w = (d(q[0], q[1]) + d(q[3], q[2])) / 2.0;
    let h = (d(q[0], q[3]) + d(q[1], q[2])) / 2.0;
    let w = if w.is_finite() { w.round() as u32 } else { warp::CARD_W };
    let h = if h.is_finite() { h.round() as u32 } else { warp::CARD_H };
    (w.clamp(63, warp::CARD_W), h.clamp(88, warp::CARD_H))
}

/// The saved image: perspective-corrected, upright, at the card's size in the frame.
pub fn render(shot: &Shot, orient: Orient) -> Option<RgbImage> {
    let (w, h) = native_size(&shot.quad);
    let flat = warp::warp_card_sized(&shot.frame, &shot.quad, w, h)?;
    Some(orient.apply(&flat))
}

fn write_jpeg(path: &Path, img: &RgbImage) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("jpg.part");
    {
        let f = std::fs::File::create(&tmp)?;
        let mut w = std::io::BufWriter::new(f);
        JpegEncoder::new_with_quality(&mut w, JPEG_QUALITY).encode_image(img).map_err(std::io::Error::other)?;
        use std::io::Write;
        w.flush()?;
    }
    std::fs::rename(&tmp, path)
}

/// Saves the images on a background thread.
pub struct ScanSaver {
    dir: PathBuf,
    tx: Option<SyncSender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
    seq: u64,
    dropped: u64,
}

impl ScanSaver {
    /// `dir`: this run's folder (not created until the first image is written).
    pub fn new(dir: PathBuf) -> Self {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let (tx, rx) = sync_channel::<Job>(QUEUE);
        let thread = std::thread::Builder::new().name("scan-writer".into()).spawn(move || writer(rx)).ok();
        if thread.is_none() {
            eprintln!("mtgcat: warning: cannot start the scan image writer; no scan images are saved");
        }
        // A folder reused by a later run (`--save-scans DIR`): continue after its highest number,
        // so earlier images are not overwritten.
        let seq = next_seq(&dir) - 1;
        ScanSaver { dir, tx: thread.as_ref().map(|_| tx), thread, seq, dropped: 0 }
    }

    /// Queue one image. Returns its absolute path when it was queued.
    pub fn save(&mut self, shot: Shot, orient: Orient, track_or_session: u64, name: &str, set: Option<(&str, &str)>) -> Option<PathBuf> {
        let tx = self.tx.as_ref()?;
        let seq = self.seq + 1;
        let path = self.dir.join(file_name(seq, track_or_session, name, set));
        match tx.try_send(Job { path: path.clone(), shot, orient }) {
            Ok(()) => {
                self.seq = seq;
                Some(path)
            }
            Err(TrySendError::Full(_)) => {
                self.dropped += 1;
                eprintln!("mtgcat: warning: scan image writer is behind; image for {name} not saved ({} dropped)", self.dropped);
                None
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("mtgcat: warning: scan image writer stopped; image for {name} not saved");
                self.tx = None;
                None
            }
        }
    }

    /// Write the queued images and stop the writer thread.
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for ScanSaver {
    fn drop(&mut self) {
        self.finish();
    }
}

fn writer(rx: Receiver<Job>) {
    // Below the recognition thread, which is itself below the preview threads.
    crate::sched::lower_current_thread(crate::sched::RECOGNITION_NICE + 2);
    let mut told_dir = false;
    while let Ok(job) = rx.recv() {
        let Some(img) = render(&job.shot, job.orient) else {
            eprintln!("mtgcat: warning: cannot cut out the card for {}", job.path.display());
            continue;
        };
        match write_jpeg(&job.path, &img) {
            Ok(()) => {
                if !told_dir {
                    told_dir = true;
                    if let Some(d) = job.path.parent() {
                        eprintln!("mtgcat: scan images: {}", d.display());
                    }
                }
            }
            Err(e) => eprintln!("mtgcat: warning: cannot save scan image {}: {e}", job.path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(w: f32, h: f32) -> Quad {
        [(100.0, 50.0), (100.0 + w, 50.0), (100.0 + w, 50.0 + h), (100.0, 50.0 + h)]
    }

    fn frame() -> RgbImage {
        RgbImage::from_fn(1920, 1080, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]))
    }

    #[test]
    fn file_names_are_slugged() {
        assert_eq!(file_name(1, 3, "Fire // Ice", None), "001-3-fire-ice.jpg");
        assert_eq!(file_name(12, 2, "Lim-Dûl's Vault", Some(("mh3", "71"))), "012-2-lim-duls-vault-mh3-71.jpg");
        assert_eq!(file_name(7, 1, "???", None), "007-1-card.jpg");
        assert_eq!(file_name(1000, 1, "Ach! Hans, Run!", Some(("unh", "★5"))), "1000-1-ach-hans-run-unh-5.jpg");
    }

    #[test]
    fn stamp_has_the_folder_format() {
        let s = local_stamp();
        assert_eq!(s.len(), 17, "{s}");
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[10..11], "_");
        assert!(s.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || i == 10 || c.is_ascii_digit()), "{s}");
        assert!(default_run_dir(&s).ends_with(format!("mtgcat/scans/{s}")));
    }

    #[test]
    fn native_size_is_the_card_in_the_frame_and_never_upscaled() {
        assert_eq!(native_size(&quad(400.0, 560.0)), (400, 560));
        assert_eq!(native_size(&quad(1000.0, 1400.0)), (630, 880));
        assert_eq!(native_size(&quad(10.0, 10.0)), (63, 88));
    }

    #[test]
    fn pick_prefers_the_naming_read_then_the_sharpest() {
        let f = frame();
        let card = RgbImage::new(630, 880);
        let mut shots = Shots::default();
        assert!(shots.pick(1, false).is_none());
        shots.seen(1, &f, &quad(400.0, 560.0), &card);
        assert!(shots.pick(1, false).is_some(), "sharpest as fallback");
        shots.read(1, &f, &quad(300.0, 420.0), &card);
        assert_eq!(shots.pick(1, false).unwrap().quad[1].0, 400.0);
        shots.vlm_sent(1, &f, &quad(200.0, 280.0), &card);
        assert_eq!(shots.pick(1, true).unwrap().quad[1].0, 300.0);
        shots.forget(1);
        assert!(shots.pick(1, false).is_none());
    }

    #[test]
    fn writer_saves_upright_jpegs_and_creates_the_folder() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("run").join("scans");
        let mut w = ScanSaver::new(dir.clone());
        assert!(!dir.exists(), "folder only with the first image");
        // a card that is upside down in the frame: dark title band at the bottom
        let mut f = RgbImage::from_pixel(800, 600, image::Rgb([200, 200, 200]));
        for y in 400..460 {
            for x in 200..500 {
                f.put_pixel(x, y, image::Rgb([10, 10, 10]));
            }
        }
        let q: Quad = [(200.0, 100.0), (500.0, 100.0), (500.0, 520.0), (200.0, 520.0)];
        let shot = Shot { frame: Arc::new(f), quad: q, sharp: 1.0 };
        let p = w.save(shot, Orient::Rot180, 4, "Font of Agonies", None).unwrap();
        assert!(p.is_absolute());
        assert!(p.ends_with("001-4-font-of-agonies.jpg"));
        w.finish();
        assert!(dir.is_dir());
        let img = image::open(&p).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (300, 420));
        // rot180 moved the dark band to the top
        // the band was 60-120 px above the card's bottom edge in the frame
        let top = img.get_pixel(150, 90).0[0];
        let bottom = img.get_pixel(150, 330).0[0];
        assert!(top < 60 && bottom > 150, "top {top} bottom {bottom}");
    }

    #[test]
    fn a_full_queue_drops_the_image_instead_of_blocking() {
        // A writer that never takes jobs: the queue fills up, later saves return None.
        let d = tempfile::tempdir().unwrap();
        let (tx, rx) = sync_channel::<Job>(2);
        let mut w = ScanSaver { dir: d.path().to_path_buf(), tx: Some(tx), thread: None, seq: 0, dropped: 0 };
        let shot = Shot { frame: Arc::new(frame()), quad: quad(400.0, 560.0), sharp: 1.0 };
        assert!(w.save(shot.clone(), Orient::Upright, 1, "A", None).is_some());
        assert!(w.save(shot.clone(), Orient::Upright, 1, "B", None).is_some());
        assert!(w.save(shot.clone(), Orient::Upright, 1, "C", None).is_none());
        assert_eq!(w.dropped, 1);
        assert_eq!(w.seq, 2, "dropped images do not use up a sequence number");
        drop(rx);
        assert!(w.save(shot, Orient::Upright, 1, "D", None).is_none());
    }
}
