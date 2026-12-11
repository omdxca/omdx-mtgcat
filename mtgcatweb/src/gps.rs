// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! GPS fixes sent by the phone page (opt-in "Collect GPS"). The latest fix
//! is kept here and reported under "gps" in /api/status.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A fix as the browser reports it (GeolocationCoordinates).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct GpsInput {
    /// Required unless `clear` is true.
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub accuracy_m: Option<f64>,
    #[serde(default)]
    pub altitude_m: Option<f64>,
    #[serde(default)]
    pub heading: Option<f64>,
    #[serde(default)]
    pub speed: Option<f64>,
    /// Browser timestamp (Position.timestamp), ms since the epoch.
    #[serde(default)]
    pub ts_ms: Option<f64>,
    /// `{"clear": true}` forgets the stored fix (the page stopped collecting).
    #[serde(default)]
    pub clear: bool,
}

/// The stored fix.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GpsFix {
    pub lat: f64,
    pub lon: f64,
    pub accuracy_m: Option<f64>,
    pub altitude_m: Option<f64>,
    pub heading: Option<f64>,
    pub speed: Option<f64>,
    pub ts_ms: Option<f64>,
    /// When mtgcatweb received it, seconds since the epoch.
    pub received_at_s: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GpsError {
    BadJson(String),
    OutOfRange(&'static str),
}

impl std::fmt::Display for GpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpsError::BadJson(e) => write!(f, "bad GPS JSON: {e}"),
            GpsError::OutOfRange(what) => write!(f, "GPS {what} out of range"),
        }
    }
}

impl std::error::Error for GpsError {}

/// Result of handling one GPS message.
#[derive(Debug, PartialEq)]
pub enum GpsUpdate {
    Stored(GpsFix),
    Cleared,
}

fn finite(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite())
}

/// Parse and validate a GPS message.
pub fn parse(body: &[u8]) -> Result<GpsInput, GpsError> {
    let g: GpsInput = serde_json::from_slice(body).map_err(|e| GpsError::BadJson(e.to_string()))?;
    if g.clear {
        return Ok(g);
    }
    match g.lat {
        Some(v) if v.is_finite() && (-90.0..=90.0).contains(&v) => {}
        Some(_) => return Err(GpsError::OutOfRange("lat")),
        None => return Err(GpsError::BadJson("missing field `lat`".into())),
    }
    match g.lon {
        Some(v) if v.is_finite() && (-180.0..=180.0).contains(&v) => {}
        Some(_) => return Err(GpsError::OutOfRange("lon")),
        None => return Err(GpsError::BadJson("missing field `lon`".into())),
    }
    if g.accuracy_m.is_some_and(|a| a.is_finite() && a < 0.0) {
        return Err(GpsError::OutOfRange("accuracy_m"));
    }
    Ok(g)
}

pub fn now_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Holds the latest fix.
#[derive(Default)]
pub struct GpsStore {
    fix: Mutex<Option<GpsFix>>,
}

impl GpsStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<GpsFix>> {
        self.fix.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Parse a message and store or clear the fix.
    pub fn handle(&self, body: &[u8]) -> Result<GpsUpdate, GpsError> {
        let g = parse(body)?;
        if g.clear {
            *self.lock() = None;
            return Ok(GpsUpdate::Cleared);
        }
        let fix = GpsFix {
            lat: g.lat.expect("validated"),
            lon: g.lon.expect("validated"),
            accuracy_m: finite(g.accuracy_m),
            altitude_m: finite(g.altitude_m),
            heading: finite(g.heading),
            speed: finite(g.speed),
            ts_ms: finite(g.ts_ms),
            received_at_s: (now_s() * 1000.0).round() / 1000.0,
        };
        *self.lock() = Some(fix.clone());
        Ok(GpsUpdate::Stored(fix))
    }

    pub fn clear(&self) {
        *self.lock() = None;
    }

    pub fn latest(&self) -> Option<GpsFix> {
        self.lock().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_full_fix() {
        let s = GpsStore::new();
        assert!(s.latest().is_none());
        let u = s
            .handle(br#"{"lat":44.6488,"lon":-63.5752,"accuracy_m":8.5,"altitude_m":20,"heading":90,"speed":1.2,"ts_ms":1797000000000}"#)
            .unwrap();
        let GpsUpdate::Stored(f) = u else {
            panic!("not stored")
        };
        assert_eq!((f.lat, f.lon, f.accuracy_m), (44.6488, -63.5752, Some(8.5)));
        assert_eq!(
            (f.altitude_m, f.heading, f.speed),
            (Some(20.0), Some(90.0), Some(1.2))
        );
        assert_eq!(f.ts_ms, Some(1_797_000_000_000.0));
        assert!(f.received_at_s > 1_700_000_000.0);
        assert_eq!(s.latest(), Some(f));
    }

    #[test]
    fn optional_fields_and_nulls() {
        let s = GpsStore::new();
        s.handle(br#"{"lat":1,"lon":2,"altitude_m":null,"heading":null,"speed":null}"#)
            .unwrap();
        let f = s.latest().unwrap();
        assert_eq!(
            (f.accuracy_m, f.altitude_m, f.heading, f.speed, f.ts_ms),
            (None, None, None, None, None)
        );
    }

    #[test]
    fn rejects_bad_input() {
        let s = GpsStore::new();
        assert!(matches!(s.handle(b"nope"), Err(GpsError::BadJson(_))));
        assert_eq!(
            s.handle(br#"{"lat":91,"lon":0}"#),
            Err(GpsError::OutOfRange("lat"))
        );
        assert_eq!(
            s.handle(br#"{"lat":0,"lon":-181}"#),
            Err(GpsError::OutOfRange("lon"))
        );
        assert_eq!(
            s.handle(br#"{"lat":0,"lon":0,"accuracy_m":-1}"#),
            Err(GpsError::OutOfRange("accuracy_m"))
        );
        assert!(s.latest().is_none());
    }

    #[test]
    fn clear_forgets_fix() {
        let s = GpsStore::new();
        s.handle(br#"{"lat":1,"lon":2}"#).unwrap();
        assert_eq!(s.handle(br#"{"clear":true}"#), Ok(GpsUpdate::Cleared));
        assert!(s.latest().is_none());
        s.handle(br#"{"lat":1,"lon":2}"#).unwrap();
        s.clear();
        assert!(s.latest().is_none());
    }
}
