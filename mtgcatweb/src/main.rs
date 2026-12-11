// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

use std::net::{SocketAddr, TcpListener};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum_server::tls_rustls::RustlsConfig;
use clap::Parser;

use mtgcatweb::cli::Args;
use mtgcatweb::feed::{self, FfmpegSink, FrameSink, Hub, WriterConfig};
use mtgcatweb::{jpeg, tls, web};

fn listen(addr: SocketAddr, flag: &str) -> Result<TcpListener> {
    let l = TcpListener::bind(addr)
        .with_context(|| format!("cannot listen on {addr}: is that address on this host and the port free? (change it with {flag})"))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = ctrl_c => {},
        _ = term.recv() => {},
    }
}

async fn run(args: Args) -> Result<()> {
    let tls_cfg = tls::server_config(&args.cert_path(), &args.key_path())?;
    let ca = tls::ca_der(&args.ca_path())?;
    let hub = Arc::new(Hub::new());
    let stop = Arc::new(AtomicBool::new(false));

    let writer = if args.no_device {
        None
    } else {
        let holders = feed::device_holders(&args.device);
        if !holders.is_empty() {
            eprintln!(
                "mtgcatweb: note: {} is already open by:",
                args.device.display()
            );
            for h in &holders {
                eprintln!("  {h}");
            }
            eprintln!("  Only one producer can feed it; stop the DroidCam feed first: pkill -f droidcam-feed.sh; pkill -f \"4747/video\"");
        }
        let (w, h) = args.size;
        let cfg = WriterConfig {
            fps: args.out_fps,
            idle: Duration::from_secs_f64(args.idle.max(0.1)),
            retry: Duration::from_secs(2),
            lazy: !args.eager,
            placeholder: Arc::new(jpeg::solid(w, h, [0, 0, 0])),
        };
        let (ffmpeg, device) = (args.ffmpeg.clone(), args.device.clone());
        let factory: feed::SinkFactory = Box::new(move || {
            eprintln!(
                "mtgcatweb: starting ffmpeg -> {} ({w}x{h} YUYV)",
                device.display()
            );
            FfmpegSink::spawn(&ffmpeg, &device, w, h).map(|s| Box::new(s) as Box<dyn FrameSink>)
        });
        let (hub2, stop2) = (hub.clone(), stop.clone());
        Some(
            std::thread::Builder::new()
                .name("v4l2-writer".into())
                .spawn(move || feed::run_writer(hub2, cfg, factory, stop2))?,
        )
    };

    let state = web::AppState::new(
        hub.clone(),
        ca,
        args.camera_url(),
        args.preview_base(),
        args.max_frame_mib << 20,
    );
    let handle = axum_server::Handle::new();
    let https_l = listen(args.https, "--https")?;
    let https = axum_server::from_tcp_rustls(https_l, RustlsConfig::from_config(Arc::new(tls_cfg)))
        .handle(handle.clone())
        .serve(web::https_router(state.clone()).into_make_service());
    let http = if args.no_http {
        None
    } else {
        let l = listen(args.http, "--http or --no-http")?;
        Some(
            axum_server::from_tcp(l)
                .handle(handle.clone())
                .serve(web::http_router(state.clone()).into_make_service()),
        )
    };

    println!("mtgcatweb {}", env!("CARGO_PKG_VERSION"));
    println!("  camera page (open on the phone): {}", args.camera_url());
    if !args.no_http {
        println!(
            "  CA certificate (install first):  http://{}/   (SHA-256 {})",
            args.http, state.ca_fingerprint
        );
    }
    if args.no_device {
        println!("  device: off (--no-device)");
    } else {
        println!(
            "  device: {} at {}x{}, {} fps; then run: mtgcat -d {} --focus auto",
            args.device.display(),
            args.size.0,
            args.size.1,
            args.out_fps,
            args.device.display()
        );
    }
    if let Some(p) = args.preview_base() {
        println!(
            "  mtgcat overlay proxied from {p} (start mtgcat with --preview {})",
            p.trim_start_matches("http://")
        );
    }
    println!("  stop with Ctrl-C");

    let hub_log = hub.clone();
    tokio::spawn(async move {
        let mut last = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let s = hub_log.status();
            if s.frames_in != last {
                last = s.frames_in;
                println!(
                    "  phones {} | in {:.1} fps {}x{} ({} frames, {} rejected) | out {} frames ({} repeats, {} black) | device: {}",
                    s.clients, s.fps_in, s.width.unwrap_or(0), s.height.unwrap_or(0), s.frames_in, s.rejected,
                    s.frames_out, s.repeats_out, s.placeholder_out, s.sink
                );
            }
        }
    });

    let res: Result<()> = async {
        match http {
            Some(http) => tokio::select! {
                r = https => r.context("HTTPS server")?,
                r = http => r.context("HTTP server")?,
                _ = shutdown_signal() => {},
            },
            None => tokio::select! {
                r = https => r.context("HTTPS server")?,
                _ = shutdown_signal() => {},
            },
        }
        Ok(())
    }
    .await;
    handle.graceful_shutdown(Some(Duration::from_secs(1)));
    stop.store(true, Ordering::Relaxed);
    if let Some(w) = writer {
        let _ = w.join();
    }
    println!(
        "mtgcatweb: stopped ({} frames in, {} out)",
        hub.status().frames_in,
        hub.status().frames_out
    );
    res
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    match run(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mtgcatweb: {e:#}");
            ExitCode::FAILURE
        }
    }
}
