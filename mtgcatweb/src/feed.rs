// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! The frame path: the phone's JPEGs land in a [`Hub`] (latest frame wins),
//! and a writer thread feeds a [`FrameSink`] (ffmpeg into /dev/video10) at a
//! steady rate. When the phone stalls, the last frame is repeated; after
//! `idle` without frames a placeholder is sent instead, so the v4l2loopback
//! device always has a producer and readers like mtgcat never see a gap. A
//! sink that dies (ffmpeg exits, device busy) is restarted after `retry`.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::jpeg::{self, JpegError};

/// One frame from the phone.
#[derive(Clone)]
pub struct Frame {
    pub jpeg: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub at: Instant,
}

#[derive(Default)]
struct HubState {
    latest: Option<Frame>,
    seq: u64,
    frames_in: u64,
    bytes_in: u64,
    rejected: u64,
    last_reject: Option<String>,
    recent: VecDeque<Instant>,
    clients: usize,
    frames_out: u64,
    repeats_out: u64,
    placeholder_out: u64,
    sink_state: String,
    sink_starts: u64,
    sink_errors: u64,
    last_sink_error: Option<String>,
}

/// Shared between the web handlers and the writer thread.
pub struct Hub {
    st: Mutex<HubState>,
    started: Instant,
}

/// What /api/status reports.
#[derive(Serialize, Debug, Clone)]
pub struct Status {
    pub clients: usize,
    pub frames_in: u64,
    pub bytes_in: u64,
    pub fps_in: f64,
    pub rejected: u64,
    pub last_reject: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub last_frame_age_ms: Option<u64>,
    pub frames_out: u64,
    pub repeats_out: u64,
    pub placeholder_out: u64,
    pub sink: String,
    pub sink_starts: u64,
    pub sink_errors: u64,
    pub last_sink_error: Option<String>,
    pub uptime_s: u64,
}

const FPS_WINDOW: Duration = Duration::from_secs(2);

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Hub {
            st: Mutex::new(HubState {
                sink_state: "waiting for the first frame".into(),
                ..Default::default()
            }),
            started: Instant::now(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Validate and store a frame; returns (seq, width, height).
    pub fn push(&self, data: Vec<u8>) -> Result<(u64, u32, u32), JpegError> {
        self.push_at(data, Instant::now())
    }

    pub fn push_at(&self, data: Vec<u8>, now: Instant) -> Result<(u64, u32, u32), JpegError> {
        let dims = jpeg::dimensions(&data);
        let mut st = self.lock();
        let (w, h) = match dims {
            Ok(d) => d,
            Err(e) => {
                st.rejected += 1;
                st.last_reject = Some(e.to_string());
                return Err(e);
            }
        };
        st.seq += 1;
        st.frames_in += 1;
        st.bytes_in += data.len() as u64;
        st.recent.push_back(now);
        while st
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) > FPS_WINDOW)
        {
            st.recent.pop_front();
        }
        let seq = st.seq;
        st.latest = Some(Frame {
            jpeg: Arc::new(data),
            width: w,
            height: h,
            seq,
            at: now,
        });
        Ok((seq, w, h))
    }

    pub fn client_connected(&self) {
        self.lock().clients += 1;
    }

    pub fn client_disconnected(&self) {
        let mut st = self.lock();
        st.clients = st.clients.saturating_sub(1);
    }

    /// The latest frame if it is younger than `idle`.
    pub fn fresh(&self, idle: Duration, now: Instant) -> Option<Frame> {
        let st = self.lock();
        st.latest
            .as_ref()
            .filter(|f| now.saturating_duration_since(f.at) < idle)
            .cloned()
    }

    pub fn has_frame(&self) -> bool {
        self.lock().latest.is_some()
    }

    fn set_sink(&self, state: impl Into<String>, error: Option<String>) {
        let mut st = self.lock();
        st.sink_state = state.into();
        if let Some(e) = error {
            st.sink_errors += 1;
            st.last_sink_error = Some(e);
        }
    }

    pub fn status(&self) -> Status {
        self.status_at(Instant::now())
    }

    pub fn status_at(&self, now: Instant) -> Status {
        let st = self.lock();
        let n = st
            .recent
            .iter()
            .filter(|t| now.saturating_duration_since(**t) <= FPS_WINDOW)
            .count();
        // fps over the span actually covered, so a fresh stream isn't under-reported.
        let fps_in = match (st.recent.front(), n) {
            (Some(first), n) if n >= 2 => {
                let span = now
                    .saturating_duration_since(*first)
                    .as_secs_f64()
                    .max(0.001);
                ((n - 1) as f64 / span * 10.0).round() / 10.0
            }
            _ => 0.0,
        };
        Status {
            clients: st.clients,
            frames_in: st.frames_in,
            bytes_in: st.bytes_in,
            fps_in,
            rejected: st.rejected,
            last_reject: st.last_reject.clone(),
            width: st.latest.as_ref().map(|f| f.width),
            height: st.latest.as_ref().map(|f| f.height),
            last_frame_age_ms: st
                .latest
                .as_ref()
                .map(|f| now.saturating_duration_since(f.at).as_millis() as u64),
            frames_out: st.frames_out,
            repeats_out: st.repeats_out,
            placeholder_out: st.placeholder_out,
            sink: st.sink_state.clone(),
            sink_starts: st.sink_starts,
            sink_errors: st.sink_errors,
            last_sink_error: st.last_sink_error.clone(),
            uptime_s: self.started.elapsed().as_secs(),
        }
    }
}

/// Where frames go.
pub trait FrameSink: Send {
    fn write_frame(&mut self, jpeg: &[u8]) -> io::Result<()>;
}

pub type SinkFactory = Box<dyn FnMut() -> io::Result<Box<dyn FrameSink>> + Send>;

/// Writer thread settings.
#[derive(Clone)]
pub struct WriterConfig {
    /// Output rate into the device.
    pub fps: f64,
    /// Repeat the last frame for this long, then send the placeholder.
    pub idle: Duration,
    /// Wait between sink restarts.
    pub retry: Duration,
    /// Only open the device once the first phone frame arrives.
    pub lazy: bool,
    pub placeholder: Arc<Vec<u8>>,
}

/// Run until `stop` is set. Never panics on sink errors.
pub fn run_writer(
    hub: Arc<Hub>,
    cfg: WriterConfig,
    mut factory: SinkFactory,
    stop: Arc<AtomicBool>,
) {
    let tick = Duration::from_secs_f64(1.0 / cfg.fps.clamp(0.5, 120.0));
    let mut sink: Option<Box<dyn FrameSink>> = None;
    let mut retry_at = Instant::now();
    let mut last_seq = 0u64;
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now < next {
            std::thread::sleep((next - now).min(Duration::from_millis(50)));
            continue;
        }
        next += tick;
        if next < now {
            next = now + tick; // fell behind (slow sink): don't burst
        }
        if sink.is_none() {
            if cfg.lazy && !hub.has_frame() {
                continue;
            }
            if now < retry_at {
                continue;
            }
            match factory() {
                Ok(s) => {
                    hub.lock().sink_starts += 1;
                    hub.set_sink("running", None);
                    sink = Some(s);
                }
                Err(e) => {
                    hub.set_sink(
                        format!("retrying in {}s", cfg.retry.as_secs()),
                        Some(e.to_string()),
                    );
                    retry_at = now + cfg.retry;
                    continue;
                }
            }
        }
        let frame = hub.fresh(cfg.idle, now);
        let (data, kind) = match &frame {
            Some(f) if f.seq != last_seq => (f.jpeg.clone(), 0),
            Some(f) => (f.jpeg.clone(), 1),
            None => (cfg.placeholder.clone(), 2),
        };
        let s = sink.as_mut().expect("sink is set");
        match s.write_frame(&data) {
            Ok(()) => {
                let mut st = hub.lock();
                st.frames_out += 1;
                match kind {
                    1 => st.repeats_out += 1,
                    2 => st.placeholder_out += 1,
                    _ => {}
                }
                if let Some(f) = &frame {
                    last_seq = f.seq;
                }
            }
            Err(e) => {
                sink = None;
                hub.set_sink(
                    format!("retrying in {}s", cfg.retry.as_secs()),
                    Some(e.to_string()),
                );
                retry_at = now + cfg.retry;
            }
        }
    }
    drop(sink);
    hub.set_sink("stopped", None);
}

/// `ffmpeg -f rawvideo ... -f v4l2 DEVICE`. The input is always raw RGB24 at
/// exactly `width`x`height`: mtgcatweb decodes, scales and pads every JPEG
/// itself (see [`fit_rgb`]), so ffmpeg never sees a frame size change.
pub struct FfmpegSink {
    child: Child,
    stdin: Option<ChildStdin>,
    width: u32,
    height: u32,
    /// Last JPEG written (pointer and length) and its converted frame, so
    /// repeated frames and the placeholder are not decoded again.
    last_key: Option<(usize, usize)>,
    rgb: Vec<u8>,
    have_frame: bool,
    decode_errors: u64,
}

/// The ffmpeg arguments (without the program name).
pub fn ffmpeg_args(device: &Path, width: u32, height: u32) -> Vec<String> {
    let size = format!("{width}x{height}");
    // -use_wallclock_as_timestamps: without it every frame from the pipe has
    // pts 0, and v4l2 readers (ffmpeg, mtgcat) stall after the first frame.
    [
        "-hide_banner",
        "-loglevel",
        "error",
        "-probesize",
        "32768",
        "-analyzeduration",
        "0",
        "-fflags",
        "nobuffer",
        "-use_wallclock_as_timestamps",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        &size,
        "-i",
        "pipe:0",
        "-pix_fmt",
        "yuyv422",
        "-f",
        "v4l2",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain(std::iter::once(device.display().to_string()))
    .collect()
}

/// Decode a JPEG and fit it into `width`x`height` RGB24, keeping the aspect
/// ratio and padding with black (pillarbox for portrait, letterbox for wide).
pub fn fit_rgb(jpeg: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?
        .to_rgb8();
    let (sw, sh) = (img.width().max(1), img.height().max(1));
    let scale = (width as f64 / sw as f64).min(height as f64 / sh as f64);
    let dw = ((sw as f64 * scale).round() as u32).clamp(1, width);
    let dh = ((sh as f64 * scale).round() as u32).clamp(1, height);
    let fitted = if (dw, dh) == (sw, sh) {
        img
    } else {
        image::imageops::resize(&img, dw, dh, image::imageops::FilterType::Triangle)
    };
    let mut out = vec![0u8; (width * height * 3) as usize];
    let (ox, oy) = ((width - dw) / 2, (height - dh) / 2);
    let stride = (width * 3) as usize;
    let row = (dw * 3) as usize;
    for y in 0..dh as usize {
        let src = &fitted.as_raw()[y * row..(y + 1) * row];
        let off = (oy as usize + y) * stride + ox as usize * 3;
        out[off..off + row].copy_from_slice(src);
    }
    Ok(out)
}

impl FfmpegSink {
    pub fn spawn(ffmpeg: &Path, device: &Path, width: u32, height: u32) -> io::Result<Self> {
        if !device.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{} does not exist (v4l2loopback not loaded?)",
                    device.display()
                ),
            ));
        }
        let args = ffmpeg_args(device, width, height);
        let mut child = Command::new(ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                io::Error::new(e.kind(), format!("cannot run {}: {e}", ffmpeg.display()))
            })?;
        let stdin = child.stdin.take();
        Ok(FfmpegSink {
            child,
            stdin,
            width,
            height,
            last_key: None,
            rgb: vec![0u8; (width * height * 3) as usize],
            have_frame: false,
            decode_errors: 0,
        })
    }
}

impl FrameSink for FfmpegSink {
    fn write_frame(&mut self, jpeg: &[u8]) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("ffmpeg exited ({status})"),
            ));
        }
        let key = (jpeg.as_ptr() as usize, jpeg.len());
        if self.last_key != Some(key) || !self.have_frame {
            match fit_rgb(jpeg, self.width, self.height) {
                Ok(rgb) => {
                    self.rgb = rgb;
                    self.have_frame = true;
                }
                Err(e) => {
                    // Keep the last good frame (black before any) instead of
                    // restarting ffmpeg for one undecodable JPEG.
                    self.decode_errors += 1;
                    if self.decode_errors <= 3 || self.decode_errors % 100 == 0 {
                        eprintln!(
                            "mtgcatweb: cannot decode frame ({} so far): {e}",
                            self.decode_errors
                        );
                    }
                }
            }
            self.last_key = Some(key);
        }
        let w = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ffmpeg stdin closed"))?;
        w.write_all(&self.rgb)?;
        w.flush()
    }
}

impl Drop for FfmpegSink {
    fn drop(&mut self) {
        drop(self.stdin.take()); // EOF: ffmpeg finishes and releases the device
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Processes that have `device` open (from /proc/*/fd), as "pid cmdline".
pub fn device_holders(device: &Path) -> Vec<String> {
    let target = std::fs::canonicalize(device).unwrap_or_else(|_| PathBuf::from(device));
    let me = std::process::id();
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return out;
    };
    for p in procs.flatten() {
        let Ok(pid) = p.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else {
            continue;
        };
        if fds
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|l| l == target))
        {
            let cmd = std::fs::read(p.path().join("cmdline")).unwrap_or_default();
            let cmd: String = String::from_utf8_lossy(&cmd)
                .replace('\0', " ")
                .trim()
                .chars()
                .take(120)
                .collect();
            out.push(format!("{pid} {cmd}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Recorder {
        frames: Arc<Mutex<Vec<usize>>>,
        fail_after: Option<usize>,
    }

    impl FrameSink for Recorder {
        fn write_frame(&mut self, jpeg: &[u8]) -> io::Result<()> {
            let mut f = self.frames.lock().unwrap();
            if self.fail_after.is_some_and(|n| f.len() >= n) {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "boom"));
            }
            f.push(jpeg.len());
            Ok(())
        }
    }

    fn cfg(fps: f64, idle_ms: u64, lazy: bool) -> WriterConfig {
        WriterConfig {
            fps,
            idle: Duration::from_millis(idle_ms),
            retry: Duration::from_millis(100),
            lazy,
            placeholder: Arc::new(vec![0u8; 7]),
        }
    }

    fn spawn(
        hub: Arc<Hub>,
        c: WriterConfig,
        rec: Recorder,
    ) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let h = std::thread::spawn(move || {
            run_writer(
                hub,
                c,
                Box::new(move || Ok(Box::new(rec.clone()) as Box<dyn FrameSink>)),
                s2,
            )
        });
        (stop, h)
    }

    #[test]
    fn push_validates_and_counts() {
        let hub = Hub::new();
        let j = jpeg::solid(640, 480, [9, 9, 9]);
        let t0 = Instant::now();
        for i in 0..10 {
            hub.push_at(j.clone(), t0 + Duration::from_millis(100 * i))
                .unwrap();
        }
        assert!(hub.push(b"not a jpeg".to_vec()).is_err());
        let s = hub.status_at(t0 + Duration::from_millis(900));
        assert_eq!(
            (s.frames_in, s.rejected, s.width, s.height),
            (10, 1, Some(640), Some(480))
        );
        assert!((s.fps_in - 10.0).abs() < 0.01, "fps_in = {}", s.fps_in);
    }

    #[test]
    fn steady_output_repeats_then_placeholder() {
        let hub = Arc::new(Hub::new());
        let j = jpeg::solid(32, 32, [1, 1, 1]);
        let jl = j.len();
        hub.push(j).unwrap();
        let rec = Recorder::default();
        let (stop, h) = spawn(hub.clone(), cfg(50.0, 200, true), rec.clone());
        std::thread::sleep(Duration::from_millis(600));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let f = rec.frames.lock().unwrap().clone();
        let s = hub.status();
        // ~30 ticks at 50 fps over 600 ms; the phone sent one frame.
        assert!(f.len() >= 20 && f.len() <= 34, "wrote {} frames", f.len());
        assert_eq!(f[0], jl);
        assert!(f.contains(&7), "no placeholder after idle");
        assert_eq!(*f.last().unwrap(), 7);
        assert!(s.repeats_out >= 5 && s.placeholder_out >= 10, "{s:?}");
        assert_eq!(s.frames_out as usize, f.len());
    }

    #[test]
    fn lazy_writer_waits_for_first_frame() {
        let hub = Arc::new(Hub::new());
        let rec = Recorder::default();
        let (stop, h) = spawn(hub.clone(), cfg(50.0, 200, true), rec.clone());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(rec.frames.lock().unwrap().len(), 0);
        assert_eq!(hub.status().sink_starts, 0);
        hub.push(jpeg::solid(8, 8, [0, 0, 0])).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        assert!(rec.frames.lock().unwrap().len() >= 5);
        assert_eq!(hub.status().sink, "stopped");
    }

    #[test]
    fn sink_failure_is_retried_not_fatal() {
        let hub = Arc::new(Hub::new());
        hub.push(jpeg::solid(8, 8, [0, 0, 0])).unwrap();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let fr = frames.clone();
        let mut calls = 0;
        let factory: SinkFactory = Box::new(move || {
            calls += 1;
            if calls == 1 {
                return Err(io::Error::other("device busy"));
            }
            // Second sink dies after 3 frames in total, the third keeps working.
            let fail_after = if calls == 2 { Some(3) } else { None };
            Ok(Box::new(Recorder {
                frames: fr.clone(),
                fail_after,
            }) as Box<dyn FrameSink>)
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (h2, s2) = (hub.clone(), stop.clone());
        let h = std::thread::spawn(move || run_writer(h2, cfg(50.0, 10_000, false), factory, s2));
        std::thread::sleep(Duration::from_millis(700));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let s = hub.status();
        assert_eq!(s.sink_starts, 2, "{s:?}");
        assert_eq!(s.sink_errors, 2, "{s:?}");
        assert!(frames.lock().unwrap().len() > 3, "third sink never wrote");
        assert_eq!(s.last_sink_error.as_deref(), Some("boom"));
    }

    #[test]
    fn ffmpeg_args_fixed_size_yuyv() {
        let a = ffmpeg_args(Path::new("/dev/video10"), 1920, 1080).join(" ");
        assert!(a.contains(
            "-use_wallclock_as_timestamps 1 -f rawvideo -pix_fmt rgb24 -s 1920x1080 -i pipe:0"
        ));
        assert!(!a.contains("mjpeg"));
        assert!(a.ends_with("-pix_fmt yuyv422 -f v4l2 /dev/video10"));
    }

    #[test]
    fn fit_rgb_letterboxes_to_fixed_size() {
        let (w, h) = (1920u32, 1080u32);
        let px = |rgb: &[u8], x: u32, y: u32| {
            let o = ((y * w + x) * 3) as usize;
            [rgb[o], rgb[o + 1], rgb[o + 2]]
        };
        // Portrait: pillarboxed, black sides, colour in the centre.
        let rgb = fit_rgb(&jpeg::solid(1080, 1920, [240, 200, 20]), w, h).unwrap();
        assert_eq!(rgb.len(), (w * h * 3) as usize);
        let c = px(&rgb, w / 2, h / 2);
        assert!(c[0] > 220 && c[1] > 180 && c[2] < 45, "centre {c:?}");
        assert_eq!(px(&rgb, 10, h / 2), [0, 0, 0]);
        assert_eq!(px(&rgb, w - 10, h / 2), [0, 0, 0]);
        // Landscape with the output aspect fills the whole frame.
        let rgb = fit_rgb(&jpeg::solid(640, 360, [20, 200, 40]), w, h).unwrap();
        let c = px(&rgb, 5, 5);
        assert!(c[1] > 180 && c[0] < 45, "corner {c:?}");
        // Wide input: letterboxed top and bottom.
        let rgb = fit_rgb(&jpeg::solid(2000, 500, [200, 30, 30]), w, h).unwrap();
        assert_eq!(px(&rgb, w / 2, 5), [0, 0, 0]);
        assert!(px(&rgb, w / 2, h / 2)[0] > 180);
        assert!(fit_rgb(b"not a jpeg", w, h).is_err());
    }

    #[test]
    fn missing_device_is_an_error_not_a_panic() {
        let e = FfmpegSink::spawn(
            Path::new("ffmpeg"),
            Path::new("/dev/does-not-exist"),
            64,
            64,
        )
        .err()
        .unwrap();
        assert!(e.to_string().contains("does not exist"));
    }
}
