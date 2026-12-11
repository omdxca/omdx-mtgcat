// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Certificate loading: the rustls server config (aws-lc-rs, no OpenSSL)
//! and the CA certificate the phone downloads, as DER.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};

const ISSUE_HINT: &str =
    "issue one with: omdx-cactl local-ca issue buzz.local --san buzz --san 192.168.8.232 \
--cert-out ~/.config/mtgcatweb/server.crt --key-out ~/.config/mtgcatweb/server.key";

/// Build the TLS server config from a PEM chain and PEM key.
pub fn server_config(cert: &Path, key: &Path) -> Result<rustls::ServerConfig> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .with_context(|| format!("cannot read {} ({ISSUE_HINT})", cert.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("{}: bad PEM", cert.display()))?;
    if chain.is_empty() {
        bail!("{}: no CERTIFICATE in it", cert.display());
    }
    let meta = std::fs::metadata(key)
        .with_context(|| format!("cannot read {} ({ISSUE_HINT})", key.display()))?;
    if meta.permissions().mode() & 0o077 != 0 {
        bail!(
            "{} is mode {:04o}; chmod 600 it",
            key.display(),
            meta.permissions().mode() & 0o777
        );
    }
    let key = PrivateKeyDer::from_pem_file(key)
        .with_context(|| format!("{}: no private key", key.display()))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| anyhow!("certificate and key don't match or are unusable: {e}"))?;
    // HTTP/1.1 only: WebSocket upgrades stay plain RFC 6455.
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(cfg)
}

/// Read the CA certificate (DER or PEM) and return DER, which iOS installs
/// as a profile.
pub fn ca_der(path: &Path) -> Result<Vec<u8>> {
    let raw = std::fs::read(path).with_context(|| {
        format!("cannot read the CA certificate {} (export it with: omdx-cactl local-ca export --format der --out {})", path.display(), path.display())
    })?;
    let der = if raw.starts_with(b"-----BEGIN") {
        CertificateDer::from_pem_slice(&raw)
            .map_err(|e| anyhow!("{}: bad PEM: {e}", path.display()))?
            .to_vec()
    } else {
        raw
    };
    // DER certificate: SEQUENCE with a long-form length.
    if der.len() < 64 || der[0] != 0x30 {
        bail!("{} is not a certificate", path.display());
    }
    Ok(der)
}

/// SHA-256 of DER bytes as colon-separated hex (matches the iPhone's
/// Certificate details and `openssl x509 -fingerprint -sha256`).
pub fn fingerprint(der: &[u8]) -> String {
    use aws_lc_rs::digest;
    let d = digest::digest(&digest::SHA256, der);
    d.as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(dir: &Path, name: &str, data: &[u8], mode: u32) -> std::path::PathBuf {
        let p = dir.join(name);
        fs::write(&p, data).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    fn pair() -> (String, String) {
        let ck =
            rcgen::generate_simple_self_signed(vec!["buzz.local".into(), "192.168.8.232".into()])
                .unwrap();
        (ck.cert.pem(), ck.signing_key.serialize_pem())
    }

    #[test]
    fn loads_cert_and_key() {
        let d = tempfile::tempdir().unwrap();
        let (c, k) = pair();
        let cp = write(d.path(), "s.crt", c.as_bytes(), 0o644);
        let kp = write(d.path(), "s.key", k.as_bytes(), 0o600);
        let cfg = server_config(&cp, &kp).unwrap();
        assert_eq!(cfg.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    #[test]
    fn refuses_readable_key_missing_and_mismatched() {
        let d = tempfile::tempdir().unwrap();
        let (c, k) = pair();
        let (_, k2) = pair();
        let cp = write(d.path(), "s.crt", c.as_bytes(), 0o644);
        let kp = write(d.path(), "s.key", k.as_bytes(), 0o644);
        let e = server_config(&cp, &kp).unwrap_err().to_string();
        assert!(e.contains("chmod 600"), "{e}");
        let e = format!(
            "{:#}",
            server_config(&d.path().join("nope.crt"), &kp).unwrap_err()
        );
        assert!(e.contains("omdx-cactl local-ca issue"), "{e}");
        let kp2 = write(d.path(), "o.key", k2.as_bytes(), 0o600);
        let e = server_config(&cp, &kp2).unwrap_err().to_string();
        assert!(e.contains("don't match"), "{e}");
    }

    #[test]
    fn ca_der_from_pem_or_der() {
        let d = tempfile::tempdir().unwrap();
        let ck = rcgen::generate_simple_self_signed(vec!["x.local".into()]).unwrap();
        let pem = write(d.path(), "ca.pem", ck.cert.pem().as_bytes(), 0o644);
        let der = write(d.path(), "ca.crt", ck.cert.der(), 0o644);
        assert_eq!(ca_der(&pem).unwrap(), ck.cert.der().to_vec());
        assert_eq!(ca_der(&der).unwrap(), ck.cert.der().to_vec());
        let junk = write(d.path(), "junk", b"hello", 0o644);
        assert!(ca_der(&junk).is_err());
        assert_eq!(fingerprint(b"abc").len(), 32 * 3 - 1);
        assert!(fingerprint(b"abc").starts_with("BA:78:16:BF"));
    }
}
