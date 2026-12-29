// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Start and stop the `mtgcat` process the scanner GUI drives.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use anyhow::{bail, Context, Result};

use crate::binaries::find_bin;
use crate::events::{parse_jsonl_line, CardRow};
use crate::settings::ScanSettings;

pub enum ScanMsg {
    Card(CardRow),
    Log(String),
    Exit(i32),
}

pub struct ScanSession {
    child: Child,
    pub preview_addr: String,
    pub rx: Receiver<ScanMsg>,
}

impl ScanSession {
    pub fn start(settings: &ScanSettings, preview_addr: String) -> Result<Self> {
        let bin = find_bin("mtgcat").context("mtgcat binary not found (build it, install the .deb, or set MTGCAT_BIN)")?;
        let args = settings.mtgcat_args(&preview_addr);
        let mut child = Command::new(&bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("start {}", bin.display()))?;
        let stdout = child.stdout.take().context("mtgcat stdout")?;
        let stderr = child.stderr.take().context("mtgcat stderr")?;
        let (tx, rx) = mpsc::channel();
        let tx_out = tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(row) = parse_jsonl_line(&line) {
                    let _ = tx_out.send(ScanMsg::Card(row));
                } else if !line.trim().is_empty() {
                    let _ = tx_out.send(ScanMsg::Log(line));
                }
            }
        });
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                let _ = tx.send(ScanMsg::Log(line));
            }
        });
        Ok(Self { child, preview_addr, rx })
    }

    pub fn poll_exit(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(st)) => Some(st.code().unwrap_or(1)),
            _ => None,
        }
    }

    /// SIGINT so mtgcat restores camera focus/exposure, then wait.
    pub fn stop(&mut self) {
        let pid = self.child.id() as i32;
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
        let start = std::time::Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if start.elapsed() > std::time::Duration::from_secs(4) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
                Ok(None) => thread::sleep(std::time::Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    }
}

impl Drop for ScanSession {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.stop();
        }
    }
}

/// Apply focus while the camera is idle (`mtgcat camera --focus`).
pub fn apply_focus(device: &str, focus: &str) -> Result<String> {
    let bin = find_bin("mtgcat").context("mtgcat binary not found")?;
    let o = Command::new(bin)
        .args(["camera", "-d", device, "--focus", focus])
        .output()
        .context("mtgcat camera")?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if !o.status.success() {
        bail!("{}", text.trim());
    }
    Ok(text)
}

/// `mtgcat data update` for the empty-catalog case.
pub fn data_update() -> Result<String> {
    let bin = find_bin("mtgcat").context("mtgcat binary not found")?;
    let o = Command::new(bin).args(["data", "update"]).output()?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if !o.status.success() {
        bail!("{}", text.trim());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ScanSettings;

    #[test]
    fn start_fails_cleanly_when_binary_is_missing() {
        std::env::set_var("MTGCAT_BIN", "/no/such/mtgcat-binary");
        let s = ScanSettings { device: "/dev/video0".into(), ..Default::default() };
        let err = ScanSession::start(&s, "127.0.0.1:9".into()).err().unwrap();
        std::env::remove_var("MTGCAT_BIN");
        let msg = format!("{err:#}");
        assert!(msg.contains("mtgcat") || msg.contains("No such file") || msg.contains("not found"), "{msg}");
    }
}
