// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! `mtgcat mpv` and `mtgcat vlc`: show the preview stream in a player.
//!
//! If nothing serves the preview port, a preview reader (`mtgcat --preview ADDR ...`) is started
//! as a child in its own process group; it is stopped (SIGINT, so it restores the camera controls)
//! when the player exits. If an mtgcat preview is already serving, the player just attaches.
//!
//! With mpv's kitty video output the terminal is used for the picture, so the terminal settings
//! are saved before mpv starts and put back after it exits (normal quit, Ctrl-C, crash), pending
//! terminal replies are flushed, and the reader's card names are held back until then.

use crate::cli::{MpvVo, NamesMode, ViewerArgs};
use anyhow::{Context, Result};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Player {
    Mpv,
    Vlc,
}

// ------------------------------------------------------------------ arguments

/// Raw arguments after the `mpv`/`vlc` subcommand, taken from argv before clap parses it, so a
/// `--` that clap drops from trailing arguments is still visible.
static RAW_TAIL: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

pub fn note_separator<I: IntoIterator<Item = OsString>>(args: I) {
    let args: Vec<String> = args.into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if let Some(sub) = args.iter().position(|a| a == "mpv" || a == "vlc") {
        let _ = RAW_TAIL.set(args[sub + 1..].to_vec());
    }
}

#[derive(Debug, PartialEq)]
pub struct Split {
    pub preview: String,
    pub vo: MpvVo,
    pub names: NamesMode,
    pub cvlc: bool,
    pub wait: f64,
    pub reader: Vec<String>,
    pub player: Vec<String>,
}

fn parse_vo(v: &str) -> std::result::Result<MpvVo, String> {
    match v {
        "auto" => Ok(MpvVo::Auto),
        "kitty" => Ok(MpvVo::Kitty),
        "window" => Ok(MpvVo::Window),
        _ => Err(format!("--vo {v}: expected auto, kitty or window")),
    }
}

fn parse_names(v: &str) -> std::result::Result<NamesMode, String> {
    match v {
        "auto" => Ok(NamesMode::Auto),
        "live" => Ok(NamesMode::Live),
        "after" => Ok(NamesMode::After),
        _ => Err(format!("--names {v}: expected auto, live or after")),
    }
}

/// Sort the arguments after `mpv`/`vlc`:
/// - before the first `--`: viewer options (--preview, --vo, --names, --cvlc, --wait) and reader options
/// - after the first `--`: player options, unchanged
pub fn split_args(tail: &[String]) -> std::result::Result<Split, String> {
    let mut sp = Split { preview: "127.0.0.1:8090".into(), vo: MpvVo::Auto, names: NamesMode::Auto, cvlc: false, wait: 20.0, reader: Vec::new(), player: Vec::new() };
    let sep = tail.iter().position(|a| a == "--");
    let (head, player) = match sep {
        Some(i) => (&tail[..i], &tail[i + 1..]),
        None => (tail, &tail[..0]),
    };
    sp.player = player.to_vec();
    let mut i = 0;
    while i < head.len() {
        let a = &head[i];
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut take_value = |what: &str| -> std::result::Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            if i + 1 < head.len() {
                i += 1;
                return Ok(head[i].clone());
            }
            Err(format!("{what} needs a value"))
        };
        match name {
            "--vo" => sp.vo = parse_vo(&take_value("--vo")?)?,
            "--names" => sp.names = parse_names(&take_value("--names")?)?,
            "--cvlc" => sp.cvlc = true,
            "--wait" => {
                let v = take_value("--wait")?;
                sp.wait = v.parse().map_err(|_| format!("--wait {v}: expected seconds"))?;
            }
            "--preview" => {
                // --preview ADDR, --preview=ADDR, or bare --preview (default address)
                if let Some(v) = &inline {
                    sp.preview = v.clone();
                } else if i + 1 < head.len() && !head[i + 1].starts_with('-') {
                    i += 1;
                    sp.preview = head[i].clone();
                }
            }
            _ => sp.reader.push(a.clone()),
        }
        i += 1;
    }
    Ok(sp)
}

/// Arguments of the preview reader child: `--preview ADDR` plus the reader options.
pub fn reader_args(preview: &str, reader_opts: &[String]) -> Vec<String> {
    let mut v = vec!["--preview".to_string(), preview.to_string()];
    // A user-given --preview inside the reader options would override ours (last wins in clap)
    // and the viewer would wait on the wrong port; drop it.
    let mut i = 0;
    while i < reader_opts.len() {
        let a = &reader_opts[i];
        if a == "--preview" {
            i += 1;
            if i < reader_opts.len() && !reader_opts[i].starts_with('-') {
                i += 1;
            }
            continue;
        }
        if a.starts_with("--preview=") {
            i += 1;
            continue;
        }
        v.push(a.clone());
        i += 1;
    }
    v
}

fn env_nonempty(k: &str) -> bool {
    std::env::var_os(k).map_or(false, |v| !v.is_empty())
}

pub fn in_kitty() -> bool {
    env_nonempty("KITTY_WINDOW_ID") || std::env::var("TERM").map_or(false, |t| t.contains("kitty"))
}

pub fn over_ssh() -> bool {
    env_nonempty("SSH_CONNECTION") || env_nonempty("SSH_TTY")
}

pub fn resolve_vo(vo: MpvVo, kitty: bool) -> MpvVo {
    match vo {
        MpvVo::Auto => {
            if kitty {
                MpvVo::Kitty
            } else {
                MpvVo::Window
            }
        }
        v => v,
    }
}

pub fn stream_url(preview: &str) -> String {
    format!("http://{}/", client_addr(preview))
}

/// Address a local player connects to. A wildcard bind address becomes loopback.
pub fn client_addr(preview: &str) -> String {
    if let Some(port) = preview.strip_prefix("0.0.0.0:") {
        return format!("127.0.0.1:{port}");
    }
    if let Some(port) = preview.strip_prefix("[::]:") {
        return format!("[::1]:{port}");
    }
    preview.to_string()
}

pub fn mpv_args(vo: MpvVo, ssh: bool, url: &str, extra: &[String]) -> Vec<String> {
    let mut v: Vec<String> = vec!["--profile=low-latency".into(), "--demuxer-lavf-format=mpjpeg".into(), "--no-audio".into()];
    match vo {
        MpvVo::Kitty => {
            v.push("--vo=kitty".into());
            if !ssh {
                // shared memory is faster but only works on the local machine
                v.push("--vo-kitty-use-shm=yes".into());
            }
            // alternate screen: kitty returns to its previous contents when mpv exits
            v.push("--vo-kitty-alt-screen=yes".into());
            // no status line or messages over the picture
            v.push("--really-quiet".into());
        }
        _ => {
            v.push("--vo=gpu".into());
        }
    }
    v.push(url.into());
    v.extend(extra.iter().cloned());
    v
}

pub fn vlc_args(url: &str, extra: &[String]) -> Vec<String> {
    let mut v: Vec<String> = vec!["--network-caching=100".into(), "--live-caching=100".into(), "--no-one-instance".into()];
    v.push(url.into());
    v.extend(extra.iter().cloned());
    v
}

pub fn names_after(mode: NamesMode, player: Player, vo: MpvVo) -> bool {
    match mode {
        NamesMode::Live => false,
        NamesMode::After => true,
        NamesMode::Auto => player == Player::Mpv && vo == MpvVo::Kitty,
    }
}

// ------------------------------------------------------------------ port probe

#[derive(Debug, PartialEq, Eq)]
pub enum Probe {
    /// An mtgcat preview answers here
    Mtgcat,
    /// Nothing listens
    Closed,
    /// Something else listens (or answers unlike mtgcat)
    Other(String),
}

/// Ask `GET /view`: the mtgcat preview answers with an HTML page titled "mtgcat".
pub fn probe(addr: &str, timeout: Duration) -> Probe {
    let sock: Option<SocketAddr> = client_addr(addr).to_socket_addrs().ok().and_then(|mut i| i.next());
    let Some(sock) = sock else { return Probe::Other(format!("cannot resolve {addr}")) };
    let mut s = match TcpStream::connect_timeout(&sock, timeout) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Probe::Closed,
        Err(e) => return Probe::Other(e.to_string()),
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    // One write; a server that answers and closes early may reset the connection, so a failed write is
    // not fatal: whatever it sent is still read below.
    let req = format!("GET /view HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let _ = s.write_all(req.as_bytes());
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while buf.len() < 16384 {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    if text.starts_with("HTTP/") && text.contains("<title>mtgcat</title>") {
        Probe::Mtgcat
    } else {
        let first = text.lines().next().unwrap_or("").to_string();
        Probe::Other(if first.is_empty() { "no HTTP answer".into() } else { first })
    }
}

// ------------------------------------------------------------------ terminal

/// The controlling terminal, opened separately so redirection of stdin/stdout does not matter.
struct Term {
    fd: OwnedFd,
    saved: libc::termios,
}

impl Term {
    fn open() -> Option<Term> {
        let fd = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open("/dev/tty").ok()?;
        let fd = OwnedFd::from(fd);
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut t) } != 0 {
            return None;
        }
        Some(Term { fd, saved: t })
    }

    /// Put back the saved settings, leave the alternate screen, show the cursor, delete kitty
    /// images, then discard anything the terminal sent back (replies to mpv's queries).
    fn restore(&self, kitty: bool) {
        let fd = self.fd.as_raw_fd();
        // Leave the alternate screen and delete images while mpv's settings may still apply,
        // then put back the saved settings (canonical mode, echo, signals).
        if kitty {
            if let Ok(f) = self.fd.try_clone() {
                let mut f = std::fs::File::from(f);
                let _ = f.write_all(KITTY_RESET).and_then(|_| f.flush());
            }
        }
        unsafe {
            libc::tcsetattr(fd, libc::TCSANOW, &self.saved);
        }
        // Late replies to mpv's terminal queries can arrive a little after the player is gone.
        std::thread::sleep(Duration::from_millis(200));
        unsafe {
            libc::tcflush(fd, libc::TCIFLUSH);
        }
    }
}

/// Delete all kitty graphics images, leave the alternate screen, show the cursor, reset attributes.
const KITTY_RESET: &[u8] = b"\x1b_Ga=d,d=A\x1b\\\x1b[?1003l\x1b[?1049l\x1b[?25h\x1b[0m\x1b>";

// ------------------------------------------------------------------ children

/// Card names (reader stdout) and reader log lines (reader stderr).
struct Reader {
    child: Child,
    pgid: i32,
    names: Arc<Mutex<Vec<u8>>>,
    logs: Arc<Mutex<Vec<u8>>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// Copy `r` into `sink`, and when `live` is Some, also to stdout (false) or stderr (true).
fn pump<R: Read + Send + 'static>(mut r: R, sink: Arc<Mutex<Vec<u8>>>, live: Option<bool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    match live {
                        Some(true) => {
                            let mut e = std::io::stderr().lock();
                            let _ = e.write_all(&buf[..n]).and_then(|_| e.flush());
                        }
                        Some(false) => {
                            let mut o = std::io::stdout().lock();
                            let _ = o.write_all(&buf[..n]).and_then(|_| o.flush());
                        }
                        None => {}
                    }
                    sink.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            }
        }
    })
}

fn spawn_reader(preview: &str, opts: &[String], hold_names: bool) -> Result<Reader> {
    let exe = std::env::current_exe().context("cannot find the mtgcat executable")?;
    let mut cmd = Command::new(exe);
    cmd.args(reader_args(preview, opts))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Own process group: a Ctrl-C typed in the terminal (sent to the foreground group) does
        // not reach it; the viewer stops it with SIGINT itself, in order.
        .process_group(0);
    // If the viewer is killed outright (SIGKILL), the reader gets SIGINT and restores the camera.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT);
            Ok(())
        });
    }
    let mut child = cmd.spawn().context("cannot start the preview reader")?;
    let pgid = child.id() as i32;
    let names = Arc::new(Mutex::new(Vec::new()));
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut threads = Vec::new();
    if let Some(o) = child.stdout.take() {
        threads.push(pump(o, names.clone(), if hold_names { None } else { Some(false) }));
    }
    if let Some(e) = child.stderr.take() {
        threads.push(pump(e, logs.clone(), if hold_names { None } else { Some(true) }));
    }
    Ok(Reader { child, pgid, names, logs, threads })
}

fn signal_group(pgid: i32, sig: i32) {
    if pgid > 0 {
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}

/// SIGINT the reader (it restores focus/exposure and exits), wait, then SIGTERM/SIGKILL.
fn stop_reader(r: &mut Reader) {
    if matches!(r.child.try_wait(), Ok(Some(_))) {
        return;
    }
    signal_group(r.pgid, libc::SIGINT);
    for (sig, wait) in [(0, 5.0), (libc::SIGTERM, 2.0), (libc::SIGKILL, 2.0)] {
        if sig != 0 {
            signal_group(r.pgid, sig);
        }
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < wait {
            if matches!(r.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = r.child.wait();
}

fn which(prog: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(prog)).find(|p| p.is_file())
}

// ------------------------------------------------------------------ main flow

pub fn run(player: Player, v: ViewerArgs) -> i32 {
    let tail = RAW_TAIL.get().cloned().unwrap_or(v.rest);
    let sp = match split_args(&tail) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mtgcat: {e}");
            return 2;
        }
    };
    match run_inner(player, sp) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("mtgcat: error: {e:#}");
            1
        }
    }
}

fn run_inner(player: Player, sp: Split) -> Result<i32> {
    if sp.reader.iter().any(|a| a == "--input" || a.starts_with("--input=")) {
        eprintln!("mtgcat: --input cannot be combined with the preview; drop it");
        return Ok(2);
    }
    if player == Player::Mpv && sp.cvlc {
        eprintln!("mtgcat: --cvlc only applies to `mtgcat vlc`");
        return Ok(2);
    }
    let pname = match player {
        Player::Mpv => "mpv",
        Player::Vlc if sp.cvlc => "cvlc",
        Player::Vlc => "vlc",
    };
    let Some(prog) = which(pname) else {
        eprintln!("mtgcat: {pname} is not installed (not found in PATH). On Debian/Ubuntu install it with: sudo apt install {}", if pname == "mpv" { "mpv" } else { "vlc" });
        return Ok(1);
    };

    let vo = resolve_vo(sp.vo, in_kitty());
    let kitty_vo = player == Player::Mpv && vo == MpvVo::Kitty;
    let hold = names_after(sp.names, player, vo);
    let url = stream_url(&sp.preview);

    // Signals (Ctrl-C, SIGTERM, SIGHUP) only set a flag; the loop shuts down in order.
    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        let _ = ctrlc::set_handler(move || {
            s.store(true, Ordering::SeqCst);
        });
    }

    // Terminal settings as they are now, before mpv changes them.
    let term = if player == Player::Mpv { Term::open() } else { None };

    // Attach to a running preview, or start one.
    let mut reader: Option<Reader> = None;
    match probe(&sp.preview, Duration::from_millis(700)) {
        Probe::Mtgcat => {
            eprintln!("mtgcat: attaching to the preview already serving {}", sp.preview);
            if !sp.reader.is_empty() {
                eprintln!("mtgcat: note: reader options ({}) are ignored because that preview is already running", sp.reader.join(" "));
            }
        }
        Probe::Other(why) => {
            eprintln!("mtgcat: {} is in use by something that is not an mtgcat preview ({why}); choose another port with --preview 127.0.0.1:PORT", sp.preview);
            return Ok(1);
        }
        Probe::Closed => {
            eprintln!("mtgcat: no preview on {}; starting one", sp.preview);
            reader = Some(spawn_reader(&sp.preview, &sp.reader, hold)?);
        }
    }

    // Wait until the stream answers.
    let t0 = Instant::now();
    loop {
        if probe(&sp.preview, Duration::from_millis(700)) == Probe::Mtgcat {
            break;
        }
        let reader_exit = reader.as_mut().and_then(|r| r.child.try_wait().ok().flatten());
        if let Some(st) = reader_exit {
            let r = reader.as_mut().unwrap();
            for t in r.threads.drain(..) {
                let _ = t.join();
            }
            if hold {
                let _ = std::io::stderr().write_all(&r.logs.lock().unwrap());
            }
            eprintln!("mtgcat: the preview reader stopped before serving ({st})");
            return Ok(st.code().unwrap_or(1));
        }
        if stop.load(Ordering::SeqCst) || t0.elapsed().as_secs_f64() > sp.wait {
            if let Some(r) = &mut reader {
                stop_reader(r);
            }
            if stop.load(Ordering::SeqCst) {
                return Ok(130);
            }
            eprintln!("mtgcat: preview {} did not become reachable within {} s", sp.preview, sp.wait);
            return Ok(1);
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    // Launch the player in our own process group, so it keeps the terminal (keys, kitty) and a
    // Ctrl-C from the terminal reaches it directly.
    let args = match player {
        Player::Mpv => mpv_args(vo, over_ssh(), &url, &sp.player),
        Player::Vlc => vlc_args(&url, &sp.player),
    };
    let mut pcmd = Command::new(&prog);
    pcmd.args(&args);
    if kitty_vo {
        // mpv draws on stdout (kitty graphics); its messages go to stderr, which would land on the
        // picture, so keep them for after the restore. --really-quiet silences them anyway.
        pcmd.stderr(Stdio::piped());
    }
    let mut pc = match pcmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if let Some(t) = &term {
                t.restore(kitty_vo);
            }
            if let Some(r) = &mut reader {
                stop_reader(r);
            }
            eprintln!("mtgcat: cannot start {pname}: {e}");
            return Ok(1);
        }
    };
    let perr_buf = Arc::new(Mutex::new(Vec::new()));
    let perr_thread = pc.stderr.take().map(|e| pump(e, perr_buf.clone(), None));

    let mut signalled: Option<(Instant, u32)> = None;
    let mut reader_gone: Option<String> = None;
    let status = loop {
        if let Ok(Some(st)) = pc.try_wait() {
            break st;
        }
        if stop.load(Ordering::SeqCst) {
            // Escalate only if the player does not leave: SIGTERM after 3 s, SIGKILL after 6 s.
            let waited = signalled.map(|(t, _)| t.elapsed()).unwrap_or_default();
            let level = signalled.map(|(_, n)| n).unwrap_or(0);
            if signalled.is_none() {
                signalled = Some((Instant::now(), 0));
            } else if level == 0 && waited > Duration::from_secs(3) {
                unsafe { libc::kill(pc.id() as i32, libc::SIGTERM) };
                signalled = Some((signalled.unwrap().0, 1));
            } else if level == 1 && waited > Duration::from_secs(6) {
                let _ = pc.kill();
                signalled = Some((signalled.unwrap().0, 2));
            }
        }
        if reader_gone.is_none() {
            if let Some(r) = &mut reader {
                if let Ok(Some(st)) = r.child.try_wait() {
                    // Report after the terminal is restored (kitty).
                    reader_gone = Some(format!("mtgcat: the preview reader stopped ({st}); closing {pname}"));
                    unsafe {
                        libc::kill(pc.id() as i32, libc::SIGINT);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    // Player gone: restore the terminal first, then stop the reader we started.
    if let Some(t) = &term {
        t.restore(kitty_vo);
    }
    if let Some(r) = &mut reader {
        stop_reader(r);
        for t in r.threads.drain(..) {
            let _ = t.join();
        }
    }
    if let Some(t) = perr_thread {
        let _ = t.join();
    }
    if let Some(m) = &reader_gone {
        eprintln!("{m}");
    }
    let perr = perr_buf.lock().unwrap().clone();
    if !perr.is_empty() {
        let _ = std::io::stderr().write_all(&perr);
    }
    if hold {
        if let Some(r) = &reader {
            let logs = r.logs.lock().unwrap().clone();
            let _ = std::io::stderr().write_all(&logs);
            let names = r.names.lock().unwrap().clone();
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(&names).and_then(|_| o.flush());
        }
    }
    use std::os::unix::process::ExitStatusExt;
    let interrupted = stop.load(Ordering::SeqCst) || status.signal() == Some(libc::SIGINT);
    Ok(if interrupted { 130 } else { status.code().unwrap_or(1) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn splits_viewer_reader_and_player_options() {
        let sp = split_args(&v(&["--focus", "30", "--vo", "kitty", "-o", "cards.txt", "--", "--fullscreen", "--vo=gpu"])).unwrap();
        assert_eq!(sp.vo, MpvVo::Kitty);
        assert_eq!(sp.reader, v(&["--focus", "30", "-o", "cards.txt"]));
        assert_eq!(sp.player, v(&["--fullscreen", "--vo=gpu"]));
        assert_eq!(sp.preview, "127.0.0.1:8090");
    }

    #[test]
    fn picture_method_and_set_go_to_the_reader() {
        let sp = split_args(&v(&["--method", "image", "--set", "--link", "--price", "--format", "csv", "-o", "c.csv", "--", "--fullscreen"])).unwrap();
        assert_eq!(sp.reader, v(&["--method", "image", "--set", "--link", "--price", "--format", "csv", "-o", "c.csv"]));
        assert_eq!(sp.player, v(&["--fullscreen"]));
    }

    #[test]
    fn unique_goes_to_the_reader() {
        let sp = split_args(&v(&["--unique", "-o", "cards.txt", "--unique-reset"])).unwrap();
        assert_eq!(sp.reader, v(&["--unique", "-o", "cards.txt", "--unique-reset"]));
    }

    #[test]
    fn multiple_cards_and_price_preview_go_to_the_reader() {
        let sp = split_args(&v(&["--multiple-cards", "--max-cards", "4", "--include-price-preview", "--format", "jsonl"])).unwrap();
        assert_eq!(sp.reader, v(&["--multiple-cards", "--max-cards", "4", "--include-price-preview", "--format", "jsonl"]));
    }

    #[test]
    fn preview_address_forms() {
        assert_eq!(split_args(&v(&["--preview", "127.0.0.1:8095"])).unwrap().preview, "127.0.0.1:8095");
        assert_eq!(split_args(&v(&["--preview=127.0.0.1:8096"])).unwrap().preview, "127.0.0.1:8096");
        let sp = split_args(&v(&["--preview", "--json"])).unwrap();
        assert_eq!(sp.preview, "127.0.0.1:8090");
        assert_eq!(sp.reader, v(&["--json"]));
    }

    #[test]
    fn bad_viewer_values_are_errors() {
        assert!(split_args(&v(&["--vo", "sixel"])).is_err());
        assert!(split_args(&v(&["--names", "later"])).is_err());
        assert!(split_args(&v(&["--wait"])).is_err());
        assert_eq!(split_args(&v(&["--cvlc", "--wait=5"])).map(|s| (s.cvlc, s.wait)), Ok((true, 5.0)));
    }

    #[test]
    fn reader_child_gets_preview_first() {
        assert_eq!(reader_args("127.0.0.1:8090", &v(&["--focus", "30", "--json"])), v(&["--preview", "127.0.0.1:8090", "--focus", "30", "--json"]));
    }

    #[test]
    fn mpv_kitty_and_window_arguments() {
        let k = mpv_args(MpvVo::Kitty, false, "http://127.0.0.1:8090/", &v(&["--frames=5"]));
        assert_eq!(
            k,
            v(&[
                "--profile=low-latency",
                "--demuxer-lavf-format=mpjpeg",
                "--no-audio",
                "--vo=kitty",
                "--vo-kitty-use-shm=yes",
                "--vo-kitty-alt-screen=yes",
                "--really-quiet",
                "http://127.0.0.1:8090/",
                "--frames=5"
            ])
        );
        let ssh = mpv_args(MpvVo::Kitty, true, "u", &[]);
        assert!(!ssh.iter().any(|a| a.contains("use-shm")));
        let w = mpv_args(MpvVo::Window, false, "u", &[]);
        assert!(w.contains(&"--vo=gpu".to_string()));
        assert!(!w.iter().any(|a| a.contains("kitty")));
    }

    #[test]
    fn vlc_arguments_are_low_latency() {
        assert_eq!(vlc_args("http://x/", &v(&["--fullscreen"])), v(&["--network-caching=100", "--live-caching=100", "--no-one-instance", "http://x/", "--fullscreen"]));
    }

    #[test]
    fn auto_vo_and_names() {
        assert_eq!(resolve_vo(MpvVo::Auto, true), MpvVo::Kitty);
        assert_eq!(resolve_vo(MpvVo::Auto, false), MpvVo::Window);
        assert_eq!(resolve_vo(MpvVo::Window, true), MpvVo::Window);
        assert!(names_after(NamesMode::Auto, Player::Mpv, MpvVo::Kitty));
        assert!(!names_after(NamesMode::Auto, Player::Mpv, MpvVo::Window));
        assert!(!names_after(NamesMode::Auto, Player::Vlc, MpvVo::Kitty));
        assert!(!names_after(NamesMode::Live, Player::Mpv, MpvVo::Kitty));
        assert!(names_after(NamesMode::After, Player::Vlc, MpvVo::Window));
    }

    #[test]
    fn wildcard_bind_becomes_loopback() {
        assert_eq!(stream_url("0.0.0.0:8090"), "http://127.0.0.1:8090/");
        assert_eq!(stream_url("127.0.0.1:8090"), "http://127.0.0.1:8090/");
    }

    fn serve_once(reply: &'static [u8]) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let _ = s.write_all(reply);
            }
        });
        addr
    }

    #[test]
    fn probe_recognises_mtgcat_other_and_closed() {
        let a = serve_once(b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n<!doctype html><title>mtgcat</title>");
        assert_eq!(probe(&a, Duration::from_secs(2)), Probe::Mtgcat);
        let b = serve_once(b"HTTP/1.1 404 Not Found\r\nServer: other\r\n\r\n");
        assert!(matches!(probe(&b, Duration::from_secs(2)), Probe::Other(_)));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = l.local_addr().unwrap().to_string();
        drop(l);
        assert_eq!(probe(&closed, Duration::from_millis(500)), Probe::Closed);
    }
}
