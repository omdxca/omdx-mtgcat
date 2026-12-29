// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! V4L2 camera list for the device picker, including the mtgcatweb loopback.

use std::path::Path;
use std::process::Command;

use crate::binaries::find_bin;

/// One capture device shown in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub label: String,
}

/// Phone-camera loopback written by mtgcatweb.
pub const VIDEO10: &str = "/dev/video10";

/// List cameras. Prefer `mtgcat devices`; always include `/dev/video10` so the
/// phone feed can be selected even when the node is not present yet.
pub fn list_devices() -> Vec<Device> {
    let mut out = Vec::new();
    if let Some(bin) = find_bin("mtgcat") {
        if let Ok(o) = Command::new(bin).arg("devices").output() {
            let text = String::from_utf8_lossy(&o.stdout);
            for line in text.lines() {
                if line.starts_with("default:") {
                    continue;
                }
                let mut parts = line.split('\t');
                let Some(path) = parts.next().filter(|p| p.starts_with("/dev/")) else {
                    continue;
                };
                let card = parts.next().unwrap_or("").trim();
                let label = if card.is_empty() || card.starts_with("(cannot open") {
                    path.to_string()
                } else {
                    format!("{path}  {card}")
                };
                out.push(Device { path: path.to_string(), label });
            }
        }
    }
    if out.is_empty() {
        out.extend(scan_dev_nodes());
    }
    ensure_video10(&mut out);
    out
}

fn scan_dev_nodes() -> Vec<Device> {
    let mut nodes: Vec<String> = std::fs::read_dir("/dev")
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path().to_string_lossy().into_owned())
                .filter(|p| p.starts_with("/dev/video"))
                .collect()
        })
        .unwrap_or_default();
    nodes.sort();
    nodes
        .into_iter()
        .map(|path| Device { label: path.clone(), path })
        .collect()
}

fn ensure_video10(out: &mut Vec<Device>) {
    if out.iter().any(|d| d.path == VIDEO10) {
        return;
    }
    let present = Path::new(VIDEO10).exists();
    let label = if present {
        format!("{VIDEO10}  mtgcatweb phone camera")
    } else {
        format!("{VIDEO10}  mtgcatweb phone camera (not present yet)")
    };
    out.push(Device { path: VIDEO10.into(), label });
}

/// Default device: first listed camera that is not the loopback, else video10.
pub fn default_device(devs: &[Device]) -> String {
    devs.iter()
        .find(|d| d.path != VIDEO10)
        .or_else(|| devs.first())
        .map(|d| d.path.clone())
        .unwrap_or_else(|| "/dev/video0".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video10_is_always_listed() {
        let mut devs = vec![Device { path: "/dev/video0".into(), label: "cam".into() }];
        ensure_video10(&mut devs);
        assert!(devs.iter().any(|d| d.path == VIDEO10));
        ensure_video10(&mut devs);
        assert_eq!(devs.iter().filter(|d| d.path == VIDEO10).count(), 1);
    }

    #[test]
    fn default_prefers_a_real_camera() {
        let devs = vec![
            Device { path: VIDEO10.into(), label: "loop".into() },
            Device { path: "/dev/video0".into(), label: "usb".into() },
        ];
        assert_eq!(default_device(&devs), "/dev/video0");
    }
}
