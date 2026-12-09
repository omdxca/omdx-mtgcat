mod capture;
mod catalog;
mod cli;
mod output;
mod pipeline;
mod read;
mod stream;
mod tracker;
mod vision;
mod vote;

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

fn parse_size(s: &str) -> (u32, u32) {
    s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((1920, 1080))
}

fn real_main() -> Result<i32> {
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
        Some(Command::Run(r)) => r,
        None => cli.run,
    };
    let _ = ctrlc::set_handler(|| {
        if INTERRUPTED.swap(true, Ordering::SeqCst) {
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
        let mut src = match capture::v4l::CameraSource::open(&dev, w, h, &run_args.format) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("mtgcat: {e:#}");
                return Ok(4);
            }
        };
        if !run_args.quiet {
            eprintln!("mtgcat: camera {}", src.description);
        }
        let c = pipeline::run(&mut p, &mut src, &mut out, true)?;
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
