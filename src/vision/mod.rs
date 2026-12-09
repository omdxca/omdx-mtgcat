// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Image side of the pipeline: card detection, perspective warp, title crop,
//! quality gating (sharpness, glare, brightness) and appearance hashing.

pub mod detect;
pub mod hash;
pub mod quality;
pub mod warp;

/// Four corners in frame pixel coordinates, ordered TL, TR, BR, BL (portrait card).
pub type Quad = [(f32, f32); 4];
