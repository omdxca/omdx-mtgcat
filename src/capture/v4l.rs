// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! V4L2 camera capture through the `v4l` crate (kernel ioctls + mmap only; no
//! libv4l needed). A background thread keeps only the newest frame so slow
//! OCR never works on stale images.

use super::{Frame, FrameSource, HiresSwitch};
use anyhow::{anyhow, bail, Result};
use crate::preview::{Hub, RawKind};
use image::RgbImage;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use v4l::buffer::Type;
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::{Device, FourCC};

/// Turn a low-level V4L2 error into a message; "busy" gets a hint that names
/// the fix (only one process can stream from a camera).
pub fn explain(dev: &str, what: &str, err: &dyn std::fmt::Display) -> String {
    let e = err.to_string();
    if e.contains("busy") || e.contains("os error 16") {
        format!(
            "camera {dev} is busy: another program (mpv, ffmpeg, a browser, another mtgcat) is already using it, \
             and only one program can read a camera at a time. Close it, or let mtgcat own the camera and watch \
             through it: `mtgcat --preview` then `mpv --profile=low-latency --demuxer-lavf-format=mpjpeg http://127.0.0.1:8090/` \
             (details: `man mtgcat`, section PREVIEW)"
        )
    } else {
        format!("{what} on {dev}: {e}")
    }
}

pub const BY_ID_GLOB_DIR: &str = "/dev/v4l/by-id";

/// Default device: first `*-video-index0` under /dev/v4l/by-id, else /dev/video0.
pub fn default_device() -> String {
    if let Ok(rd) = std::fs::read_dir(BY_ID_GLOB_DIR) {
        let mut v: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p.ends_with("-video-index0"))
            .collect();
        v.sort();
        if let Some(p) = v.into_iter().next() {
            return p;
        }
    }
    "/dev/video0".into()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pix {
    Mjpg,
    Yuyv,
}

struct Shared {
    latest: Mutex<(u64, Option<Vec<u8>>, Option<String>)>,
    cv: Condvar,
}

pub struct CameraSource {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    seen: u64,
    width: u32,
    height: u32,
    pix: Pix,
    start: Instant,
    thread: Option<std::thread::JoinHandle<()>>,
    pub description: String,
    path: String,
    /// The mode asked for (size, --pixel-format) and the preview hub: what `hires_end` goes back to.
    asked: (u32, u32, String),
    hub: Option<Arc<Hub>>,
    /// Largest mode the camera offers (any pixel format), from VIDIOC_ENUM_FRAMESIZES.
    max_mode: Option<(u32, u32, &'static str)>,
    /// Newest camera frame as captured, for the preview to show while a hi-res still is taken.
    last_raw: Option<(RawKind, Vec<u8>)>,
    /// In the hi-res mode: the control values before the switch, and the thread that keeps the
    /// preview showing the last normal frame.
    hires: Option<(Vec<super::controls::CtrlValue>, Freezer)>,
}

/// Keeps pushing one frame to the preview hub (the camera's own frames are not shown while it
/// runs in a mode of another size and field of view).
struct Freezer {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Freezer {
    fn start(hub: Option<Arc<Hub>>, frame: Option<(RawKind, Vec<u8>)>) -> Freezer {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = match (hub, frame) {
            (Some(h), Some((kind, data))) => {
                let st = stop.clone();
                std::thread::Builder::new()
                    .name("preview-hold".into())
                    .spawn(move || {
                        while !st.load(Ordering::Relaxed) {
                            if h.want_raw() {
                                h.push_raw(kind, data.clone());
                            }
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    })
                    .ok()
            }
            _ => None,
        };
        Freezer { stop, thread }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Freezer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The largest frame size among the modes (fourcc, width, height) a camera lists, MJPG before YUYV
/// at the same size (other pixel formats are not read by mtgcat).
pub fn pick_max_mode(modes: &[(String, u32, u32)]) -> Option<(u32, u32, &'static str)> {
    modes
        .iter()
        .filter_map(|(f, w, h)| match f.as_str() {
            "MJPG" => Some((*w, *h, "mjpg")),
            "YUYV" => Some((*w, *h, "yuyv")),
            _ => None,
        })
        .max_by_key(|(w, h, f)| ((*w as u64) * (*h as u64), *f == "mjpg"))
}

/// Every (fourcc, width, height) the device lists; a stepwise range counts with its largest size.
fn list_modes(dev: &Device) -> Vec<(String, u32, u32)> {
    let mut out = Vec::new();
    for f in dev.enum_formats().unwrap_or_default() {
        let name = f.fourcc.str().unwrap_or("").to_string();
        for fs in dev.enum_framesizes(f.fourcc).unwrap_or_default() {
            match fs.size {
                v4l::framesize::FrameSizeEnum::Discrete(d) => out.push((name.clone(), d.width, d.height)),
                v4l::framesize::FrameSizeEnum::Stepwise(s) => out.push((name.clone(), s.max_width, s.max_height)),
            }
        }
    }
    out
}

/// How long frames are not used after switching to the hi-res mode: the C920 needs about this long
/// for exposure to settle and the lens to get back to its position after a stream restart.
pub const HIRES_SETTLE: Duration = Duration::from_millis(700);

pub fn yuyv_to_rgb(buf: &[u8], w: u32, h: u32) -> Option<RgbImage> {
    if buf.len() < (w * h * 2) as usize {
        return None;
    }
    let mut out = RgbImage::new(w, h);
    let px = out.as_mut();
    for i in 0..(w * h / 2) as usize {
        let (y0, u, y1, v) = (buf[i * 4] as f32, buf[i * 4 + 1] as f32 - 128.0, buf[i * 4 + 2] as f32, buf[i * 4 + 3] as f32 - 128.0);
        for (k, y) in [y0, y1].into_iter().enumerate() {
            let o = (i * 2 + k) * 3;
            px[o] = (y + 1.402 * v).clamp(0.0, 255.0) as u8;
            px[o + 1] = (y - 0.344 * u - 0.714 * v).clamp(0.0, 255.0) as u8;
            px[o + 2] = (y + 1.772 * u).clamp(0.0, 255.0) as u8;
        }
    }
    Some(out)
}

impl CameraSource {
    pub fn open(path: &str, width: u32, height: u32, format: &str, hub: Option<Arc<Hub>>) -> Result<Self> {
        if !Path::new(path).exists() {
            bail!("camera {path} not found (is it plugged in? `ls /dev/video*`, `lsusb`)");
        }
        let dev = Device::with_path(path).map_err(|e| anyhow!(explain(path, "cannot open (permission? check `getfacl` or the video group)", &e)))?;
        let caps = dev.query_caps().map_err(|e| anyhow!(explain(path, "query capabilities", &e)))?;
        let want = match format {
            "yuyv" => vec![Pix::Yuyv],
            "mjpg" => vec![Pix::Mjpg],
            _ => vec![Pix::Mjpg, Pix::Yuyv],
        };
        let mut chosen = None;
        for p in want {
            let mut fmt = dev.format()?;
            fmt.width = width;
            fmt.height = height;
            fmt.fourcc = FourCC::new(if p == Pix::Mjpg { b"MJPG" } else { b"YUYV" });
            let got = dev.set_format(&fmt).map_err(|e| anyhow!(explain(path, "set format", &e)))?;
            let ok = got.fourcc == fmt.fourcc;
            if ok {
                chosen = Some((p, got));
                break;
            }
        }
        let (pix, fmt) = chosen.ok_or_else(|| anyhow!("{path} supports neither MJPG nor YUYV"))?;
        let max_mode = pick_max_mode(&list_modes(&dev));
        let _ = dev.set_params(&v4l::video::capture::Parameters::with_fps(30));
        let description = format!("{} ({}) {}x{} {:?}", caps.card, path, fmt.width, fmt.height, pix);
        let shared = Arc::new(Shared { latest: Mutex::new((0, None, None)), cv: Condvar::new() });
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st) = (shared.clone(), stop.clone());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let dev_path = path.to_string();
        let (rw, rh) = (fmt.width, fmt.height);
        let kind = if pix == Pix::Mjpg { RawKind::Mjpg } else { RawKind::Yuyv(rw, rh) };
        let hub_keep = hub.clone();
        let thread = std::thread::Builder::new().name("capture".into()).spawn(move || {
            let mut stream = match Stream::with_buffers(&dev, Type::VideoCapture, 4) {
                Ok(s) => s,
                Err(e) => {
                    let msg = explain(&dev_path, "start stream", &e);
                    let _ = ready_tx.send(Err(msg.clone()));
                    let mut g = sh.latest.lock().unwrap();
                    g.2 = Some(msg);
                    sh.cv.notify_all();
                    return;
                }
            };
            let mut announced = false;
            while !st.load(Ordering::Relaxed) {
                match stream.next() {
                    Ok((buf, meta)) => {
                        let n = (meta.bytesused as usize).min(buf.len());
                        let n = if n == 0 { buf.len() } else { n };
                        if let Some(h) = &hub {
                            if h.want_raw() {
                                h.push_raw(kind, buf[..n].to_vec());
                            }
                        }
                        if !announced {
                            announced = true;
                            let _ = ready_tx.send(Ok(()));
                        }
                        let mut g = sh.latest.lock().unwrap();
                        g.0 += 1;
                        g.1 = Some(buf[..n].to_vec());
                        sh.cv.notify_all();
                    }
                    Err(e) => {
                        let msg = explain(&dev_path, "capture", &e);
                        let _ = ready_tx.send(Err(msg.clone()));
                        let mut g = sh.latest.lock().unwrap();
                        g.2 = Some(msg);
                        sh.cv.notify_all();
                        return;
                    }
                }
            }
        })?;
        match ready_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(())) => {}
            Ok(Err(msg)) => {
                stop.store(true, Ordering::Relaxed);
                let _ = thread.join();
                bail!("{msg}");
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                bail!("camera {path} produced no frame within 8 s");
            }
        }
        Ok(CameraSource {
            shared,
            stop,
            seen: 0,
            width: fmt.width,
            height: fmt.height,
            pix,
            start: Instant::now(),
            thread: Some(thread),
            description,
            path: path.to_string(),
            asked: (width, height, format.to_string()),
            hub: hub_keep,
            max_mode,
            last_raw: None,
            hires: None,
        })
    }

    fn stop_stream(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Stop the stream and start it again in another mode, keeping the clock, path and settings.
    /// A few tries: the device can be briefly busy right after the old stream closed.
    fn restart(&mut self, w: u32, h: u32, format: &str, hub: Option<Arc<Hub>>) -> Result<()> {
        self.stop_stream();
        let mut last = None;
        for i in 0..4u64 {
            match CameraSource::open(&self.path, w, h, format, hub.clone()) {
                Ok(mut n) => {
                    std::mem::swap(&mut self.shared, &mut n.shared);
                    std::mem::swap(&mut self.stop, &mut n.stop);
                    std::mem::swap(&mut self.thread, &mut n.thread);
                    self.width = n.width;
                    self.height = n.height;
                    self.pix = n.pix;
                    self.seen = 0;
                    return Ok(());
                }
                Err(e) => {
                    last = Some(e);
                    std::thread::sleep(Duration::from_millis(250 * (i + 1)));
                }
            }
        }
        Err(last.unwrap())
    }

    /// Put back the control values in `before` that the restart changed.
    fn put_back(&self, before: &[super::controls::CtrlValue]) -> Vec<String> {
        let Ok(cam) = super::controls::Cam::open(&self.path) else { return vec!["camera controls: cannot open them to put them back".into()] };
        let name = |id: u32| cam.descriptions().iter().find(|d| d.id == id).map_or(format!("{id:#x}"), |d| d.name.to_lowercase().replace(' ', "_").replace(',', ""));
        cam.restore_changed(before).into_iter().map(|(id, from, to)| format!("{} {from} -> {to}", name(id))).collect()
    }

    fn decode(&self, buf: &[u8]) -> Result<RgbImage> {
        match self.pix {
            Pix::Mjpg => Ok(image::load_from_memory_with_format(buf, image::ImageFormat::Jpeg)?.to_rgb8()),
            Pix::Yuyv => yuyv_to_rgb(buf, self.width, self.height).ok_or_else(|| anyhow!("short YUYV frame")),
        }
    }
}

impl FrameSource for CameraSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        loop {
            let buf = {
                let mut g = self.shared.latest.lock().unwrap();
                while g.0 == self.seen && g.2.is_none() {
                    let (ng, to) = self.shared.cv.wait_timeout(g, Duration::from_secs(5)).unwrap();
                    g = ng;
                    if to.timed_out() && g.0 == self.seen {
                        bail!("camera sent no frame for 5 s");
                    }
                }
                if let Some(e) = &g.2 {
                    bail!("{e}");
                }
                self.seen = g.0;
                g.1.take()
            };
            let Some(buf) = buf else { continue };
            match self.decode(&buf) {
                Ok(img) => {
                    if self.hub.is_some() && self.hires.is_none() {
                        let kind = if self.pix == Pix::Mjpg { RawKind::Mjpg } else { RawKind::Yuyv(self.width, self.height) };
                        self.last_raw = Some((kind, buf));
                    }
                    return Ok(Some(Frame { img, t: self.start.elapsed().as_secs_f64(), label: "camera".into() }));
                }
                Err(e) => eprintln!("mtgcat: skipping bad frame: {e}"),
            }
        }
    }

    fn hires_mode(&self) -> Option<(u32, u32)> {
        let (w, h, _) = self.max_mode?;
        ((w as u64) * (h as u64) > (self.width as u64) * (self.height as u64) && self.hires.is_none()).then_some((w, h))
    }

    /// Stop the stream and start it in the largest mode (no preview frames from it: the preview
    /// keeps showing the last normal frame), then put back the controls the restart changed (this
    /// camera turns autofocus off and moves the lens to its far end when a stream starts). On
    /// failure the normal mode is started again.
    fn hires_begin(&mut self) -> Result<Option<HiresSwitch>> {
        if self.hires_mode().is_none() {
            return Ok(None);
        }
        let (w, h, f) = self.max_mode.unwrap();
        let t0 = Instant::now();
        let before = super::controls::Cam::open(&self.path).map(|c| c.snapshot()).unwrap_or_default();
        let freezer = Freezer::start(self.hub.clone(), self.last_raw.clone());
        if let Err(e) = self.restart(w, h, f, None) {
            let (aw, ah, af) = self.asked.clone();
            self.restart(aw, ah, &af, self.hub.clone())?;
            drop(freezer);
            self.put_back(&before);
            return Err(e.context(format!("hi-res mode {w}x{h} {f}")));
        }
        let notes = self.put_back(&before);
        self.hires = Some((before, freezer));
        Ok(Some(HiresSwitch { width: self.width, height: self.height, settle: HIRES_SETTLE, switch: t0.elapsed(), notes }))
    }

    fn hires_end(&mut self) -> Result<HiresSwitch> {
        let Some((before, mut freezer)) = self.hires.take() else { return Ok(HiresSwitch::default()) };
        let t0 = Instant::now();
        let (aw, ah, af) = self.asked.clone();
        let r = self.restart(aw, ah, &af, self.hub.clone());
        freezer.stop();
        r?;
        let notes = self.put_back(&before);
        Ok(HiresSwitch { width: self.width, height: self.height, settle: Duration::ZERO, switch: t0.elapsed(), notes })
    }
}

impl Drop for CameraSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// List /dev/video* nodes that can capture video.
pub fn list_devices() -> Vec<String> {
    let mut out = Vec::new();
    let mut nodes: Vec<String> = std::fs::read_dir("/dev")
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path().to_string_lossy().into_owned()).filter(|p| p.starts_with("/dev/video")).collect())
        .unwrap_or_default();
    nodes.sort();
    for n in nodes {
        match Device::with_path(&n).and_then(|d| d.query_caps()) {
            Ok(c) if c.capabilities.contains(v4l::capability::Flags::VIDEO_CAPTURE) => {
                out.push(format!("{n}\t{}\t{}", c.card, c.bus));
            }
            Ok(_) => {}
            Err(e) => out.push(format!("{n}\t(cannot open: {e})")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
        v.iter().map(|(f, w, h)| (f.to_string(), *w, *h)).collect()
    }

    #[test]
    fn largest_mode_is_found_not_assumed() {
        // what the C920 lists: YUYV up to 2304x1536, MJPG up to 1920x1080
        let c920 = m(&[("YUYV", 640, 480), ("YUYV", 1920, 1080), ("YUYV", 2304, 1296), ("YUYV", 2304, 1536), ("MJPG", 640, 480), ("MJPG", 1920, 1080), ("H264", 4096, 2160)]);
        assert_eq!(pick_max_mode(&c920), Some((2304, 1536, "yuyv")), "formats mtgcat cannot read are skipped");
        assert_eq!(pick_max_mode(&m(&[("YUYV", 1280, 720), ("MJPG", 1280, 720)])), Some((1280, 720, "mjpg")), "same size: MJPG (faster)");
        assert_eq!(pick_max_mode(&m(&[("H264", 1920, 1080)])), None);
        assert_eq!(pick_max_mode(&[]), None);
    }
}
