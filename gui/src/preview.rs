// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Fetch a JPEG snapshot from mtgcat's existing preview server.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anyhow::{bail, Context, Result};

/// Pick a free localhost TCP port for `--preview`.
pub fn free_local_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

/// GET `http://{addr}/snapshot.jpg` and return the JPEG bytes.
pub fn fetch_snapshot(addr: &str) -> Result<Vec<u8>> {
    let mut stream = TcpStream::connect(addr).with_context(|| format!("connect preview {addr}"))?;
    stream.set_read_timeout(Some(Duration::from_millis(800)))?;
    stream.set_write_timeout(Some(Duration::from_millis(800)))?;
    write!(stream, "GET /snapshot.jpg HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf)?;
    split_http_body(&buf)
}

fn split_http_body(buf: &[u8]) -> Result<Vec<u8>> {
    let sep = buf.windows(4).position(|w| w == b"\r\n\r\n").context("preview HTTP headers")?;
    let headers = std::str::from_utf8(&buf[..sep]).unwrap_or("");
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        bail!("preview snapshot: {}", headers.lines().next().unwrap_or("no status"));
    }
    Ok(buf[sep + 4..].to_vec())
}

/// True when the preview server answers.
pub fn preview_ready(addr: &str) -> bool {
    fetch_snapshot(addr).map(|b| b.starts_with(&[0xFF, 0xD8])).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_http_jpeg_body() {
        let mut raw = b"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
        raw.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xD9]);
        let body = split_http_body(&raw).unwrap();
        assert_eq!(body, vec![0xFF, 0xD8, 0xFF, 0xD9]);
    }

    #[test]
    fn free_port_is_nonzero() {
        assert!(free_local_port().unwrap() > 0);
    }
}
