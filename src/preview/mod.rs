// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Live preview: serves the camera frames mtgcat captures, with an overlay,
//! as MJPEG over HTTP (multipart/x-mixed-replace) so another program (mpv,
//! VLC, ffplay, a browser) can watch while mtgcat owns /dev/video0.
//!
//! Cost model: the capture thread copies a raw frame into the hub only when a
//! client is connected and at most `fps` times per second. The encoder thread
//! sleeps while nobody is connected. Each client thread only ever takes the
//! newest encoded frame, so a slow client skips frames instead of slowing
//! anyone else down, and the detection/reading thread never touches any of it
//! except to store a small overlay struct.

pub mod overlay;
pub mod stabilize;

use anyhow::{Context, Result};
use image::{Rgb, RgbImage};
use overlay::{draw_overlay, Overlay};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const BOUNDARY: &str = "mtgcatframe";
const MAX_CONNECTIONS: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct PreviewConfig {
    pub fps: f32,
    pub width: u32,
    pub quality: u8,
    /// "Unique: N" counts printings (name, set, collector number) when known exactly, as `--unique`
    /// does with `--set`; otherwise card names.
    pub count_by_set: bool,
    /// Draw "Unique: N" (off with `--no-count-preview`).
    pub show_count: bool,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        PreviewConfig { fps: 10.0, width: 960, quality: 72, count_by_set: false, show_count: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKind {
    Mjpg,
    Yuyv(u32, u32),
}

struct RawSlot {
    seq: u64,
    frame: Option<(RawKind, Vec<u8>)>,
    last_push: Option<Instant>,
    /// Last camera JPEG as captured (no overlay), for /raw.jpg.
    last_mjpg: Option<Arc<Vec<u8>>>,
}

struct OutSlot {
    seq: u64,
    jpeg: Option<Arc<Vec<u8>>>,
}

pub struct Hub {
    pub cfg: PreviewConfig,
    /// Clients currently streaming or waiting for a snapshot.
    clients: AtomicUsize,
    connections: AtomicUsize,
    raw: Mutex<RawSlot>,
    overlay: Mutex<stabilize::Stabilizer>,
    /// Distinct cards printed this run ("Unique: N", top-right), and whether to draw it.
    printed: Mutex<crate::unique::SessionCount>,
    show_count: bool,
    out: Mutex<OutSlot>,
    out_cv: Condvar,
    stop: AtomicBool,
}

impl Hub {
    pub fn new(cfg: PreviewConfig) -> Arc<Hub> {
        Arc::new(Hub {
            cfg,
            clients: AtomicUsize::new(0),
            connections: AtomicUsize::new(0),
            raw: Mutex::new(RawSlot { seq: 0, frame: None, last_push: None, last_mjpg: None }),
            overlay: Mutex::new(stabilize::Stabilizer::default()),
            printed: Mutex::new(crate::unique::SessionCount::new(cfg.count_by_set)),
            show_count: cfg.show_count,
            out: Mutex::new(OutSlot { seq: 0, jpeg: None }),
            out_cv: Condvar::new(),
            stop: AtomicBool::new(false),
        })
    }

    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }

    pub fn set_overlay(&self, ov: Overlay) {
        self.overlay.lock().unwrap().update(ov);
    }

    /// A `card` (previous None) or `corrected` event was written to the output.
    pub fn note_printed(&self, session: u64, key: crate::unique::Key, previous: Option<&str>) {
        let mut c = self.printed.lock().unwrap();
        match previous {
            Some(prev) => c.printed_correction(session, key, prev),
            None => c.printed_card(session, key),
        }
    }

    /// The count to draw; None when hidden.
    pub fn unique_count(&self) -> Option<usize> {
        self.show_count.then(|| self.printed.lock().unwrap().count())
    }

    /// Cheap check for the capture thread: is a raw copy wanted right now?
    pub fn want_raw(&self) -> bool {
        if self.clients() == 0 {
            return false;
        }
        let min = Duration::from_secs_f32(0.9 / self.cfg.fps.max(0.5));
        self.raw.lock().unwrap().last_push.map_or(true, |t| t.elapsed() >= min)
    }

    pub fn push_raw(&self, kind: RawKind, data: Vec<u8>) {
        let mut r = self.raw.lock().unwrap();
        r.seq += 1;
        r.frame = Some((kind, data));
        r.last_push = Some(Instant::now());
    }

    /// Publish an encoded JPEG to all clients.
    pub fn publish_jpeg(&self, jpeg: Vec<u8>) {
        let mut o = self.out.lock().unwrap();
        o.seq += 1;
        o.jpeg = Some(Arc::new(jpeg));
        self.out_cv.notify_all();
    }

    /// Wait for a frame newer than `last`; None on timeout.
    pub fn wait_frame(&self, last: u64, timeout: Duration) -> Option<(u64, Arc<Vec<u8>>)> {
        let deadline = Instant::now() + timeout;
        let mut o = self.out.lock().unwrap();
        loop {
            if o.seq != last {
                if let Some(j) = &o.jpeg {
                    return Some((o.seq, j.clone()));
                }
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            let (g, _) = self.out_cv.wait_timeout(o, left).unwrap();
            o = g;
        }
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.out_cv.notify_all();
    }

    fn take_raw(&self, after: u64) -> Option<(u64, RawKind, Vec<u8>)> {
        let mut r = self.raw.lock().unwrap();
        if r.seq == after {
            return None;
        }
        let seq = r.seq;
        let f = r.frame.take();
        if let Some((RawKind::Mjpg, d)) = &f {
            r.last_mjpg = Some(Arc::new(d.clone()));
        }
        f.map(|(k, d)| (seq, k, d))
    }

    fn last_mjpg(&self) -> Option<Arc<Vec<u8>>> {
        self.raw.lock().unwrap().last_mjpg.clone()
    }
}

struct ClientGuard<'a>(&'a Hub);
impl<'a> ClientGuard<'a> {
    fn new(h: &'a Hub) -> Self {
        h.clients.fetch_add(1, Ordering::Relaxed);
        ClientGuard(h)
    }
}
impl Drop for ClientGuard<'_> {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- encoder

fn decode_raw(kind: RawKind, data: &[u8]) -> Option<RgbImage> {
    match kind {
        RawKind::Mjpg => image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).ok().map(|i| i.to_rgb8()),
        RawKind::Yuyv(w, h) => crate::capture::v4l::yuyv_to_rgb(data, w, h),
    }
}

pub fn encode_jpeg(img: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(64 * 1024);
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    img.write_with_encoder(enc).ok()?;
    Some(buf)
}

/// Shrink by an integer factor, averaging k x k blocks (much cheaper than a
/// general resampling filter, and plenty for a preview).
pub fn box_down(img: &RgbImage, k: u32) -> RgbImage {
    let (w, h) = (img.width() / k, img.height() / k);
    let src = img.as_raw();
    let stride = img.width() as usize * 3;
    let mut out = RgbImage::new(w, h);
    let n = k * k;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let mut acc = [0u32; 3];
            for dy in 0..k as usize {
                let row = (y * k as usize + dy) * stride + x * k as usize * 3;
                for dx in 0..k as usize {
                    for c in 0..3 {
                        acc[c] += src[row + dx * 3 + c] as u32;
                    }
                }
            }
            out.put_pixel(x as u32, y as u32, Rgb([(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8]));
        }
    }
    out
}

/// Render one preview frame: decode, shrink, draw the overlay, encode.
pub fn render(hub: &Hub, kind: RawKind, data: &[u8]) -> Option<Vec<u8>> {
    let t0 = Instant::now();
    let mut img = decode_raw(kind, data)?;
    let t_dec = t0.elapsed();
    let full_w = img.width();
    let mut ov = hub.overlay.lock().unwrap().view();
    if ov.updated.elapsed() > Duration::from_secs(6) {
        ov.quad = None; // pipeline is not updating (stalled); don't show a stale outline
        ov.cards.clear();
    }
    let k = (full_w as f32 / hub.cfg.width as f32).round() as u32;
    if k > 1 {
        img = box_down(&img, k);
    }
    let t_rs = t0.elapsed();
    let scale = img.width() as f32 / full_w as f32;
    ov.unique_count = hub.unique_count();
    draw_overlay(&mut img, &ov, scale);
    let t1 = Instant::now();
    let out = encode_jpeg(&img, hub.cfg.quality);
    if std::env::var_os("MTGCAT_PREVIEW_TIMING").is_some() {
        eprintln!("preview: decode {:?} resize {:?} overlay+encode {:?}", t_dec, t_rs - t_dec, t1.elapsed());
    }
    out
}

/// Encoder thread body. Sleeps while nobody is watching.
pub fn encoder_loop(hub: Arc<Hub>) {
    let interval = Duration::from_secs_f32(1.0 / hub.cfg.fps.max(0.5));
    let mut last_seq = 0;
    let mut next = Instant::now();
    while !hub.stop.load(Ordering::Relaxed) {
        if hub.clients() == 0 {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let now = Instant::now();
        if now < next {
            std::thread::sleep(next - now);
        }
        match hub.take_raw(last_seq) {
            Some((seq, kind, data)) => {
                last_seq = seq;
                next = Instant::now() + interval;
                if let Some(j) = render(&hub, kind, &data) {
                    hub.publish_jpeg(j);
                }
            }
            None => std::thread::sleep(Duration::from_millis(8)),
        }
    }
}

// ------------------------------------------------------------------- HTTP

/// One multipart part: boundary line, headers, JPEG bytes, CRLF.
pub fn write_part(w: &mut impl Write, jpeg: &[u8]) -> std::io::Result<()> {
    write!(w, "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpeg.len())?;
    w.write_all(jpeg)?;
    w.write_all(b"\r\n")?;
    w.flush()
}

pub fn stream_header() -> String {
    format!(
        "HTTP/1.0 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\n\
         Cache-Control: no-cache, no-store, private\r\nPragma: no-cache\r\nConnection: close\r\n\r\n"
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Stream,
    Snapshot,
    /// The camera frame as captured, full size, no overlay (MJPG only).
    Raw,
    Page,
    NotFound,
    BadMethod,
}

/// Route from the request head (first line is enough).
pub fn route(head: &str) -> Route {
    let line = head.lines().next().unwrap_or("");
    let mut it = line.split_whitespace();
    let (method, target) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    if method != "GET" {
        return Route::BadMethod;
    }
    let path = target.split('?').next().unwrap_or("");
    match path {
        "/" | "/stream.mjpg" | "/stream" | "/video" => Route::Stream,
        "/snapshot.jpg" | "/snapshot" => Route::Snapshot,
        "/raw.jpg" | "/raw" => Route::Raw,
        "/view" => Route::Page,
        _ => Route::NotFound,
    }
}

fn respond(s: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    write!(s, "HTTP/1.0 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    s.write_all(body)?;
    s.flush()
}

fn read_head(s: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") && !buf.windows(2).any(|w| w == b"\n\n") {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn peer_closed(s: &TcpStream) -> bool {
    let mut b = [0u8; 1];
    if s.set_nonblocking(true).is_err() {
        return true;
    }
    let r = (&*s).read(&mut b);
    let _ = s.set_nonblocking(false);
    matches!(r, Ok(0)) || matches!(r, Err(ref e) if e.kind() != std::io::ErrorKind::WouldBlock)
}

fn handle(mut s: TcpStream, hub: &Hub) -> std::io::Result<()> {
    s.set_nodelay(true).ok();
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    let Some(head) = read_head(&mut s) else { return Ok(()) };
    match route(&head) {
        Route::BadMethod => respond(&mut s, "405 Method Not Allowed", "text/plain", b"GET only\n"),
        Route::NotFound => respond(&mut s, "404 Not Found", "text/plain", b"try / (MJPEG stream), /snapshot.jpg, /raw.jpg or /view\n"),
        Route::Raw => {
            let _g = ClientGuard::new(hub);
            // Wait for a frame encoded after this request, so the raw copy is fresh.
            let seen = hub.out.lock().unwrap().seq;
            let fresh = hub.wait_frame(seen, Duration::from_secs(5)).is_some();
            match hub.last_mjpg() {
                Some(j) if fresh => respond(&mut s, "200 OK", "image/jpeg", &j),
                _ => respond(&mut s, "503 Service Unavailable", "text/plain", b"no raw frame (the camera must deliver MJPG)\n"),
            }
        }
        Route::Page => respond(
            &mut s,
            "200 OK",
            "text/html",
            b"<!doctype html><title>mtgcat</title><body style=\"margin:0;background:#111\"><img src=\"/stream.mjpg\" style=\"max-width:100%\"></body>",
        ),
        Route::Snapshot => {
            let _g = ClientGuard::new(hub);
            match hub.wait_frame(0, Duration::from_secs(5)) {
                Some((_, j)) => respond(&mut s, "200 OK", "image/jpeg", &j),
                None => respond(&mut s, "503 Service Unavailable", "text/plain", b"no frame yet\n"),
            }
        }
        Route::Stream => {
            let _g = ClientGuard::new(hub);
            s.write_all(stream_header().as_bytes())?;
            let mut last = 0;
            while !hub.stop.load(Ordering::Relaxed) {
                if let Some((seq, j)) = hub.wait_frame(last, Duration::from_secs(1)) {
                    last = seq;
                    write_part(&mut s, &j)?; // error (closed or too slow) ends this client only
                } else if peer_closed(&s) {
                    break; // no frames flowing (camera stalled) but the viewer left
                }
            }
            Ok(())
        }
    }
}

/// Start the HTTP server on `addr`; returns the bound address.
pub fn serve(hub: Arc<Hub>, addr: &str) -> Result<SocketAddr> {
    let l = TcpListener::bind(addr).with_context(|| format!("cannot listen on {addr} for --preview (port in use? try --preview 127.0.0.1:8091)"))?;
    let local = l.local_addr()?;
    std::thread::Builder::new().name("preview-http".into()).spawn(move || {
        for conn in l.incoming() {
            let Ok(s) = conn else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if hub.connections.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                let mut s = s;
                let _ = respond(&mut s, "503 Service Unavailable", "text/plain", b"too many viewers\n");
                continue;
            }
            hub.connections.fetch_add(1, Ordering::Relaxed);
            let h = hub.clone();
            let spawned = std::thread::Builder::new().name("preview-client".into()).spawn(move || {
                let _ = handle(s, &h);
                h.connections.fetch_sub(1, Ordering::Relaxed);
            });
            if spawned.is_err() {
                hub.connections.fetch_sub(1, Ordering::Relaxed);
            }
        }
    })?;
    Ok(local)
}

pub fn start(hub: &Arc<Hub>, addr: &str) -> Result<SocketAddr> {
    let local = serve(hub.clone(), addr)?;
    let h = hub.clone();
    std::thread::Builder::new().name("preview-encode".into()).spawn(move || encoder_loop(h))?;
    Ok(local)
}

/// True when `addr` accepts connections from other machines.
pub fn is_exposed(addr: &str) -> bool {
    let host = addr.rsplit_once(':').map_or(addr, |x| x.0).trim_matches(|c| c == '[' || c == ']');
    !(host == "localhost" || host.starts_with("127.") || host == "::1")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_jpeg(color: u8) -> Vec<u8> {
        encode_jpeg(&RgbImage::from_pixel(64, 48, Rgb([color, 40, 40])), 80).unwrap()
    }

    #[test]
    fn part_framing() {
        let mut v = Vec::new();
        write_part(&mut v, b"JPEGDATA").unwrap();
        assert_eq!(v, b"--mtgcatframe\r\nContent-Type: image/jpeg\r\nContent-Length: 8\r\n\r\nJPEGDATA\r\n");
    }

    #[test]
    fn header_is_multipart_replace() {
        let h = stream_header();
        assert!(h.starts_with("HTTP/1.0 200 OK\r\n"));
        assert!(h.contains("multipart/x-mixed-replace; boundary=mtgcatframe"));
        assert!(h.ends_with("\r\n\r\n"));
    }

    #[test]
    fn routing() {
        assert_eq!(route("GET / HTTP/1.1\r\nHost: x\r\n\r\n"), Route::Stream);
        assert_eq!(route("GET /stream.mjpg HTTP/1.0\r\n\r\n"), Route::Stream);
        assert_eq!(route("GET /snapshot.jpg?x=1 HTTP/1.1\r\n\r\n"), Route::Snapshot);
        assert_eq!(route("GET /raw.jpg HTTP/1.1\r\n\r\n"), Route::Raw);
        assert_eq!(route("GET /view HTTP/1.1\r\n\r\n"), Route::Page);
        assert_eq!(route("GET /nope HTTP/1.1\r\n\r\n"), Route::NotFound);
        assert_eq!(route("POST / HTTP/1.1\r\n\r\n"), Route::BadMethod);
        assert_eq!(route(""), Route::BadMethod);
    }

    #[test]
    fn exposure_check() {
        assert!(!is_exposed("127.0.0.1:8090"));
        assert!(!is_exposed("localhost:8090"));
        assert!(!is_exposed("[::1]:8090"));
        assert!(is_exposed("0.0.0.0:8090"));
        assert!(is_exposed("192.168.1.5:8090"));
    }

    #[test]
    fn no_clients_means_no_raw_copies() {
        let hub = Hub::new(PreviewConfig::default());
        assert!(!hub.want_raw());
        let g = ClientGuard::new(&hub);
        assert!(hub.want_raw());
        hub.push_raw(RawKind::Mjpg, vec![1, 2, 3]);
        assert!(!hub.want_raw(), "rate capped right after a push");
        drop(g);
        assert_eq!(hub.clients(), 0);
    }

    #[test]
    fn render_draws_overlay_and_shrinks() {
        let hub = Hub::new(PreviewConfig { fps: 10.0, width: 320, quality: 80, ..Default::default() });
        let src = encode_jpeg(&RgbImage::from_pixel(1280, 720, Rgb([20, 20, 20])), 90).unwrap();
        let mut ov = Overlay::default();
        ov.quad = Some([(400.0, 100.0), (800.0, 100.0), (800.0, 660.0), (400.0, 660.0)]);
        ov.state = overlay::PState::Confident;
        hub.set_overlay(ov);
        let out = render(&hub, RawKind::Mjpg, &src).unwrap();
        let img = image::load_from_memory_with_format(&out, image::ImageFormat::Jpeg).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (320, 180));
        // top edge of the outline at x=200 (frame 800*0.25), y=25: green-ish
        let p = img.get_pixel(150, 25);
        assert!(p.0[1] > 150 && p.0[0] < 100, "{p:?}");
    }

    /// Whole server over loopback: stream gets several parts, snapshot gets one JPEG,
    /// a second client works at the same time, and the client count returns to 0.
    #[test]
    fn serves_stream_and_snapshot_to_several_clients() {
        let hub = Hub::new(PreviewConfig::default());
        let addr = serve(hub.clone(), "127.0.0.1:0").unwrap();
        let publisher = {
            let hub = hub.clone();
            std::thread::spawn(move || {
                for i in 0..60u8 {
                    hub.publish_jpeg(fake_jpeg(i * 4));
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        let open = |path: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: t\r\n\r\n").unwrap();
            s
        };
        let mut a = open("/");
        let mut b = open("/stream.mjpg");
        let read_some = |s: &mut TcpStream| {
            let mut got = Vec::new();
            let mut buf = [0u8; 8192];
            while got.windows(13).filter(|w| *w == b"--mtgcatframe").count() < 3 {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "stream ended early");
                got.extend_from_slice(&buf[..n]);
            }
            got
        };
        for got in [read_some(&mut a), read_some(&mut b)] {
            let text = String::from_utf8_lossy(&got);
            assert!(text.starts_with("HTTP/1.0 200 OK"), "{}", &text[..40.min(text.len())]);
            assert!(text.contains("multipart/x-mixed-replace"));
            assert!(got.windows(3).any(|w| w == [0xff, 0xd8, 0xff]), "JPEG data present");
        }
        let mut snap = open("/snapshot.jpg");
        let mut body = Vec::new();
        snap.read_to_end(&mut body).unwrap();
        let split = body.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert!(String::from_utf8_lossy(&body[..split]).contains("image/jpeg"));
        image::load_from_memory_with_format(&body[split..], image::ImageFormat::Jpeg).expect("snapshot decodes");
        let mut nf = open("/nothing");
        let mut r = String::new();
        nf.read_to_string(&mut r).unwrap();
        assert!(r.starts_with("HTTP/1.0 404"));
        publisher.join().unwrap();
        drop((a, b));
        for _ in 0..50 {
            if hub.clients() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(hub.clients(), 0, "client threads exit once the sockets close");
        hub.shutdown();
    }

    #[test]
    fn box_down_averages_blocks() {
        let mut img = RgbImage::new(4, 2);
        for (i, p) in img.pixels_mut().enumerate() {
            *p = Rgb([(i * 10) as u8, 100, 200]);
        }
        let d = box_down(&img, 2);
        assert_eq!(d.dimensions(), (2, 1));
        // block 0 holds pixels 0,1 (row 0) and 4,5 (row 1): (0+10+40+50)/4 = 25
        assert_eq!(d.get_pixel(0, 0).0, [25, 100, 200]);
    }

    #[test]
    fn wait_frame_times_out_and_skips_old() {
        let hub = Hub::new(PreviewConfig::default());
        assert!(hub.wait_frame(0, Duration::from_millis(30)).is_none());
        hub.publish_jpeg(vec![1]);
        hub.publish_jpeg(vec![2]);
        let (seq, j) = hub.wait_frame(0, Duration::from_millis(30)).unwrap();
        assert_eq!((seq, j.as_slice()), (2, &[2u8][..]), "a slow client gets the newest frame, not the backlog");
        assert!(hub.wait_frame(seq, Duration::from_millis(30)).is_none());
    }

    /// Gaps between the parts a client receives while every core is busy with other work (as it is
    /// during a picture search). Run by hand: `cargo test --release stress -- --ignored --nocapture`.
    /// Returns (parts, median gap, 95th percentile, longest gap), in ms.
    fn stream_gaps_under_load(nice_load: bool, secs: u64) -> (usize, u128, u128, u128) {
        let hub = Hub::new(PreviewConfig { fps: 15.0, width: 960, quality: 72, ..Default::default() });
        let addr = serve(hub.clone(), "127.0.0.1:0").unwrap();
        let (h1, h2) = (hub.clone(), hub.clone());
        let mut img = RgbImage::new(1280, 720);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = Rgb([(x * 7 + y * 3) as u8, (x ^ y) as u8, (x * y / 97) as u8]);
        }
        let src = encode_jpeg(&img, 85).unwrap();
        let enc = std::thread::spawn(move || encoder_loop(h1));
        let cam = std::thread::spawn(move || {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(secs + 2) {
                if h2.want_raw() {
                    h2.push_raw(RawKind::Mjpg, src.clone());
                }
                std::thread::sleep(Duration::from_millis(33));
            }
        });
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(b"GET /stream.mjpg HTTP/1.0\r\n\r\n").unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let (mut buf, mut chunk, mut times) = (Vec::new(), [0u8; 65536], Vec::new());
            let t0 = Instant::now();
            let mut seen = 0usize;
            while t0.elapsed() < Duration::from_secs(secs) {
                match s.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
                // one boundary line per part
                let marker = format!("--{BOUNDARY}");
                let count = buf.windows(marker.len()).filter(|w| *w == marker.as_bytes()).count();
                while seen < count {
                    times.push(Instant::now());
                    seen += 1;
                }
                if buf.len() > 4 << 20 {
                    let keep = buf.len() - 1024;
                    buf.drain(..keep);
                    seen = 0;
                }
            }
            times
        });
        std::thread::sleep(Duration::from_millis(1500)); // streaming; then start the load
        let stop = Arc::new(AtomicBool::new(false));
        let n = std::thread::available_parallelism().map_or(8, |n| n.get());
        let load: Vec<_> = (0..n)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    if nice_load {
                        crate::sched::lower_current_thread(crate::sched::RECOGNITION_NICE);
                    }
                    let mut x = 1u64;
                    while !stop.load(Ordering::Relaxed) {
                        for i in 0..100_000u64 {
                            x = x.wrapping_mul(6364136223846793005).wrapping_add(i);
                        }
                        std::hint::black_box(x);
                    }
                })
            })
            .collect();
        let times = client.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        for l in load {
            l.join().unwrap();
        }
        hub.shutdown();
        let _ = (enc.join(), cam.join());
        // only the part of the run with the load on (it starts 1.5 s in)
        let mut gaps: Vec<u128> = times.windows(2).skip(15).map(|w| w[1].duration_since(w[0]).as_millis()).collect();
        let parts = gaps.len() + 1;
        gaps.sort();
        if gaps.is_empty() {
            return (parts, 0, 0, 0);
        }
        (parts, gaps[gaps.len() / 2], gaps[gaps.len() * 95 / 100], *gaps.last().unwrap())
    }

    #[test]
    #[ignore = "timing under CPU load; run by hand"]
    fn stress_stream_keeps_flowing_while_all_cores_are_busy() {
        let plain = stream_gaps_under_load(false, 8);
        let nice = stream_gaps_under_load(true, 8);
        eprintln!("load at normal priority : parts {} median {} ms p95 {} ms max {} ms", plain.0, plain.1, plain.2, plain.3);
        eprintln!("load at lowered priority: parts {} median {} ms p95 {} ms max {} ms", nice.0, nice.1, nice.2, nice.3);
        assert!(nice.0 > 40, "the stream flows");
        assert!(nice.3 < 400, "no stall of 0.4 s or more: {nice:?}");
    }
}
