// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Start/stop `mtgcatweb` and poll its existing `/api/status` endpoint.

use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::binaries::find_bin;

/// Main mtgcatweb options the GUI exposes.
#[derive(Clone, Debug)]
pub struct WebSettings {
    pub https: String,
    pub http: String,
    pub no_http: bool,
    pub public_url: String,
    pub device: String,
    pub size: String,
    pub out_fps: f64,
    pub idle: f64,
    pub eager: bool,
    pub no_device: bool,
    pub preview: String,
    pub cert: String,
    pub key: String,
    pub ca_cert: String,
}

impl Default for WebSettings {
    fn default() -> Self {
        let ip = lan_ip().unwrap_or_else(|| "127.0.0.1".into());
        Self {
            https: format!("{ip}:8443"),
            http: format!("{ip}:8080"),
            no_http: false,
            public_url: String::new(),
            device: "/dev/video10".into(),
            size: "1920x1080".into(),
            out_fps: 15.0,
            idle: 3.0,
            eager: false,
            no_device: false,
            preview: "127.0.0.1:8090".into(),
            cert: String::new(),
            key: String::new(),
            ca_cert: String::new(),
        }
    }
}

impl WebSettings {
    pub fn camera_url(&self) -> String {
        if !self.public_url.trim().is_empty() {
            let u = self.public_url.trim();
            if u.ends_with('/') { u.to_string() } else { format!("{u}/") }
        } else {
            format!("https://{}/", self.https)
        }
    }

    pub fn ca_url(&self) -> String {
        format!("http://{}/", self.http)
    }

    pub fn status_url(&self) -> String {
        format!("https://{}/api/status", self.https)
    }

    pub fn args(&self) -> Vec<String> {
        let mut a = vec![
            "--https".into(),
            self.https.clone(),
            "--http".into(),
            self.http.clone(),
            "--device".into(),
            self.device.clone(),
            "--size".into(),
            self.size.clone(),
            "--out-fps".into(),
            format!("{}", self.out_fps),
            "--idle".into(),
            format!("{}", self.idle),
            "--preview".into(),
            self.preview.clone(),
        ];
        if self.no_http {
            a.push("--no-http".into());
        }
        if !self.public_url.trim().is_empty() {
            a.push("--public-url".into());
            a.push(self.public_url.trim().to_string());
        }
        if self.eager {
            a.push("--eager".into());
        }
        if self.no_device {
            a.push("--no-device".into());
        }
        if !self.cert.trim().is_empty() {
            a.push("--cert".into());
            a.push(self.cert.clone());
        }
        if !self.key.trim().is_empty() {
            a.push("--key".into());
            a.push(self.key.clone());
        }
        if !self.ca_cert.trim().is_empty() {
            a.push("--ca-cert".into());
            a.push(self.ca_cert.clone());
        }
        a
    }
}

/// Best-effort LAN IPv4 (the address a phone on the same network would use).
pub fn lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebStatus {
    #[serde(default)]
    pub clients: usize,
    #[serde(default)]
    pub fps_in: f64,
    #[serde(default)]
    pub frames_in: u64,
    #[serde(default)]
    pub frames_out: u64,
    #[serde(default)]
    pub rejected: u64,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub last_frame_age_ms: Option<u64>,
    #[serde(default)]
    pub sink: String,
    #[serde(default)]
    pub uptime_s: u64,
}

pub fn fetch_status(url: &str) -> Result<WebStatus> {
    let client = reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(2))
        .build()?;
    let st = client.get(url).send().context("GET /api/status")?.error_for_status()?;
    Ok(st.json()?)
}

pub struct WebSession {
    child: Child,
    pub rx: Receiver<String>,
}

impl WebSession {
    pub fn start(settings: &WebSettings) -> Result<Self> {
        let bin = find_bin("mtgcatweb").context("mtgcatweb binary not found (build it, install the .deb, or set MTGCATWEB_BIN)")?;
        let mut child = Command::new(&bin)
            .args(settings.args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("start {}", bin.display()))?;
        let stdout = child.stdout.take().context("stdout")?;
        let stderr = child.stderr.take().context("stderr")?;
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = tx2.send(line);
            }
        });
        Ok(Self { child, rx })
    }

    pub fn poll_exit(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(st)) => Some(st.code().unwrap_or(1)),
            _ => None,
        }
    }

    pub fn stop(&mut self) {
        let pid = self.child.id() as i32;
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
        let start = std::time::Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if start.elapsed() > Duration::from_secs(4) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    }
}

impl Drop for WebSession {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_urls_and_args() {
        let s = WebSettings {
            https: "192.168.8.232:8443".into(),
            http: "192.168.8.232:8080".into(),
            ..Default::default()
        };
        assert_eq!(s.camera_url(), "https://192.168.8.232:8443/");
        assert_eq!(s.ca_url(), "http://192.168.8.232:8080/");
        assert_eq!(s.status_url(), "https://192.168.8.232:8443/api/status");
        let a = s.args().join(" ");
        assert!(a.contains("--https 192.168.8.232:8443"));
        assert!(a.contains("--device /dev/video10"));
        assert!(!a.contains("--no-device"));
    }

    #[test]
    fn public_url_gets_a_trailing_slash() {
        let s = WebSettings { public_url: "https://buzz.local:8443".into(), ..Default::default() };
        assert_eq!(s.camera_url(), "https://buzz.local:8443/");
    }
}
