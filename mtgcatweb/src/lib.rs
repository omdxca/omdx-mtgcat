// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! mtgcatweb: the phone's browser is the camera. It streams JPEG frames over
//! a WebSocket (HTTPS), and they are written into a v4l2loopback device for
//! mtgcat.

pub mod cli;
pub mod feed;
pub mod gps;
pub mod jpeg;
pub mod library;
pub mod tls;
pub mod web;
