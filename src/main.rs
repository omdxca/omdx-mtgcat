// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

mod art;
mod capture;
mod catalog;
mod cli;
mod output;
mod focus;
mod hires;
mod format;
mod link;
mod pipeline;
mod price;
mod price_snapshot;
mod scans;
mod sched;
mod preview;
mod multi;
mod read;
mod stream;
mod tracker;
mod unique;
mod vision;
mod vote;
mod viewer;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Command, DataCmd, IndexCmd};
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

fn mb(b: u64) -> String {
    format!("{:.0} MB", b as f64 / 1e6)
}

fn load_art(dir: &std::path::Path) -> Result<art::ArtIndex, i32> {
    art::ArtIndex::load(dir).map_err(|e| {
        eprintln!("mtgcat: {e:#}");
        3
    })
}

fn index_cmd(cmd: IndexCmd) -> Result<i32> {
    match cmd {
        IndexCmd::Build { bulk, images, manifest, bulk_file, keypoints, jobs, data_dir: d, quiet } => {
            let dir = data_dir(&d);
            if let Some(j) = jobs {
                let _ = rayon::ThreadPoolBuilder::new().num_threads(j.max(1)).build_global();
            }
            let o = art::index::BuildOpts {
                images: images.unwrap_or_else(|| art::index::images_dir(&dir, &bulk)),
                manifest: manifest.unwrap_or_else(|| art::index::manifest_path(&dir, &bulk)),
                bulk: bulk_file.unwrap_or_else(|| art::index::bulk_path(&dir, &bulk)),
                bulk_name: bulk.clone(),
                data_dir: dir.clone(),
                keypoints: keypoints.clamp(10, 2000),
                quiet,
            };
            if !o.images.is_dir() {
                eprintln!("mtgcat: {}", art::index::missing_help(&dir));
                return Ok(3);
            }
            if !quiet {
                eprintln!("mtgcat: building the picture index from {} on {} threads", o.images.display(), rayon::current_num_threads());
            }
            let m = art::index::build(&o)?;
            println!(
                "picture index: {} images ({} skipped) in {:.1}s -> {} ({})",
                m.count,
                m.skipped,
                m.build_secs,
                art::index::index_dir(&dir).display(),
                mb(art::ArtIndex::disk_bytes(&dir))
            );
            Ok(0)
        }
        IndexCmd::Info { data_dir: d } => {
            let dir = data_dir(&d);
            match art::index::read_meta(&dir) {
                Some(m) => {
                    let age_h = (output::now_ts() as u64).saturating_sub(m.built_at) / 3600;
                    println!(
                        "dir: {}\nsource: {} (other printings {})\nimages: {}\nskipped: {}\nkeypoints: {} total, up to {} per image\nsize on disk: {}\nbuilt: {} h ago in {:.1}s\nimages from: {}\nmanifest: {}",
                        art::index::index_dir(&dir).display(),
                        if m.bulk.is_empty() { "unique_artwork" } else { m.bulk.as_str() },
                        if m.printings_known { "known: --set can say when a set is exact" } else { "not known: --set answers are marked unknown (fetch default_cards to fix)" },
                        m.count,
                        m.skipped,
                        m.keypoints_total,
                        m.keypoints_max,
                        mb(art::ArtIndex::disk_bytes(&dir)),
                        age_h,
                        m.build_secs,
                        m.images,
                        m.manifest
                    );
                    Ok(0)
                }
                None => {
                    println!("{}", art::index::missing_help(&dir));
                    Ok(3)
                }
            }
        }
        IndexCmd::Query { files, top, data_dir: d, m } => {
            let t0 = Instant::now();
            let ix = match load_art(&data_dir(&d)) {
                Ok(i) => i,
                Err(c) => return Ok(c),
            };
            eprintln!("mtgcat: index loaded in {} ms", t0.elapsed().as_millis());
            let cfg = m.config();
            let orients = [vision::warp::Orient::Upright, vision::warp::Orient::Rot180, vision::warp::Orient::MirrorH, vision::warp::Orient::MirrorV];
            for f in files {
                let img = image::open(&f)?.to_rgb8();
                let ar = img.height() as f32 / img.width() as f32;
                let quad = if (ar / vision::detect::CARD_ASPECT - 1.0).abs() < 0.06 {
                    let (w, h) = (img.width() as f32, img.height() as f32);
                    Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)])
                } else {
                    vision::detect::detect(&img, &vision::detect::DetectConfig::default(), None).map(|d| d.quad)
                };
                let Some(card) = quad.and_then(|q| vision::warp::warp_card(&img, &q)) else {
                    println!("{}: no card found", f.display());
                    continue;
                };
                let (o, r) = ix.query_oriented(&card, &orients, &cfg);
                println!(
                    "{}: {} ({} inliers, runner-up {}, {}, {:.0} ms = coarse {:.0} + re-rank {:.0})",
                    f.display(),
                    r.best().map_or("-", |c| ix.cards[c.idx].name.as_str()),
                    r.inliers(),
                    r.runner_up,
                    if r.accepted { "accepted".to_string() } else { "not accepted".to_string() } + " " + o.name(),
                    r.ms(),
                    r.coarse_ms,
                    r.rerank_ms
                );
                if let Some(si) = ix.set_info(&r) {
                    println!("  set:{} [{}{}]", si.suffix(), si.set_confidence, if si.set_candidates.is_empty() { String::new() } else { format!(": {}", si.set_candidates.join(", ")) });
                }
                for c in r.candidates.iter().take(top) {
                    let a = &ix.cards[c.idx];
                    println!("  {:4} inliers  coarse #{:<3} {:.3}  {}{}  [{} {}] {}", c.inliers, c.coarse_rank, c.coarse, a.name, a.face.as_ref().map_or(String::new(), |f| format!(" ({f})")), a.set, a.collector_number, a.scryfall_id);
                }
            }
            Ok(0)
        }
        IndexCmd::Eval { root, queries, trials, data_dir: d, verbose, m } => {
            let t0 = Instant::now();
            let ix = match load_art(&data_dir(&d)) {
                Ok(i) => i,
                Err(c) => return Ok(c),
            };
            eprintln!("mtgcat: index loaded in {} ms", t0.elapsed().as_millis());
            let o = art::eval::EvalOpts { queries: queries.unwrap_or_else(|| root.join("tests/art-queries.tsv")), root, trials, cfg: m.config(), verbose };
            print!("{}", art::eval::run(&ix, &o)?);
            Ok(0)
        }
    }
}

/// `mtgcat price NAME|ID`: one lookup, printed like a `--price` answer.
fn price_cmd(query: &str, json: bool, cache: Option<&str>, source: cli::PriceSource) -> Result<i32> {
    let is_id = query.len() == 36 && query.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    let (lookup, scope) = if is_id { (price::Lookup::Print(query.to_string()), price::Scope::Print) } else { (price::Lookup::Name(query.to_string()), price::Scope::AllPrints) };
    let dir = match cache {
        Some("none") => None,
        Some(d) => Some(PathBuf::from(d)),
        None => price::default_cache_dir(),
    };
    match price::PriceClient::new(dir).with_source(source.into(), None).lookup_with_origin(&lookup) {
        Ok((prints, origin)) => {
            let report = price::Report { scope, prints, origin: Some(origin) };
            if json {
                let mut m = serde_json::Map::new();
                m.insert("event".into(), "price".into());
                m.insert("query".into(), query.into());
                m.extend(report.fields());
                println!("{}", serde_json::Value::Object(m));
            } else {
                println!("{}", report.text());
            }
            Ok(0)
        }
        Err(e) => {
            eprintln!("mtgcat: price lookup failed: {e}");
            Ok(6)
        }
    }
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
                    println!("dir: {}\nnames: {}\nscryfall updated_at: {}\nfetched: {} h ago\nsource: {}\ncard links (--link): {}", dir.display(), m.count, m.source_updated_at, age_h, m.source, if m.links { "stored" } else { "not stored: run `mtgcat data update` (v0.0.3 refetches once)" });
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
        Some(Command::Index { cmd }) => return index_cmd(cmd),
        Some(Command::Price { query, json, price_cache, price_source }) => return price_cmd(&query, json, price_cache.as_deref(), price_source),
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
    let mut run_args = run_args;
    let out_format = match run_args.resolve_format() {
        Ok((f, note)) => {
            if let Some(n) = note {
                eprintln!("mtgcat: note: {n}");
            }
            f
        }
        Err(e) => {
            eprintln!("mtgcat: {e}");
            return Ok(2);
        }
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
    if run_args.method != cli::Method::Text && art::index::read_meta(&data_dir(&run_args.data_dir)).is_none() {
        eprintln!("mtgcat: --method {}: {}", if run_args.method == cli::Method::Image { "image" } else { "both" }, art::index::missing_help(&data_dir(&run_args.data_dir)));
        return Ok(3);
    }
    let mut unique = None;
    if run_args.unique {
        let mut u = unique::Unique::new(run_args.set);
        if let (Some(path), false) = (&run_args.output, run_args.unique_reset) {
            if out_format != format::Format::Html {
                match u.preload(path, out_format) {
                    Ok(warnings) => {
                        for w in warnings {
                            eprintln!("mtgcat: warning: {w}");
                        }
                        if run_args.verbose > 0 {
                            eprintln!("mtgcat: --unique: {} card(s) already in {}", u.preloaded, path.display());
                        }
                    }
                    Err(e) => eprintln!("mtgcat: warning: --unique: cannot read {}: {e}", path.display()),
                }
            }
        }
        unique = Some(u);
    }
    let mut out = output::Output::open(out_format, run_args.output.as_deref(), run_args.multi_mode())?;
    if run_args.price {
        out.fold_prices();
    }
    let started = Instant::now();
    let mut p = pipeline::Pipeline::new(&cat, run_args.clone())?;
    if !run_args.no_save_scans {
        let dir = run_args.save_scans.clone().unwrap_or_else(|| scans::default_run_dir(&scans::local_stamp()));
        p.scans = Some(scans::ScanSaver::new(dir));
    }
    out.show_image_in_txt(run_args.verbose > 0);
    if run_args.preview.is_some() && run_args.input.is_some() {
        eprintln!("mtgcat: --preview only works with the camera; ignoring it for --input");
    }
    let code = if let Some(input) = &run_args.input {
        let mut src = capture::files::FileSource::new(input, 0.25)?;
        let c = pipeline::run(&mut p, &mut src, &mut out, false, unique.as_mut());
        out.finish();
        let c = c?;
        if !run_args.quiet {
            eprintln!("mtgcat: {}", pipeline::summary(&p, started.elapsed()));
        }
        c
    } else {
        let dev = run_args.device.clone().unwrap_or_else(capture::v4l::default_device);
        let (w, h) = parse_size(&run_args.size);
        let hub = run_args.preview.as_ref().map(|_| {
            preview::Hub::new(preview::PreviewConfig {
                fps: run_args.preview_fps.clamp(0.5, 30.0),
                width: run_args.preview_width.clamp(160, 1920),
                count_by_set: run_args.set,
                show_count: !run_args.no_count_preview,
                ..Default::default()
            })
        });
        // Remember the camera's focus/exposure settings before the stream starts (starting it
        // resets autofocus on this camera), and put them back on exit.
        let _restore_controls = capture::controls::RestoreGuard;
        if let Ok(c) = capture::controls::Cam::open(&dev) {
            c.remember(&capture::controls::MANAGED);
        }
        let mut src = match capture::v4l::CameraSource::open(&dev, w, h, &run_args.pixel_format, hub.clone()) {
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
        if hub.is_some() {
            // The camera, encoder and HTTP threads exist now: recognition (this thread, the rayon
            // workers and tesseract it starts) yields to them, so the preview keeps flowing.
            sched::lower_current_thread(sched::RECOGNITION_NICE);
        }
        let c = pipeline::run(&mut p, &mut src, &mut out, true, unique.as_mut());
        out.finish();
        if let Some(h) = &hub {
            h.shutdown();
        }
        let c = c?;
        if run_args.verbose > 0 {
            eprintln!("mtgcat: {}", pipeline::summary(&p, started.elapsed()));
        }
        c
    };
    // Write the scan images still queued (process::exit below skips Drop).
    if let Some(s) = p.scans.as_mut() {
        s.finish();
    }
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
