// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! HTTP routes. HTTPS: the camera page, /ws (JPEG frames in), /api/status
//! (with the latest GPS fix under "gps"), /api/gps (POST a fix, DELETE to
//! clear) and /preview/* (a proxy of mtgcat's own preview server). Plain HTTP: only
//! the CA certificate and the page that explains how to trust it.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::feed::Hub;
use crate::gps::{GpsStore, GpsUpdate};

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
    pub gps: Arc<GpsStore>,
    /// Directory for phone library YAML (`android-library.yaml`).
    pub library_dir: std::path::PathBuf,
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
            gps: Arc::new(GpsStore::new()),
            library_dir: crate::library::default_dir(),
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
        .route("/api/gps", post(gps_post).delete(gps_delete))
        .route("/api/library", post(library_post))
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
        .route(
            "/preview/stream.mjpg",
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
    let mut v = serde_json::to_value(s.hub.status()).expect("status serializes");
    v["gps"] = serde_json::to_value(s.gps.latest()).expect("gps serializes");
    no_store(Json(v).into_response())
}

fn gps_result(r: Result<GpsUpdate, crate::gps::GpsError>) -> Response {
    match r {
        Ok(GpsUpdate::Stored(f)) => {
            no_store(Json(serde_json::json!({"ok": true, "gps": f})).into_response())
        }
        Ok(GpsUpdate::Cleared) => {
            no_store(Json(serde_json::json!({"ok": true, "gps": null})).into_response())
        }
        Err(e) => no_store(
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": e.to_string()})),
            )
                .into_response(),
        ),
    }
}

/// `POST /api/gps` with a JSON fix, or `{"clear": true}`.
async fn gps_post(State(s): State<AppState>, body: axum::body::Bytes) -> Response {
    gps_result(s.gps.handle(&body))
}

/// `DELETE /api/gps`: forget the stored fix.
async fn gps_delete(State(s): State<AppState>) -> Response {
    s.gps.clear();
    gps_result(Ok(GpsUpdate::Cleared))
}

/// `POST /api/library`: save the phone's YAML library next to the scans.
async fn library_post(State(s): State<AppState>, body: axum::body::Bytes) -> Response {
    let text = match std::str::from_utf8(&body) {
        Ok(t) => t,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": "library must be UTF-8 YAML"})),
            )
                .into_response();
        }
    };
    match crate::library::save(&s.library_dir, text) {
        Ok(path) => no_store(
            Json(serde_json::json!({"ok": true, "path": path.display().to_string()})).into_response(),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn ws_upgrade(State(s): State<AppState>, ws: WebSocketUpgrade) -> Response {
    let max = s.max_frame;
    ws.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |sock| frames(sock, s))
}

/// One phone connection: binary messages are JPEG frames; each gets a small
/// JSON ack so the page can pace itself (at most a couple in flight). Text
/// messages are GPS JSON (`{"lat":..,"lon":..}` or `{"clear":true}`).
async fn frames(mut sock: WebSocket, s: AppState) {
    s.hub.client_connected();
    while let Some(Ok(msg)) = sock.recv().await {
        let reply = match msg {
            Message::Binary(b) => match s.hub.push(b.to_vec()) {
                Ok((seq, w, h)) => format!("{{\"ok\":{seq},\"w\":{w},\"h\":{h}}}"),
                Err(e) => format!("{{\"error\":\"{e}\"}}"),
            },
            Message::Text(t) if t.trim_start().starts_with('{') => match s.gps.handle(t.as_bytes())
            {
                Ok(GpsUpdate::Stored(_)) => "{\"gps\":\"stored\"}".to_string(),
                Ok(GpsUpdate::Cleared) => "{\"gps\":\"cleared\"}".to_string(),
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
            // v0.0.3: full-screen camera, slim bar, settings drawer collapsed by default
            "100dvh",
            "id=\"settingsbtn\"",
            "id=\"drawer\"",
            "id=\"ovbanner\"",
            "enumerateDevices",
            "watchPosition",
        ] {
            assert!(
                !body.contains("id=\"drawer\" class=\"open\""),
                "drawer must start collapsed"
            );
            assert!(
                !body.contains("alt=\"mtgcat overlay\""),
                "overlay alt text would overlap the HUD"
            );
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
        assert_eq!(get(app.clone(), "/camera").await.0, StatusCode::TEMPORARY_REDIRECT);
        let post = app
            .oneshot(
                Request::post("/api/library")
                    .body(Body::from("- event: card\n  name: Fog\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn https_library_upload_writes_yaml() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(None);
        s.library_dir = dir.path().to_path_buf();
        let app = https_router(s);
        let yaml = "- event: card\n  name: Fog\n";
        let r = app
            .oneshot(
                Request::post("/api/library")
                    .header(header::CONTENT_TYPE, "text/yaml")
                    .body(Body::from(yaml))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body = r.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["ok"], true);
        let saved = std::fs::read_to_string(dir.path().join("android-library.yaml")).unwrap();
        assert_eq!(saved, yaml);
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
#[cfg(test)]
mod gps_tests {
    use super::*;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn state() -> AppState {
        AppState::new(
            Arc::new(Hub::new()),
            vec![0x30; 100],
            "https://x/".into(),
            None,
            1 << 20,
        )
    }

    async fn req(
        app: &Router,
        method: &str,
        path: &str,
        body: &str,
    ) -> (StatusCode, serde_json::Value) {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let st = r.status();
        let b = r.into_body().collect().await.unwrap().to_bytes();
        (
            st,
            serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn status_gps_null_until_posted() {
        let app = https_router(state());
        let (st, v) = req(&app, "GET", "/api/status", "").await;
        assert_eq!(st, StatusCode::OK);
        assert!(v.get("gps").is_some() && v["gps"].is_null(), "{v}");
        assert_eq!(v["frames_in"], 0);
    }

    #[tokio::test]
    async fn post_gps_shows_in_status_and_clears() {
        let app = https_router(state());
        let (st, v) = req(&app, "POST", "/api/gps", r#"{"lat":44.6488,"lon":-63.5752,"accuracy_m":5,"altitude_m":null,"heading":null,"speed":0,"ts_ms":1797000000123}"#).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let (_, v) = req(&app, "GET", "/api/status", "").await;
        let g = &v["gps"];
        assert_eq!(g["lat"], 44.6488);
        assert_eq!(g["lon"], -63.5752);
        assert_eq!(g["accuracy_m"], 5.0);
        assert!(g["altitude_m"].is_null() && g["heading"].is_null());
        assert_eq!(g["speed"], 0.0);
        assert_eq!(g["ts_ms"], 1797000000123.0);
        assert!(g["received_at_s"].as_f64().unwrap() > 1.7e9);
        // A newer fix replaces it.
        req(&app, "POST", "/api/gps", r#"{"lat":1.5,"lon":2.5}"#).await;
        assert_eq!(
            req(&app, "GET", "/api/status", "").await.1["gps"]["lat"],
            1.5
        );
        // Clear by POST {"clear":true}.
        let (st, v) = req(&app, "POST", "/api/gps", r#"{"clear":true}"#).await;
        assert_eq!(st, StatusCode::OK);
        assert!(v["gps"].is_null());
        assert!(req(&app, "GET", "/api/status", "").await.1["gps"].is_null());
        // Clear by DELETE.
        req(&app, "POST", "/api/gps", r#"{"lat":1,"lon":2}"#).await;
        assert_eq!(req(&app, "DELETE", "/api/gps", "").await.0, StatusCode::OK);
        assert!(req(&app, "GET", "/api/status", "").await.1["gps"].is_null());
    }

    #[tokio::test]
    async fn bad_gps_is_400_and_keeps_previous() {
        let app = https_router(state());
        req(&app, "POST", "/api/gps", r#"{"lat":10,"lon":20}"#).await;
        for bad in ["not json", r#"{"lat":95,"lon":0}"#, r#"{"lon":0}"#] {
            let (st, v) = req(&app, "POST", "/api/gps", bad).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}: {v}");
            assert!(v["error"].is_string());
        }
        assert_eq!(
            req(&app, "GET", "/api/status", "").await.1["gps"]["lat"],
            10.0
        );
    }

    #[tokio::test]
    async fn plain_http_has_no_gps_route() {
        let app = http_router(state());
        assert_eq!(
            req(&app, "POST", "/api/gps", "{}").await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn gps_text_frame_over_websocket() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as TMsg;
        let st = state();
        let gps = st.gps.clone();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, https_router(st)).await.unwrap() });
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();
        ws.send(TMsg::Text(
            r#"{"lat":44.6,"lon":-63.5,"accuracy_m":12}"#.into(),
        ))
        .await
        .unwrap();
        let r = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(r.contains("stored"), "{r}");
        assert_eq!(
            gps.latest().map(|f| (f.lat, f.accuracy_m)),
            Some((44.6, Some(12.0)))
        );
        ws.send(TMsg::Text(r#"{"lat":999,"lon":0}"#.into()))
            .await
            .unwrap();
        let r = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(r.contains("out of range"), "{r}");
        ws.send(TMsg::Text(r#"{"clear":true}"#.into()))
            .await
            .unwrap();
        let r = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(r.contains("cleared"), "{r}");
        assert!(gps.latest().is_none());
        // Frames still work on the same socket.
        ws.send(TMsg::Binary(crate::jpeg::solid(64, 48, [1, 2, 3]).into()))
            .await
            .unwrap();
        let r = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(r.contains("\"w\":64"), "{r}");
    }
}
