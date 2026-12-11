// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! HTTP routes. HTTPS: the camera page, /ws (JPEG frames in), /api/status
//! and /preview/* (a proxy of mtgcat's own preview server). Plain HTTP: only
//! the CA certificate and the page that explains how to trust it.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};

use crate::feed::Hub;

pub const INDEX_HTML: &str = include_str!("../assets/index.html");
pub const CA_HTML: &str = include_str!("../assets/ca.html");
pub const CA_CONTENT_TYPE: &str = "application/x-x509-ca-cert";

/// Shared state of both servers.
#[derive(Clone)]
pub struct AppState {
    pub hub: Arc<Hub>,
    pub ca_der: Arc<Vec<u8>>,
    pub ca_fingerprint: String,
    pub camera_url: String,
    pub preview: Option<String>,
    pub client: reqwest::Client,
    pub max_frame: usize,
}

impl AppState {
    pub fn new(
        hub: Arc<Hub>,
        ca_der: Vec<u8>,
        camera_url: String,
        preview: Option<String>,
        max_frame: usize,
    ) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .expect("reqwest client");
        let ca_fingerprint = crate::tls::fingerprint(&ca_der);
        AppState {
            hub,
            ca_der: Arc::new(ca_der),
            ca_fingerprint,
            camera_url,
            preview,
            client,
            max_frame,
        }
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The HTTPS app.
pub fn https_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { no_store(Html(INDEX_HTML).into_response()) }),
        )
        .route("/ws", get(ws_upgrade))
        .route("/api/status", get(status))
        .route("/ca.crt", get(ca_crt))
        .route(
            "/preview/snapshot.jpg",
            get(|s: State<AppState>| proxy(s, "/snapshot.jpg", Some(Duration::from_secs(5)))),
        )
        .route(
            "/preview/raw.jpg",
            get(|s: State<AppState>| proxy(s, "/raw.jpg", Some(Duration::from_secs(5)))),
        )
        .route(
            "/preview/stream",
            get(|s: State<AppState>| proxy(s, "/stream.mjpg", None)),
        )
        .with_state(state)
}

/// The plain-HTTP app: CA download only.
pub fn http_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(ca_page))
        .route("/ca.crt", get(ca_crt))
        .route(
            "/camera",
            get(|State(s): State<AppState>| async move { Redirect::temporary(&s.camera_url) }),
        )
        .with_state(state)
}

async fn ca_page(State(s): State<AppState>) -> Response {
    let page = CA_HTML
        .replace("{{CAMERA_URL}}", &s.camera_url)
        .replace("{{FINGERPRINT}}", &s.ca_fingerprint);
    no_store(Html(page).into_response())
}

async fn ca_crt(State(s): State<AppState>) -> Response {
    let mut r = Body::from(s.ca_der.as_ref().clone()).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CA_CONTENT_TYPE),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"omdx-local-ca.crt\""),
    );
    no_store(r)
}

async fn status(State(s): State<AppState>) -> Response {
    no_store(Json(s.hub.status()).into_response())
}

async fn ws_upgrade(State(s): State<AppState>, ws: WebSocketUpgrade) -> Response {
    let max = s.max_frame;
    ws.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |sock| frames(sock, s))
}

/// One phone connection: binary messages are JPEG frames; each gets a small
/// JSON ack so the page can pace itself (at most a couple in flight).
async fn frames(mut sock: WebSocket, s: AppState) {
    s.hub.client_connected();
    while let Some(Ok(msg)) = sock.recv().await {
        let reply = match msg {
            Message::Binary(b) => match s.hub.push(b.to_vec()) {
                Ok((seq, w, h)) => format!("{{\"ok\":{seq},\"w\":{w},\"h\":{h}}}"),
                Err(e) => format!("{{\"error\":\"{e}\"}}"),
            },
            Message::Close(_) => break,
            _ => continue,
        };
        if sock.send(Message::Text(reply.into())).await.is_err() {
            break;
        }
    }
    s.hub.client_disconnected();
}

async fn proxy(
    State(s): State<AppState>,
    path: &'static str,
    timeout: Option<Duration>,
) -> Response {
    let Some(base) = &s.preview else {
        return (
            StatusCode::NOT_FOUND,
            "mtgcat preview proxy is off (--preview off)",
        )
            .into_response();
    };
    let url = format!("{base}{path}");
    let mut req = s.client.get(&url);
    if let Some(t) = timeout {
        req = req.timeout(t);
    }
    match req.send().await {
        Ok(up) => {
            let status =
                StatusCode::from_u16(up.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let ctype = up
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| HeaderValue::from_bytes(v.as_bytes()).ok());
            let mut r = Response::new(Body::from_stream(up.bytes_stream()));
            *r.status_mut() = status;
            if let Some(c) = ctype {
                r.headers_mut().insert(header::CONTENT_TYPE, c);
            }
            no_store(r)
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!(
                "mtgcat preview not reachable at {base} ({e}); start mtgcat with --preview {}",
                base.trim_start_matches("http://")
            ),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn state(preview: Option<String>) -> AppState {
        AppState::new(
            Arc::new(Hub::new()),
            vec![0x30; 100],
            "https://192.168.8.232:8443/".into(),
            preview,
            1 << 20,
        )
    }

    async fn get(app: Router, path: &str) -> (StatusCode, Option<String>, Vec<u8>) {
        let r = app
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let ct = r
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        let st = r.status();
        (
            st,
            ct,
            r.into_body().collect().await.unwrap().to_bytes().to_vec(),
        )
    }

    #[tokio::test]
    async fn https_routes() {
        let app = https_router(state(None));
        let (st, ct, body) = get(app.clone(), "/").await;
        assert_eq!(st, StatusCode::OK);
        assert!(ct.unwrap().starts_with("text/html"));
        let body = String::from_utf8(body).unwrap();
        for needle in [
            "getUserMedia",
            "wakeLock",
            "facingMode",
            "1920",
            "/ws",
            "image/jpeg",
        ] {
            assert!(body.contains(needle), "page lacks {needle}");
        }
        let (st, ct, body) = get(app.clone(), "/api/status").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ct.as_deref(), Some("application/json"));
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["frames_in"], 0);
        assert_eq!(
            get(app.clone(), "/preview/snapshot.jpg").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(get(app.clone(), "/nothing").await.0, StatusCode::NOT_FOUND);
        // The WebSocket route exists but needs an upgrade.
        assert_ne!(get(app, "/ws").await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn http_serves_only_the_ca() {
        let app = http_router(state(None));
        let (st, ct, body) = get(app.clone(), "/ca.crt").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ct.as_deref(), Some(CA_CONTENT_TYPE));
        assert_eq!(body, vec![0x30; 100]);
        let (_, _, page) = get(app.clone(), "/").await;
        let page = String::from_utf8(page).unwrap();
        assert!(
            page.contains("https://192.168.8.232:8443/")
                && page.contains("Certificate Trust Settings")
        );
        assert!(!page.contains("{{"), "unfilled template");
        assert_eq!(get(app.clone(), "/ws").await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            get(app.clone(), "/api/status").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(get(app, "/camera").await.0, StatusCode::TEMPORARY_REDIRECT);
    }

    #[tokio::test]
    async fn preview_down_is_502_with_hint() {
        // Nothing listens on port 1.
        let app = https_router(state(Some("http://127.0.0.1:1".into())));
        let (st, _, body) = get(app, "/preview/snapshot.jpg").await;
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert!(String::from_utf8(body)
            .unwrap()
            .contains("--preview 127.0.0.1:1"));
    }

    #[tokio::test]
    async fn preview_proxies_upstream() {
        let up = Router::new().route(
            "/snapshot.jpg",
            axum::routing::get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    vec![0xFFu8, 0xD8, 0xFF, 0xD9],
                )
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, up).await.unwrap() });
        let app = https_router(state(Some(format!("http://{addr}"))));
        let (st, ct, body) = get(app, "/preview/snapshot.jpg").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ct.as_deref(), Some("image/jpeg"));
        assert_eq!(body, vec![0xFF, 0xD8, 0xFF, 0xD9]);
    }
}
