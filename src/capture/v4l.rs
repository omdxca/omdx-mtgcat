//! V4L2 camera capture through the `v4l` crate (kernel ioctls + mmap only; no
//! libv4l needed). A background thread keeps only the newest frame so slow
//! OCR never works on stale images.

use super::{Frame, FrameSource};
use anyhow::{anyhow, bail, Context, Result};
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
}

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
    pub fn open(path: &str, width: u32, height: u32, format: &str) -> Result<Self> {
        if !Path::new(path).exists() {
            bail!("camera {path} not found (is it plugged in? `ls /dev/video*`, `lsusb`)");
        }
        let dev = Device::with_path(path).with_context(|| format!("open {path} (permission? check `getfacl {path}` or the video group)"))?;
        let caps = dev.query_caps()?;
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
            let got = dev.set_format(&fmt)?;
            let ok = got.fourcc == fmt.fourcc;
            if ok {
                chosen = Some((p, got));
                break;
            }
        }
        let (pix, fmt) = chosen.ok_or_else(|| anyhow!("{path} supports neither MJPG nor YUYV"))?;
        let _ = dev.set_params(&v4l::video::capture::Parameters::with_fps(30));
        let description = format!("{} ({}) {}x{} {:?}", caps.card, path, fmt.width, fmt.height, pix);
        let shared = Arc::new(Shared { latest: Mutex::new((0, None, None)), cv: Condvar::new() });
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st) = (shared.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("capture".into()).spawn(move || {
            let mut stream = match Stream::with_buffers(&dev, Type::VideoCapture, 4) {
                Ok(s) => s,
                Err(e) => {
                    let mut g = sh.latest.lock().unwrap();
                    g.2 = Some(format!("start stream: {e}"));
                    sh.cv.notify_all();
                    return;
                }
            };
            while !st.load(Ordering::Relaxed) {
                match stream.next() {
                    Ok((buf, meta)) => {
                        let n = (meta.bytesused as usize).min(buf.len());
                        let n = if n == 0 { buf.len() } else { n };
                        let mut g = sh.latest.lock().unwrap();
                        g.0 += 1;
                        g.1 = Some(buf[..n].to_vec());
                        sh.cv.notify_all();
                    }
                    Err(e) => {
                        let mut g = sh.latest.lock().unwrap();
                        g.2 = Some(format!("capture: {e}"));
                        sh.cv.notify_all();
                        return;
                    }
                }
            }
        })?;
        Ok(CameraSource { shared, stop, seen: 0, width: fmt.width, height: fmt.height, pix, start: Instant::now(), thread: Some(thread), description })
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
                Ok(img) => return Ok(Some(Frame { img, t: self.start.elapsed().as_secs_f64(), label: "camera".into() })),
                Err(e) => eprintln!("mtgcat: skipping bad frame: {e}"),
            }
        }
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
