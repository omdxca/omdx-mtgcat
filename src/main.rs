// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

mod capture;
mod catalog;
mod cli;
mod output;
mod focus;
mod pipeline;
mod preview;
mod read;
mod stream;
mod tracker;
mod vision;
mod vote;
mod viewer;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Command, DataCmd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn data_dir(o: &Option<PathBuf>) -> PathBuf {
    o.clone().unwrap_or_else(catalog::index::default_data_dir)
}

fn load_catalog(dir: &std::path::Path) -> Result<catalog::Catalog, i32> {
    match catalog::index::load(dir) {
        Ok(c) if c.len() > 0 => Ok(c),
        _ => {
            eprintln!("mtgcat: no card data in {}; run `mtgcat data update` first", dir.display());
            Err(3)
        }
    }
}

/// Apply --focus / --exposure. Everything changed is restored on exit.
fn setup_camera_controls(dev: &str, a: &cli::RunArgs, p: &mut pipeline::Pipeline) {
    use focus::FocusMode;
    let cam = match capture::controls::Cam::open(dev) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("mtgcat: cannot use camera controls ({e}); focus and exposure stay as they are");
            return;
        }
    };
    if a.exposure != "auto" {
        match capture::controls::apply_exposure(&cam, &a.exposure) {
            Ok(l) => l.iter().for_each(|l| eprintln!("mtgcat: {l}")),
            Err(e) => eprintln!("mtgcat: --exposure ignored: {e}"),
        }
    }
    match a.focus {
        FocusMode::Sweep => {
            let cfg = focus::SweepConfig { tune_span: a.focus_tune.max(0), min_good: a.focus_min_sharpness, ..Default::default() };
            let memory = match a.focus_memory.as_deref() {
                Some("none") => None,
                Some(f) => Some(std::path::PathBuf::from(f)),
                None => focus::default_memory_path(),
            }
            .map(|p| (p, dev.to_string()));
            match focus::FocusCtl::start_sweep(cam, cfg, memory) {
            Some(f) => {
                if !a.quiet {
                    match f.remembered() {
                        Some(v) => eprintln!("mtgcat: focus: autofocus off, starting at the remembered position {v}"),
                        None => eprintln!("mtgcat: focus: autofocus off, will search for the sharpest position (--focus auto to keep the camera's autofocus)"),
                    }
                }
                p.focus = Some(f);
            }
            None => eprintln!("mtgcat: this camera has no manual focus; using its own"),
            }
        }
        mode => match focus::apply_fixed(&cam, mode) {
            Ok(Some(m)) if !a.quiet => eprintln!("mtgcat: {m}"),
            Ok(_) => {}
            Err(e) => eprintln!("mtgcat: --focus ignored: {e}"),
        },
    }
}

fn parse_size(s: &str) -> (u32, u32) {
    s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((1920, 1080))
}

fn real_main() -> Result<i32> {
    // `mtgcat mpv|vlc ... -- ...`: clap drops the `--` inside trailing arguments, so remember it.
    viewer::note_separator(std::env::args_os().skip(1));
    let cli = Cli::parse();
    let run_args = match cli.command {
        Some(Command::Data { cmd: DataCmd::Update { force, include_tokens, data_dir: d } }) => {
            let msg = catalog::bulk::update(&data_dir(&d), force, include_tokens)?;
            eprintln!("mtgcat: {msg}");
            return Ok(0);
        }
        Some(Command::Data { cmd: DataCmd::Status { data_dir: d } }) => {
            let dir = data_dir(&d);
            match catalog::index::read_meta(&dir) {
                Some(m) => {
                    let age_h = (output::now_ts() as u64).saturating_sub(m.fetched_at) / 3600;
                    println!("dir: {}\nnames: {}\nscryfall updated_at: {}\nfetched: {} h ago\nsource: {}", dir.display(), m.count, m.source_updated_at, age_h, m.source);
                }
                None => {
                    println!("dir: {}\nno card data; run `mtgcat data update`", dir.display());
                    return Ok(3);
                }
            }
            return Ok(0);
        }
        Some(Command::Match { text, data_dir: d }) => {
            let cat = match load_catalog(&data_dir(&d)) {
                Ok(c) => c,
                Err(code) => return Ok(code),
            };
            let t0 = Instant::now();
            let m = catalog::matcher::best_matches(&cat, &text);
            println!(
                "query {:?}\nbest {:?} score {:.3}\nrunner-up {:?} score {:.3}\nmargin {:.3}\n({} ms over {} names)",
                m.query,
                m.best.as_ref().map(|b| b.id.name.as_str()),
                m.score(),
                m.runner_up_name,
                m.runner_up,
                m.margin(),
                t0.elapsed().as_millis(),
                cat.aliases.len()
            );
            return Ok(0);
        }
        Some(Command::Devices) => {
            for l in capture::v4l::list_devices() {
                println!("{l}");
            }
            println!("default: {}", capture::v4l::default_device());
            return Ok(0);
        }
        Some(Command::Camera { device, focus, exposure }) => {
            let dev = device.unwrap_or_else(capture::v4l::default_device);
            let cam = capture::controls::Cam::open(&dev)?;
            if focus.is_none() && exposure.is_none() {
                println!("{dev}\n{}", capture::controls::describe(&cam));
            } else {
                for l in capture::controls::apply_persistent(&cam, focus.as_deref(), exposure.as_deref())? {
                    println!("{l}");
                }
            }
            return Ok(0);
        }
        Some(Command::Mpv(v)) => return Ok(viewer::run(viewer::Player::Mpv, v)),
        Some(Command::Vlc(v)) => return Ok(viewer::run(viewer::Player::Vlc, v)),
        Some(Command::Run(r)) => r,
        None => cli.run,
    };
    let _ = ctrlc::set_handler(|| {
        if INTERRUPTED.swap(true, Ordering::SeqCst) {
            capture::controls::restore_saved();
            std::process::exit(130);
        }
    });
    let cat = match load_catalog(&data_dir(&run_args.data_dir)) {
        Ok(c) => c,
        Err(code) => return Ok(code),
    };
    let mut out = output::Output::new(run_args.json, run_args.output.as_deref())?;
    let started = Instant::now();
    let mut p = pipeline::Pipeline::new(&cat, run_args.clone())?;
    if run_args.preview.is_some() && run_args.input.is_some() {
        eprintln!("mtgcat: --preview only works with the camera; ignoring it for --input");
    }
    let code = if let Some(input) = &run_args.input {
        let mut src = capture::files::FileSource::new(input, 0.25)?;
        let c = pipeline::run(&mut p, &mut src, &mut out, false)?;
        if !run_args.quiet {
            eprintln!("mtgcat: {}", pipeline::summary(&p, started.elapsed()));
        }
        c
    } else {
        let dev = run_args.device.clone().unwrap_or_else(capture::v4l::default_device);
        let (w, h) = parse_size(&run_args.size);
        let hub = run_args.preview.as_ref().map(|_| {
            preview::Hub::new(preview::PreviewConfig { fps: run_args.preview_fps.clamp(0.5, 30.0), width: run_args.preview_width.clamp(160, 1920), ..Default::default() })
        });
        // Remember the camera's focus/exposure settings before the stream starts (starting it
        // resets autofocus on this camera), and put them back on exit.
        let _restore_controls = capture::controls::RestoreGuard;
        if let Ok(c) = capture::controls::Cam::open(&dev) {
            c.remember(&capture::controls::MANAGED);
        }
        let mut src = match capture::v4l::CameraSource::open(&dev, w, h, &run_args.format, hub.clone()) {
            Ok(s) => s,
            Err(e) => {
                capture::controls::forget_saved(); // nothing was changed; do not touch a camera someone else is using
                eprintln!("mtgcat: {e:#}");
                return Ok(4);
            }
        };
        if !run_args.quiet {
            eprintln!("mtgcat: camera {}", src.description);
        }
        setup_camera_controls(&dev, &run_args, &mut p);
        if let (Some(hub), Some(addr)) = (&hub, &run_args.preview) {
            let bound = preview::start(hub, addr)?;
            if !run_args.quiet {
                eprintln!("mtgcat: preview at http://{bound}/  (mpv --profile=low-latency --demuxer-lavf-format=mpjpeg http://{bound}/)");
                if preview::is_exposed(addr) {
                    eprintln!("mtgcat: warning: {addr} is reachable from other machines and the preview has no password");
                }
            }
            p.preview = Some(hub.clone());
        }
        let c = pipeline::run(&mut p, &mut src, &mut out, true);
        if let Some(h) = &hub {
            h.shutdown();
        }
        let c = c?;
        if run_args.verbose > 0 {
            eprintln!("mtgcat: {}", pipeline::summary(&p, started.elapsed()));
        }
        c
    };
    Ok(code)
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("mtgcat: error: {e:#}");
            std::process::exit(1);
        }
    }
}
