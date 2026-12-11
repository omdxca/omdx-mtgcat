// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! End to end without a phone or a device: a rustls HTTPS server with a
//! CA-issued cert, a TLS client that trusts only that CA, JPEG frames over
//! the WebSocket, acks back, and the writer thread pushing them into a sink.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mtgcatweb::feed::{self, FrameSink, Hub, WriterConfig};
use mtgcatweb::{jpeg, tls, web};
use tokio_tungstenite::tungstenite::Message;

struct Rec(Arc<Mutex<Vec<(u32, u32)>>>);
impl FrameSink for Rec {
    fn write_frame(&mut self, j: &[u8]) -> io::Result<()> {
        self.0
            .lock()
            .unwrap()
            .push(jpeg::dimensions(j).map_err(io::Error::other)?);
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn frames_over_tls_websocket_reach_the_sink() {
    // CA with name constraints like omdx-cactl local-ca, leaf for 127.0.0.1.
    let mut cap = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    cap.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    cap.name_constraints = Some(rcgen::NameConstraints {
        permitted_subtrees: vec![rcgen::GeneralSubtree::IpAddress(rcgen::CidrSubnet::V4(
            [127, 0, 0, 0],
            [255, 0, 0, 0],
        ))],
        excluded_subtrees: vec![],
    });
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca_cert = cap.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(cap, ca_key);
    let mut lp = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    lp.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = lp.signed_by(&leaf_key, &issuer).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let (cp, kp, cap_path) = (
        dir.path().join("s.crt"),
        dir.path().join("s.key"),
        dir.path().join("ca.crt"),
    );
    std::fs::write(&cp, leaf.pem()).unwrap();
    std::fs::write(&kp, leaf_key.serialize_pem()).unwrap();
    std::fs::set_permissions(&kp, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&cap_path, ca_cert.der()).unwrap();

    let server_cfg = tls::server_config(&cp, &kp).unwrap();
    let hub = Arc::new(Hub::new());
    let state = web::AppState::new(
        hub.clone(),
        tls::ca_der(&cap_path).unwrap(),
        "https://127.0.0.1/".into(),
        None,
        1 << 20,
    );
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let addr = l.local_addr().unwrap();
    let handle = axum_server::Handle::new();
    let srv = axum_server::from_tcp_rustls(
        l,
        axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(server_cfg)),
    )
    .handle(handle.clone())
    .serve(web::https_router(state).into_make_service());
    tokio::spawn(srv);

    let got = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let (g2, h2, s2) = (got.clone(), hub.clone(), stop.clone());
    let writer = std::thread::spawn(move || {
        let cfg = WriterConfig {
            fps: 30.0,
            idle: Duration::from_secs(5),
            retry: Duration::from_millis(50),
            lazy: true,
            placeholder: Arc::new(jpeg::solid(16, 16, [0, 0, 0])),
        };
        feed::run_writer(
            h2,
            cfg,
            Box::new(move || Ok(Box::new(Rec(g2.clone())) as Box<dyn FrameSink>)),
            s2,
        )
    });

    // Client trusts only our CA.
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca_cert.der().clone()).unwrap();
    let client = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = tokio_tungstenite::Connector::Rustls(Arc::new(client));
    let url = format!("wss://127.0.0.1:{}/ws", addr.port());
    let (mut ws, _) =
        tokio_tungstenite::connect_async_tls_with_config(url, None, false, Some(connector))
            .await
            .expect("TLS + WebSocket");

    let frame = jpeg::solid(1280, 720, [50, 60, 70]);
    for _ in 0..10 {
        ws.send(Message::Binary(frame.clone().into()))
            .await
            .unwrap();
        let ack = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(ack.contains("\"w\":1280,\"h\":720"), "{ack}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    ws.send(Message::Binary(b"garbage".to_vec().into()))
        .await
        .unwrap();
    let ack = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(ack.contains("error"), "{ack}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let s = hub.status();
    assert_eq!((s.frames_in, s.rejected, s.clients), (10, 1, 1), "{s:?}");
    ws.close(None).await.unwrap();
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    handle.shutdown();
    let got = got.lock().unwrap();
    assert!(got.len() >= 10, "sink got {} frames", got.len());
    assert!(got.iter().all(|d| *d == (1280, 720)));
}
