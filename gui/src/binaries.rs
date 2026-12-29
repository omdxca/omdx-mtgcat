// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Locate the `mtgcat` and `mtgcatweb` binaries the GUI drives.

use std::env;
use std::path::{Path, PathBuf};

/// Find `name` (`mtgcat` or `mtgcatweb`).
///
/// Order: `$MTGCAT_BIN` / `$MTGCATWEB_BIN`, a sibling of this GUI binary,
/// `PATH`, then the repo's debug/release build directories.
pub fn find_bin(name: &str) -> Option<PathBuf> {
    let env_key = match name {
        "mtgcat" => "MTGCAT_BIN",
        "mtgcatweb" => "MTGCATWEB_BIN",
        _ => "",
    };
    if !env_key.is_empty() {
        if let Some(p) = env::var_os(env_key).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(p);
            return is_exec(&p).then_some(p);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(name);
            if is_exec(&sibling) {
                return Some(sibling);
            }
        }
    }
    if let Some(p) = find_on_path(name) {
        return Some(p);
    }
    for cand in repo_candidates(name) {
        if is_exec(&cand) {
            return Some(cand);
        }
    }
    None
}

fn is_exec(p: &Path) -> bool {
    p.is_file()
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let cand = dir.join(name);
        if is_exec(&cand) {
            return Some(cand);
        }
    }
    None
}

fn repo_candidates(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match name {
        "mtgcat" => {
            out.push(cwd.join("target/release/mtgcat"));
            out.push(cwd.join("target/debug/mtgcat"));
            out.push(cwd.join("../target/release/mtgcat"));
            out.push(cwd.join("../target/debug/mtgcat"));
        }
        "mtgcatweb" => {
            out.push(cwd.join("mtgcatweb/target/release/mtgcatweb"));
            out.push(cwd.join("mtgcatweb/target/debug/mtgcatweb"));
            out.push(cwd.join("../mtgcatweb/target/release/mtgcatweb"));
            out.push(cwd.join("../mtgcatweb/target/debug/mtgcatweb"));
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_wins_when_the_file_exists() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("mtgcat");
        std::fs::write(&fake, b"#!/bin/sh\n").unwrap();
        std::env::set_var("MTGCAT_BIN", &fake);
        let found = find_bin("mtgcat");
        std::env::remove_var("MTGCAT_BIN");
        assert_eq!(found.as_deref(), Some(fake.as_path()));
    }
}
