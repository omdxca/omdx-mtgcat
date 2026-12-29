// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Shared logic for the mtgcat and mtgcatweb desktop GUIs.
//!
//! The GUIs drive the existing `mtgcat` and `mtgcatweb` binaries (CLI flags,
//! JSONL/YAML output, the MJPEG preview, `/api/status`). Recognition, pricing
//! and the phone-camera feed stay in those programs.

pub mod binaries;
pub mod devices;
pub mod events;
pub mod preview;
pub mod qr;
pub mod scan;
pub mod settings;
pub mod ui_scan;
pub mod ui_web;
pub mod webctl;
pub mod yaml;

pub const APP_SCAN_ID: &str = "ca.omdx.mtgcat";
pub const APP_WEB_ID: &str = "ca.omdx.mtgcatweb";
