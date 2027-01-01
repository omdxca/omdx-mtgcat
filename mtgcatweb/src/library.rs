// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Save a phone library YAML next to mtgcat's scans.

use std::path::{Path, PathBuf};

/// `$XDG_DATA_HOME/mtgcat/scans` or `~/.local/share/mtgcat/scans`.
pub fn default_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("mtgcat").join("scans");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local").join("share").join("mtgcat").join("scans")
}

pub fn looks_like_yaml_list(body: &str) -> bool {
    let t = body.trim_start();
    t.starts_with("- event:") || t.starts_with("- ")
}

/// Write `android-library.yaml` under `dir`. Returns the path written.
pub fn save(dir: &Path, body: &str) -> std::io::Result<PathBuf> {
    if body.len() > 8 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "library too large",
        ));
    }
    if !looks_like_yaml_list(body) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "body is not a YAML list",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join("android-library.yaml");
    let tmp = dir.join("android-library.yaml.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_yaml_next_to_scans() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = "- event: card\n  name: Fog\n";
        let path = save(dir.path(), yaml).unwrap();
        assert_eq!(path.file_name().unwrap(), "android-library.yaml");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
    }

    #[test]
    fn rejects_non_yaml() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save(dir.path(), "{\"no\":true}").is_err());
    }
}
