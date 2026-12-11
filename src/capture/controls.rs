// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Camera controls (focus, exposure, ...) through V4L2, from Rust, so
//! `v4l2-ctl` is not needed. Controls can be changed while the capture
//! stream runs (they use their own file handle). Everything mtgcat changes is
//! remembered and put back on exit, also after a second Ctrl-C.

use anyhow::{anyhow, bail, Result};
use std::sync::Mutex;
use v4l::control::{Control, Description, Flags, Type, Value};
use v4l::Device;

pub const CID_EXPOSURE_AUTO: u32 = 0x009a_0901;
pub const CID_EXPOSURE_ABSOLUTE: u32 = 0x009a_0902;
pub const CID_EXPOSURE_AUTO_PRIORITY: u32 = 0x009a_0903;
pub const CID_FOCUS_ABSOLUTE: u32 = 0x009a_090a;
pub const CID_FOCUS_AUTO: u32 = 0x009a_090c;
/// V4L2_EXPOSURE_MANUAL / V4L2_EXPOSURE_APERTURE_PRIORITY (what UVC cameras call "auto")
pub const EXPOSURE_MANUAL: i64 = 1;
pub const EXPOSURE_APERTURE_PRIORITY: i64 = 3;

/// (device path, [(control id, previous value)]) for the exit-time restore.
static SAVED: Mutex<Option<(String, Vec<(u32, i64)>)>> = Mutex::new(None);

pub struct Cam {
    dev: Device,
    path: String,
    descs: Vec<Description>,
}

fn value_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Boolean(b) => Some(*b as i64),
        _ => None,
    }
}

impl Cam {
    pub fn open(path: &str) -> Result<Cam> {
        let dev = Device::with_path(path).map_err(|e| anyhow!("cannot open {path}: {e}"))?;
        let descs = dev.query_controls().map_err(|e| anyhow!("cannot list controls of {path}: {e}"))?;
        Ok(Cam { dev, path: path.to_string(), descs })
    }

    pub fn descriptions(&self) -> &[Description] {
        &self.descs
    }

    pub fn desc(&self, id: u32) -> Option<&Description> {
        self.descs.iter().find(|d| d.id == id && !d.flags.contains(Flags::DISABLED))
    }

    pub fn has(&self, id: u32) -> bool {
        self.desc(id).is_some()
    }

    pub fn get(&self, id: u32) -> Option<i64> {
        self.dev.control(id).ok().and_then(|c| value_i64(&c.value))
    }

    /// Set a control, remembering its first value for `restore`.
    pub fn set(&self, id: u32, val: i64) -> Result<()> {
        let d = self.desc(id).ok_or_else(|| anyhow!("{} has no control {id:#x}", self.path))?;
        let val = clamp_to(d, val);
        let value = if d.typ == Type::Boolean { Value::Boolean(val != 0) } else { Value::Integer(val) };
        if let Some(prev) = self.get(id) {
            self.save_prev(id, prev);
        }
        self.dev.set_control(Control { id, value }).map_err(|e| anyhow!("setting {} to {val}: {e}", d.name))
    }

    fn save_prev(&self, id: u32, prev: i64) {
        let mut g = SAVED.lock().unwrap();
        let e = g.get_or_insert_with(|| (self.path.clone(), Vec::new()));
        if !e.1.iter().any(|(i, _)| *i == id) {
            e.1.push((id, prev));
        }
    }

    /// Record the current values to restore on exit. Call this BEFORE the
    /// capture stream starts: this camera (and its driver) flips autofocus off
    /// and the lens to its far end when a stream starts, so a value read
    /// afterwards is not what the user had.
    pub fn remember(&self, ids: &[u32]) {
        for &id in ids {
            if self.has(id) {
                if let Some(v) = self.get(id) {
                    self.save_prev(id, v);
                }
            }
        }
    }

    /// Set a control without remembering it for the exit-time restore (putting back a value the
    /// driver changed on a stream restart, `--hires-still`).
    pub fn set_untracked(&self, id: u32, val: i64) -> Result<()> {
        let d = self.desc(id).ok_or_else(|| anyhow!("{} has no control {id:#x}", self.path))?;
        let value = if d.typ == Type::Boolean { Value::Boolean(val != 0) } else { Value::Integer(clamp_to(d, val)) };
        self.dev.set_control(Control { id, value }).map_err(|e| anyhow!("setting {} to {val}: {e}", d.name))
    }

    /// Current value of every control a user can set (integer, boolean, menu; not read-only,
    /// inactive or disabled), for putting them back after a stream restart.
    pub fn snapshot(&self) -> Vec<CtrlValue> {
        self.descs
            .iter()
            .filter(|d| matches!(d.typ, Type::Integer | Type::Boolean | Type::Menu | Type::IntegerMenu))
            .filter(|d| !d.flags.intersects(Flags::READ_ONLY | Flags::INACTIVE | Flags::DISABLED | Flags::GRABBED | Flags::VOLATILE))
            .filter_map(|d| self.get(d.id).map(|v| CtrlValue { id: d.id, value: v, mode: d.typ != Type::Integer }))
            .collect()
    }

    /// Put back the values in `before` that differ now. Returns the (id, from, to) changes made.
    pub fn restore_changed(&self, before: &[CtrlValue]) -> Vec<(u32, i64, i64)> {
        let now: Vec<CtrlValue> = before.iter().filter_map(|c| self.get(c.id).map(|v| CtrlValue { value: v, ..*c })).collect();
        let mut done = Vec::new();
        for (id, v) in restore_plan(before, &now) {
            let cur = now.iter().find(|c| c.id == id).map_or(v, |c| c.value);
            if self.set_untracked(id, v).is_ok() {
                done.push((id, cur, v));
            }
        }
        done
    }

    /// Focus range of the camera, if it has manual focus: (min, max, step).
    pub fn focus_range(&self) -> Option<(i64, i64, i64)> {
        self.desc(CID_FOCUS_ABSOLUTE).map(|d| (d.minimum, d.maximum, d.step.max(1) as i64))
    }
}

/// One control's value in a [`Cam::snapshot`]. `mode`: a switch or menu (auto focus, auto
/// exposure, ...), put back before the plain numbers so a manual value is not refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtrlValue {
    pub id: u32,
    pub value: i64,
    pub mode: bool,
}

/// What to set to get from `now` back to `before`: the controls whose value differs, switches and
/// menus first (focus_automatic_continuous before focus_absolute), then in snapshot order.
pub fn restore_plan(before: &[CtrlValue], now: &[CtrlValue]) -> Vec<(u32, i64)> {
    let differs = |c: &&CtrlValue| now.iter().find(|n| n.id == c.id).map_or(true, |n| n.value != c.value);
    let modes = before.iter().filter(|c| c.mode).filter(differs);
    let values = before.iter().filter(|c| !c.mode).filter(differs);
    modes.chain(values).map(|c| (c.id, c.value)).collect()
}

fn clamp_to(d: &Description, v: i64) -> i64 {
    let v = v.clamp(d.minimum, d.maximum);
    if d.step > 1 && d.typ == Type::Integer {
        d.minimum + ((v - d.minimum) as f64 / d.step as f64).round() as i64 * d.step as i64
    } else {
        v
    }
}

/// Put every control mtgcat changed back to its previous value. Safe to call
/// several times and from the Ctrl-C handler. Later changes are undone first
/// (the focus position is restored before autofocus is switched back on).
pub fn restore_saved() {
    let Some((path, list)) = SAVED.lock().unwrap().take() else { return };
    let Ok(dev) = Device::with_path(&path) else { return };
    for (id, v) in list.into_iter().rev() {
        let is_bool = dev.query_controls().ok().and_then(|c| c.into_iter().find(|d| d.id == id)).map_or(false, |d| d.typ == Type::Boolean);
        let value = if is_bool { Value::Boolean(v != 0) } else { Value::Integer(v) };
        let _ = dev.set_control(Control { id, value });
    }
}

pub fn forget_saved() {
    *SAVED.lock().unwrap() = None;
}

/// The controls mtgcat may change (remembered before streaming).
pub const MANAGED: [u32; 5] = [CID_FOCUS_AUTO, CID_FOCUS_ABSOLUTE, CID_EXPOSURE_AUTO, CID_EXPOSURE_ABSOLUTE, CID_EXPOSURE_AUTO_PRIORITY];

/// Restores on drop (normal exit and error paths).
pub struct RestoreGuard;
impl Drop for RestoreGuard {
    fn drop(&mut self) {
        restore_saved();
    }
}

fn kind(t: Type) -> &'static str {
    match t {
        Type::Integer => "int",
        Type::Boolean => "bool",
        Type::Menu | Type::IntegerMenu => "menu",
        Type::Button => "button",
        Type::Integer64 => "int64",
        Type::String => "string",
        _ => "other",
    }
}

/// Human-readable control table (what `mtgcat camera` prints).
pub fn describe(cam: &Cam) -> String {
    let mut out = String::new();
    for d in cam.descriptions() {
        if d.typ == Type::CtrlClass {
            out.push_str(&format!("\n[{}]\n", d.name));
            continue;
        }
        let cur = cam.get(d.id).map_or("?".to_string(), |v| v.to_string());
        let mut flags = Vec::new();
        for (f, n) in [(Flags::INACTIVE, "inactive"), (Flags::READ_ONLY, "read-only"), (Flags::GRABBED, "grabbed"), (Flags::DISABLED, "disabled"), (Flags::VOLATILE, "volatile")] {
            if d.flags.contains(f) {
                flags.push(n);
            }
        }
        let range = match d.typ {
            Type::Boolean | Type::Menu | Type::IntegerMenu => format!("default={}", d.default),
            Type::Button => String::new(),
            _ => format!("min={} max={} step={} default={}", d.minimum, d.maximum, d.step, d.default),
        };
        out.push_str(&format!("  {:<34} {:#010x} {:<6} {} value={}", d.name.to_lowercase().replace(' ', "_").replace(',', ""), d.id, kind(d.typ), range, cur));
        if !flags.is_empty() {
            out.push_str(&format!(" ({})", flags.join(", ")));
        }
        out.push('\n');
        if let Some(items) = &d.items {
            for (i, it) in items {
                out.push_str(&format!("      {i}: {it}\n"));
            }
        }
    }
    out
}

/// `mtgcat camera --focus auto|N` / `--exposure auto|N`: set controls and leave them.
pub fn apply_persistent(cam: &Cam, focus: Option<&str>, exposure: Option<&str>) -> Result<Vec<String>> {
    let mut done = Vec::new();
    if let Some(f) = focus {
        match f {
            "auto" => {
                cam.set(CID_FOCUS_AUTO, 1)?;
                done.push("focus: continuous autofocus on".into());
            }
            n => {
                let v: i64 = n.parse().map_err(|_| anyhow!("--focus takes auto or a number, not {n:?}"))?;
                cam.set(CID_FOCUS_AUTO, 0)?;
                cam.set(CID_FOCUS_ABSOLUTE, v)?;
                done.push(format!("focus: autofocus off, focus_absolute {}", cam.get(CID_FOCUS_ABSOLUTE).unwrap_or(v)));
            }
        }
    }
    if let Some(e) = exposure {
        done.extend(apply_exposure(cam, e)?);
    }
    // These were requested explicitly: do not undo them at exit.
    *SAVED.lock().unwrap() = None;
    Ok(done)
}

pub fn apply_exposure(cam: &Cam, e: &str) -> Result<Vec<String>> {
    if !cam.has(CID_EXPOSURE_AUTO) {
        bail!("this camera has no exposure control");
    }
    match e {
        "auto" => {
            cam.set(CID_EXPOSURE_AUTO, EXPOSURE_APERTURE_PRIORITY)?;
            Ok(vec!["exposure: automatic".into()])
        }
        n => {
            let v: i64 = n.parse().map_err(|_| anyhow!("--exposure takes auto or a number, not {n:?}"))?;
            cam.set(CID_EXPOSURE_AUTO, EXPOSURE_MANUAL)?;
            cam.set(CID_EXPOSURE_ABSOLUTE, v)?;
            // Keep the frame rate steady: a dim scene must not slow the camera to a blur.
            if cam.has(CID_EXPOSURE_AUTO_PRIORITY) {
                let _ = cam.set(CID_EXPOSURE_AUTO_PRIORITY, 0);
            }
            Ok(vec![format!("exposure: manual, exposure_time_absolute {}", cam.get(CID_EXPOSURE_ABSOLUTE).unwrap_or(v))])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(min: i64, max: i64, step: u64) -> Description {
        Description {
            id: CID_FOCUS_ABSOLUTE,
            typ: Type::Integer,
            name: "Focus, Absolute".into(),
            minimum: min,
            maximum: max,
            step,
            default: 0,
            flags: Flags::empty(),
            items: None,
        }
    }

    #[test]
    fn values_snap_to_range_and_step() {
        let d = desc(0, 250, 5);
        assert_eq!(clamp_to(&d, 137), 135);
        assert_eq!(clamp_to(&d, 138), 140);
        assert_eq!(clamp_to(&d, -20), 0);
        assert_eq!(clamp_to(&d, 999), 250);
        assert_eq!(clamp_to(&desc(3, 2047, 1), 1), 3);
    }

    #[test]
    fn restore_plan_puts_back_changed_values_switches_first() {
        let c = |id, value, mode| CtrlValue { id, value, mode };
        // what the C920 does on a stream restart: autofocus off, lens to the far end
        let before = [c(CID_FOCUS_ABSOLUTE, 135, false), c(CID_FOCUS_AUTO, 0, true), c(0x009a_090d, 120, false), c(CID_EXPOSURE_AUTO, 3, true)];
        let now = [c(CID_FOCUS_ABSOLUTE, 0, false), c(CID_FOCUS_AUTO, 0, true), c(0x009a_090d, 120, false), c(CID_EXPOSURE_AUTO, 3, true)];
        assert_eq!(restore_plan(&before, &now), vec![(CID_FOCUS_ABSOLUTE, 135)], "only what changed");
        let now2 = [c(CID_FOCUS_ABSOLUTE, 0, false), c(CID_FOCUS_AUTO, 1, true), c(0x009a_090d, 100, false), c(CID_EXPOSURE_AUTO, 1, true)];
        assert_eq!(restore_plan(&before, &now2), vec![(CID_FOCUS_AUTO, 0), (CID_EXPOSURE_AUTO, 3), (CID_FOCUS_ABSOLUTE, 135), (0x009a_090d, 120)], "switches before values");
        assert!(restore_plan(&before, &before).is_empty());
        assert_eq!(restore_plan(&before[..1], &[]), vec![(CID_FOCUS_ABSOLUTE, 135)], "unreadable now: set it");
    }

    #[test]
    fn value_conversion() {
        assert_eq!(value_i64(&Value::Boolean(true)), Some(1));
        assert_eq!(value_i64(&Value::Integer(-4)), Some(-4));
        assert_eq!(value_i64(&Value::None), None);
    }
}
