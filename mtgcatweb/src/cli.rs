// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Command-line flags.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;

fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("mtgcatweb");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("mtgcatweb")
}

pub fn default_path(name: &str) -> PathBuf {
    config_dir().join(name)
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or("expected WxH, e.g. 1920x1080")?;
    let w: u32 = w.trim().parse().map_err(|_| "bad width")?;
    let h: u32 = h.trim().parse().map_err(|_| "bad height")?;
    if !(16..=7680).contains(&w) || !(16..=4320).contains(&h) || !w.is_multiple_of(2) {
        return Err("size must be 16..7680 x 16..4320 with an even width (YUYV)".into());
    }
    Ok((w, h))
}

/// Phone browser camera -> HTTPS -> /dev/video10 for mtgcat.
#[derive(Parser, Debug, Clone)]
#[command(name = "mtgcatweb", version, about, long_about = None, after_help = "\
Only one producer can feed a v4l2loopback device at a time: stop the DroidCam
feed first (pkill -f droidcam-feed.sh; pkill -f \"4747/video\").
Then run mtgcat on the device: mtgcat -d /dev/video10 --focus auto")]
pub struct Args {
    /// HTTPS address for the camera page (bind the LAN address, not 0.0.0.0).
    #[arg(long, default_value = "192.168.8.232:8443")]
    pub https: SocketAddr,

    /// Plain-HTTP address that serves only the CA certificate and its install page.
    #[arg(long, default_value = "192.168.8.232:8080")]
    pub http: SocketAddr,

    /// Don't start the plain-HTTP CA server.
    #[arg(long)]
    pub no_http: bool,

    /// URL shown on the CA page for the camera (default: https://<--https>/).
    #[arg(long)]
    pub public_url: Option<String>,

    /// TLS server certificate (PEM chain). Default: ~/.config/mtgcatweb/server.crt
    #[arg(long)]
    pub cert: Option<PathBuf>,

    /// TLS server private key (PEM, mode 0600). Default: ~/.config/mtgcatweb/server.key
    #[arg(long)]
    pub key: Option<PathBuf>,

    /// CA certificate the phone installs (DER or PEM). Default: ~/.config/mtgcatweb/ca.crt
    #[arg(long)]
    pub ca_cert: Option<PathBuf>,

    /// v4l2loopback device to write into.
    #[arg(short, long, default_value = "/dev/video10")]
    pub device: PathBuf,

    /// Fixed output size into the device; frames are scaled and letterboxed to it.
    #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
    pub size: (u32, u32),

    /// Output rate into the device (the last frame is repeated between phone frames).
    #[arg(long, default_value_t = 15.0)]
    pub out_fps: f64,

    /// Seconds without phone frames before the device shows a black frame.
    #[arg(long, default_value_t = 3.0)]
    pub idle: f64,

    /// Open the device at startup instead of on the first phone frame.
    #[arg(long)]
    pub eager: bool,

    /// Don't write to a device at all (test the page and TLS only).
    #[arg(long)]
    pub no_device: bool,

    /// ffmpeg binary.
    #[arg(long, default_value = "ffmpeg")]
    pub ffmpeg: PathBuf,

    /// mtgcat preview server to proxy at /preview/ (mtgcat --preview 127.0.0.1:8090). "off" disables.
    #[arg(long, default_value = "127.0.0.1:8090")]
    pub preview: String,

    /// Largest accepted frame, in MiB.
    #[arg(long, default_value_t = 8)]
    pub max_frame_mib: usize,
}

impl Args {
    pub fn cert_path(&self) -> PathBuf {
        self.cert
            .clone()
            .unwrap_or_else(|| default_path("server.crt"))
    }
    pub fn key_path(&self) -> PathBuf {
        self.key
            .clone()
            .unwrap_or_else(|| default_path("server.key"))
    }
    pub fn ca_path(&self) -> PathBuf {
        self.ca_cert
            .clone()
            .unwrap_or_else(|| default_path("ca.crt"))
    }
    pub fn camera_url(&self) -> String {
        self.public_url
            .clone()
            .unwrap_or_else(|| format!("https://{}/", self.https))
    }
    pub fn preview_base(&self) -> Option<String> {
        match self.preview.trim() {
            "" | "off" | "none" => None,
            p if p.starts_with("http://") => Some(p.trim_end_matches('/').to_string()),
            p => Some(format!("http://{}", p.trim_end_matches('/'))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_bind_lan_not_any() {
        let a = Args::parse_from(["mtgcatweb"]);
        assert_eq!(a.https.to_string(), "192.168.8.232:8443");
        assert_eq!(a.http.to_string(), "192.168.8.232:8080");
        assert!(!a.https.ip().is_unspecified());
        assert_eq!(a.size, (1920, 1080));
        assert_eq!(a.camera_url(), "https://192.168.8.232:8443/");
        assert!(a.cert_path().ends_with("mtgcatweb/server.crt"));
        assert!(a.key_path().ends_with("mtgcatweb/server.key"));
        assert!(a.ca_path().ends_with("mtgcatweb/ca.crt"));
        assert_eq!(a.preview_base().as_deref(), Some("http://127.0.0.1:8090"));
    }

    #[test]
    fn flags_and_sizes() {
        let a = Args::parse_from([
            "mtgcatweb",
            "--https",
            "127.0.0.1:9443",
            "--size",
            "1280x720",
            "--preview",
            "off",
        ]);
        assert_eq!(a.https.port(), 9443);
        assert_eq!(a.size, (1280, 720));
        assert_eq!(a.preview_base(), None);
        assert!(parse_size("1921x1080").is_err());
        assert!(parse_size("big").is_err());
    }
}
