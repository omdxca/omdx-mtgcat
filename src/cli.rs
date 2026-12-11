// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "mtgcat", version, about = "Print the name of the Magic: The Gathering card in front of a USB camera")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    #[command(flatten)]
    pub run: RunArgs,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Watch the camera (or --input) and print card names (default)
    Run(RunArgs),
    /// Card-name data (Scryfall oracle_cards)
    Data {
        #[command(subcommand)]
        cmd: DataCmd,
    },
    /// Show the best name matches for a piece of text
    Match {
        text: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Picture index for --method image (built from Scryfall small images)
    Index {
        #[command(subcommand)]
        cmd: IndexCmd,
    },
    /// Look up a card's price on Scryfall without the camera: a card name (spread over all
    /// printings) or a Scryfall card id (that printing)
    Price {
        /// Exact card name, or a Scryfall card id (uuid)
        query: String,
        /// Print the `price` event as JSON, with the per-printing list
        #[arg(long)]
        json: bool,
        /// Cache directory (default ~/.cache/mtgcat/prices); "none" = no cache
        #[arg(long, value_name = "DIR|none")]
        price_cache: Option<String>,
        /// Where prices come from: auto (newest local snapshot, else the API), local, api
        #[arg(long, value_enum, default_value_t = PriceSource::Auto)]
        price_source: PriceSource,
    },
    /// List capture-capable V4L2 devices
    Devices,
    /// Show the camera preview in mpv, in kitty (kitty graphics) or in a window, and leave the terminal clean
    Mpv(ViewerArgs),
    /// Show the camera preview in VLC
    Vlc(ViewerArgs),
    /// Show the camera's controls and current values; optionally set focus/exposure and leave them
    Camera {
        #[arg(short, long)]
        device: Option<String>,
        /// auto = continuous autofocus on; N = autofocus off at focus_absolute N
        #[arg(long, value_name = "auto|N")]
        focus: Option<String>,
        /// auto = automatic exposure; N = manual exposure_time_absolute N (units of 100 us)
        #[arg(long, value_name = "auto|N")]
        exposure: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DataCmd {
    /// Download or refresh the card-name index from Scryfall
    Update {
        /// Refetch even if the local copy is fresh
        #[arg(long)]
        force: bool,
        /// Also index tokens
        #[arg(long)]
        include_tokens: bool,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Show where the index is and how old it is
    Status {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub enum IndexCmd {
    /// Build (or rebuild) the picture index from the downloaded Scryfall small
    /// images (scripts/fetch-scryfall-images.sh). Runs on all cores.
    Build {
        /// Which download to index: unique_artwork (one image per artwork, the default)
        /// or default_cards (every printing: better --set answers, about twice the size).
        /// Must match the fetch script's -b
        #[arg(long, default_value = crate::art::index::DEFAULT_BULK, value_name = "unique_artwork|default_cards")]
        bulk: String,
        /// Image directory (default <data-dir>/images/<bulk>/small)
        #[arg(long)]
        images: Option<PathBuf>,
        /// Manifest written by the fetch script (default <data-dir>/images/<bulk>-small.tsv)
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Scryfall bulk file for names, oracle ids, faces and artwork ids (default <data-dir>/images/<bulk>.jsonl)
        #[arg(long)]
        bulk_file: Option<PathBuf>,
        /// Keypoints stored per image (more = larger index, slightly better re-ranking)
        #[arg(long, default_value_t = crate::art::index::DEFAULT_KEYPOINTS)]
        keypoints: usize,
        /// Worker threads (default: all cores)
        #[arg(short = 'j', long)]
        jobs: Option<usize>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(short, long)]
        quiet: bool,
    },
    /// Show where the picture index is, its size and when it was built
    Info {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Match card images or camera frames against the index and show the top candidates
    Query {
        /// Image files: a camera frame (the card is found first) or a card scan
        files: Vec<PathBuf>,
        /// Candidates to show
        #[arg(short = 'n', long, default_value_t = 5)]
        top: usize,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[command(flatten)]
        m: ArtArgs,
    },
    /// Accuracy and timing over the recorded frames, synthetic photos and stills in samples/
    Eval {
        /// Directory holding samples/ (default: current directory)
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Query list (default <root>/tests/art-queries.tsv)
        #[arg(long)]
        queries: Option<PathBuf>,
        /// Random jitter / glare trials per recorded frame
        #[arg(long, default_value_t = 8)]
        trials: usize,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(short, long)]
        verbose: bool,
        #[command(flatten)]
        m: ArtArgs,
    },
}

/// Picture-matching settings (shared by `run --method image|both` and `index query|eval`).
#[derive(Args, Debug, Clone)]
pub struct ArtArgs {
    /// Picture matching: candidates kept from the quick comparison for keypoint re-ranking
    #[arg(long, default_value_t = 50, value_name = "N")]
    pub shortlist: usize,
    /// Picture matching: keypoints taken from the camera card
    #[arg(long, default_value_t = 800, value_name = "N")]
    pub query_keypoints: usize,
    /// Picture matching: inliers the best picture needs to be accepted
    #[arg(long, default_value_t = 30, value_name = "N")]
    pub min_inliers: u32,
    /// Picture matching: ... and how many times the best different card's inliers
    #[arg(long, default_value_t = 2.0, value_name = "X")]
    pub inlier_ratio: f32,
    /// Picture matching: part of the camera card to match, as x0,y0,x1,y1 fractions
    #[arg(long, default_value = "0,0,1,1", value_name = "X0,Y0,X1,Y1", hide = true)]
    pub match_region: String,
}

impl ArtArgs {
    pub fn config(&self) -> crate::art::MatchConfig {
        crate::art::MatchConfig { shortlist: self.shortlist.max(1), query_keypoints: self.query_keypoints.max(10), min_inliers: self.min_inliers, ratio: self.inlier_ratio, region: parse_region(&self.match_region) }
    }
}

fn parse_region(s: &str) -> (f32, f32, f32, f32) {
    let v: Vec<f32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    if v.len() == 4 { (v[0], v[1], v[2], v[3]) } else { (0.0, 0.0, 1.0, 1.0) }
}

/// How a card is recognised.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Read the title (tesseract, vision model)
    Text,
    /// Match the card's picture against the Scryfall image index (`mtgcat index build`)
    Image,
    /// Picture first; read the title when the picture is not conclusive; report disagreements
    Both,
}

/// `--price-source`
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PriceSource {
    /// Newest local snapshot when it has the card, else the API
    #[default]
    Auto,
    /// Only the newest local snapshot
    Local,
    /// Only the Scryfall API
    Api,
}

impl From<PriceSource> for crate::price::PriceSource {
    fn from(s: PriceSource) -> Self {
        match s {
            PriceSource::Auto => crate::price::PriceSource::Auto,
            PriceSource::Local => crate::price::PriceSource::Local,
            PriceSource::Api => crate::price::PriceSource::Api,
        }
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderMode {
    /// tesseract, then the vision model if reachable and the read is not confident
    Auto,
    Tesseract,
    Vlm,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flip {
    /// Use the image as captured (upright and upside-down are always tried)
    None,
    /// Mirror the image left-right (camera or capture path is mirrored)
    H,
    /// Mirror top-bottom
    V,
    /// Try the normal image first, mirrored versions only when no confident read
    Auto,
}

impl RunArgs {
    /// Several cards in view are looked for (`--max-card-count` 2 or more): the multi-card loop.
    /// 1 (default) is the single-card mode.
    pub fn multi_mode(&self) -> bool {
        self.max_card_count >= 2
    }

    /// The output format from --format / --json; a legacy `--format mjpg|yuyv|auto` is moved to
    /// `pixel_format` (returning a note for stderr).
    pub fn resolve_format(&mut self) -> Result<(crate::format::Format, Option<String>), String> {
        use crate::format::Format;
        let mut note = None;
        let mut chosen = None;
        if let Some(f) = self.format.clone() {
            match Format::parse(&f) {
                Some(x) => chosen = Some(x),
                None if matches!(f.as_str(), "auto" | "mjpg" | "yuyv") => {
                    note = Some(format!("--format {f} chooses the camera pixel format; that is now --pixel-format {f} (--format is the output format: {})", Format::NAMES));
                    self.pixel_format = f;
                }
                None => return Err(format!("--format {f}: expected {}", Format::NAMES)),
            }
        }
        match (chosen, self.json) {
            (Some(f), true) if f != Format::Json => Err(format!("--json means --format json; it cannot be combined with --format {}", self.format.as_deref().unwrap_or(""))),
            (Some(f), _) => Ok((f, note)),
            (None, true) => Ok((Format::Json, note)),
            (None, false) => Ok((Format::Txt, note)),
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    /// Camera device (default: first /dev/v4l/by-id/*-video-index0, else /dev/video0)
    #[arg(short = 'd', long)]
    pub device: Option<String>,
    /// Capture size WxH
    #[arg(long, default_value = "1920x1080")]
    pub size: String,
    /// Camera pixel format: auto (MJPG, then YUYV), mjpg, yuyv
    #[arg(long, default_value = "auto", value_name = "auto|mjpg|yuyv")]
    pub pixel_format: String,
    /// Output format: txt (default), json (one array of events; an -o file is a valid array after
    /// every event and later runs add to it), jsonl (one object per line; what json was before
    /// v0.0.7), yaml (one list, one `- event:` item per event), html (a self-contained page, one table
    /// row per event, closed on a clean exit) or csv (header row, one row per event). Applies to
    /// stdout and -o FILE. (Until v0.0.4 this flag chose the camera pixel format; --format
    /// mjpg|yuyv|auto still works as --pixel-format, with a note)
    #[arg(long, value_name = "txt|json|jsonl|yaml|html|csv")]
    pub format: Option<String>,
    /// Ignore frames for this long after the camera starts (auto-exposure settling)
    #[arg(long, default_value_t = 1.0, value_name = "SECS")]
    pub warmup: f64,
    /// Read image files instead of the camera. Each file is a separate card
    /// unless --sequence is given.
    #[arg(long, value_name = "FILE|DIR")]
    pub input: Option<PathBuf>,
    /// Treat --input files as consecutive camera frames (0.25 s apart): voting,
    /// corrections and swap detection apply as in live mode
    #[arg(long)]
    pub sequence: bool,
    /// Exit after the first card is printed
    #[arg(long)]
    pub once: bool,
    /// Give up after this many seconds (exit 5). 0 = never
    #[arg(long, default_value_t = 0.0, value_name = "SECS")]
    pub timeout: f64,
    /// Same as --format json: one JSON array of events (card, corrected, price, ...). Since v0.0.7;
    /// for one object per line use --format jsonl
    #[arg(long)]
    pub json: bool,
    /// Also write the output to this file, in the --format (txt, json, jsonl, yaml and csv add to an
    /// existing file; an html page is rewritten). json needs the file to be an array already (or
    /// new or empty); yaml from before v0.0.7 (--- documents) is converted to a list (FILE.bak kept)
    #[arg(short = 'o', long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Focus: auto = camera's continuous autofocus; N = fixed focus_absolute; sweep = autofocus off,
    /// search for the sharpest position on the card's title and re-search for new cards
    #[arg(long, default_value = "sweep", value_name = "auto|sweep|N")]
    pub focus: crate::focus::FocusMode,
    /// Remember the last good focus position here and start from it next time
    /// (default ~/.local/state/mtgcat/focus.tsv); "none" = always search from scratch
    #[arg(long, value_name = "FILE|none")]
    pub focus_memory: Option<String>,
    /// With a remembered focus, fine-tune this far each side of it while reading (0 = no fine-tune)
    #[arg(long, default_value_t = 10, value_name = "N")]
    pub focus_tune: i64,
    /// Sharpness that counts as good enough to keep the remembered focus (below it: full search)
    #[arg(long, default_value_t = 20.0)]
    pub focus_min_sharpness: f64,
    /// Exposure: auto (camera default) or N = manual exposure_time_absolute (units of 100 us)
    #[arg(long, default_value = "auto", value_name = "auto|N")]
    pub exposure: String,
    /// Serve an MJPEG preview of the camera with overlays (default 127.0.0.1:8090),
    /// for mpv / VLC / ffplay / a browser while mtgcat owns the camera
    #[arg(long, value_name = "ADDR", num_args = 0..=1, default_missing_value = "127.0.0.1:8090")]
    pub preview: Option<String>,
    /// Preview frame rate cap
    #[arg(long, default_value_t = 10.0, value_name = "FPS")]
    pub preview_fps: f32,
    /// Preview width in pixels (frames are shrunk to this)
    #[arg(long, default_value_t = 960, value_name = "PX")]
    pub preview_width: u32,
    /// Ask before printing each card: Enter accepts, r re-reads
    #[arg(long)]
    pub confirm: bool,
    /// Mirror handling
    #[arg(long, value_enum, default_value_t = Flip::Auto)]
    pub flip: Flip,
    /// Recognise cards by title text, by picture, or both (picture first)
    #[arg(long, value_enum, default_value_t = Method::Text)]
    pub method: Method,
    #[command(flatten)]
    pub art: ArtArgs,
    /// Also print the set and collector number of the matched printing, e.g.
    /// "Strix Serenade (mh3 #71)" (picture matches only; JSON gains set fields)
    #[arg(long)]
    pub set: bool,
    /// With --set: do not try to settle ambiguous sets from the card itself (collector line,
    /// printing marks such as promo stamps); report every candidate printing instead
    #[arg(long)]
    pub no_settle_set: bool,
    /// With --set (camera, one card): when a card's set stays ambiguous, take a few frames in the
    /// camera's largest mode (2304x1536 YUYV on the C920; about 3 s, the preview holds its last
    /// frame meanwhile) and read the collector line there; once per card, then back to --size.
    /// auto (default): when the camera has a mode bigger than --size; off: never
    #[arg(long, default_value = "auto", value_parser = ["auto", "off"], value_name = "auto|off")]
    pub hires_still: String,
    /// --hires-still: how long the set must stay ambiguous before a still is taken
    #[arg(long, default_value_t = 1.0, value_name = "SECS")]
    pub hires_still_after: f64,
    /// Also look up the card's price on Scryfall (live API, cached 24 h) and print it on its own line
    /// after the name: `$1.23 (foil $4.56)` for a known printing (with --set), else the spread over all
    /// printings, `$0.25-$14.99 across 23 prints`. json, jsonl and yaml get a `price` object in the card's item (csv: the price columns, html: the cell)
    #[arg(long)]
    pub price: bool,
    /// Where --price keeps its 24 h cache (default ~/.cache/mtgcat/prices); "none" = no cache
    #[arg(long, value_name = "DIR|none")]
    pub price_cache: Option<String>,
    /// Where prices come from: auto = the newest local snapshot (`scripts/fetch-scryfall-prices.sh`, ~/.local/share/mtgcat/prices/YYYY-MM-DD) when it has the card, else Scryfall's API; local = only the snapshot; api = only the API (both use the 24 h cache)
    #[arg(long, value_enum, default_value_t = PriceSource::Auto)]
    pub price_source: PriceSource,
    /// Also print the card's Scryfall page URL (the matched printing's page for a picture match,
    /// else the card's own page); JSON gains `scryfall_uri`
    #[arg(long)]
    pub link: bool,
    /// Print each card only the first time it is seen: in this run, and (with -o FILE, txt, json,
    /// yaml or csv) in earlier runs that wrote that file. Key: the card name; with --set, the printing
    /// (name, set, collector number) when the picture match knows it exactly, else the name. A
    /// correction is printed even when the corrected-to card was seen before; the wrong name is
    /// forgotten if only this session printed it. Repeats get no price lookup
    #[arg(long)]
    pub unique: bool,
    /// With --unique: do not load the cards already in the -o file (start this run's list empty;
    /// the file is still appended to). Without it, use a new file to start fresh
    #[arg(long, requires = "unique")]
    pub unique_reset: bool,
    /// How many cards can be in view at any one time: 0 up to K. K = 1 (default): the single-card
    /// mode, the most card-like outline only. K >= 2: find and follow up to K cards in view (side
    /// by side, a binder page). Each card has its own session, votes and corrections; events carry
    /// its `track` number and `bbox` (x0,y0,x1,y1 frame pixels). The detector and card selection
    /// keep at most K cards per frame, best-scoring first. Reads are shared out between the cards
    /// (the ones without a name first), so each card takes longer than alone
    #[arg(long, default_value_t = 1, value_name = "K", value_parser = clap::value_parser!(u32).range(1..))]
    pub max_card_count: u32,
    /// Show each recognized card's USD price on the --preview overlay (a Scryfall lookup per card,
    /// also for --unique repeats). Does not print prices; --price does that
    #[arg(long)]
    pub include_price_preview: bool,
    /// Hide the "Unique: N" count in the top-right corner of the --preview overlay: the distinct
    /// cards printed so far by this run (a session is one run of mtgcat). Same key as --unique: the
    /// card name, or with --set the printing when it is known exactly. A correction moves the count
    /// from the wrong name to the right one; cards loaded from an existing -o file by --unique are
    /// not counted
    #[arg(long)]
    pub no_count_preview: bool,
    /// Do not save a JPEG of each printed card (saved by default: one folder per run,
    /// ~/.local/share/mtgcat/scans/<run start>/, XDG_DATA_HOME honoured)
    #[arg(long, conflicts_with = "save_scans")]
    pub no_save_scans: bool,
    /// Save the JPEG of each printed card in this folder (instead of a new folder per run under
    /// ~/.local/share/mtgcat/scans/)
    #[arg(long, value_name = "DIR")]
    pub save_scans: Option<PathBuf>,
    /// Title reader for --method text|both
    #[arg(long, value_enum, default_value_t = ReaderMode::Auto)]
    pub reader: ReaderMode,
    /// OpenAI-compatible endpoint of a vision model
    #[arg(long, default_value = "http://127.0.0.1:8081/v1")]
    pub endpoint: String,
    #[arg(long, default_value = "qwen2.5-vl-3b-instruct")]
    pub model: String,
    /// Minimum seconds between vision-model calls once a name is printed (before that,
    /// one request follows another while the card is unread)
    #[arg(long, default_value_t = 2.0, value_name = "SECS")]
    pub vlm_interval: f64,
    /// Shrink the title strip to this width before sending it to the vision model
    /// (fewer image tokens: faster). 0 = send as is
    #[arg(long, default_value_t = 448, value_name = "PX")]
    pub vlm_width: u32,

    // --- thresholds ---
    /// Min fuzzy match score (0..1) for a confident read
    #[arg(long, default_value_t = 0.85)]
    pub min_score: f32,
    /// Min lead of the best name over the best different name
    #[arg(long, default_value_t = 0.06)]
    pub min_margin: f32,
    /// Looser rule for garbled stylised titles: accept this match score ...
    #[arg(long, default_value_t = 0.72)]
    pub loose_score: f32,
    /// ... when the best name leads the next different name by this much (0 = rule off)
    #[arg(long, default_value_t = 0.15)]
    pub loose_margin: f32,
    /// Min tesseract confidence (0..100)
    #[arg(long, default_value_t = 25.0)]
    pub min_ocr_conf: f32,
    /// Min title-strip sharpness (variance of Laplacian)
    #[arg(long, default_value_t = 20.0)]
    pub min_sharpness: f32,
    /// Min sharpness for sending a frame to the vision model (it reads softer
    /// images than tesseract)
    #[arg(long, default_value_t = 3.0)]
    pub vlm_min_sharpness: f32,
    /// Max fraction of blown-out pixels in the title strip
    #[arg(long, default_value_t = 0.08)]
    pub max_glare: f32,
    /// Confident reads of the same name needed before printing
    #[arg(long, default_value_t = 3)]
    pub votes: u32,
    /// Print early after this many strong reads (exact real card name with a clear lead,
    /// from tesseract or the vision model) when no other name was read. 0 = off
    #[arg(long, default_value_t = 2)]
    pub fast_votes: u32,
    /// Lead over the next different name that makes an exact read strong
    #[arg(long, default_value_t = 0.05)]
    pub fast_margin: f32,
    /// Extra votes a different name needs over the printed one to correct it
    #[arg(long, default_value_t = 2)]
    pub correction_margin: u32,
    /// Seconds without a card before the session ends
    #[arg(long, default_value_t = 0.8)]
    pub absent: f64,
    /// Art-hash bit difference (of 64) that signals a different card
    #[arg(long, default_value_t = 20)]
    pub swap_bits: u32,
    /// Minimum seconds between OCR attempts
    #[arg(long, default_value_t = 0.2)]
    pub read_interval: f64,

    /// Card data directory (default ~/.local/share/mtgcat)
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// Save warped cards and title strips here
    #[arg(long)]
    pub debug_dir: Option<PathBuf>,
    /// More logging on stderr (-v reads, -vv every frame)
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,
    /// Only errors on stderr
    #[arg(short, long)]
    pub quiet: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpvVo {
    /// kitty graphics when running inside kitty ($KITTY_WINDOW_ID or TERM=*kitty*), else a normal window
    Auto,
    /// Draw in the terminal with the kitty graphics protocol
    Kitty,
    /// Normal mpv window (gpu)
    Window,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamesMode {
    /// Live, except when mpv draws in this terminal (then on exit, after the terminal is restored)
    Auto,
    /// Pass card names to stdout as they are printed
    Live,
    /// Hold card names back and print them on stdout after the player exits
    After,
}

/// `mtgcat mpv [OPTIONS] [READER_OPTIONS] [-- PLAYER_OPTIONS]` and the same for `vlc`.
/// Everything after the subcommand is collected here and sorted by viewer::split_args: viewer
/// options (--preview, --vo, --names, --cvlc, --wait), reader options for the preview reader that
/// is started when no preview is running (--focus, -d, -o, --json, ...), and after `--` the
/// player's own options.
#[derive(Args, Debug)]
pub struct ViewerArgs {
    /// Viewer options: --preview ADDR (default 127.0.0.1:8090), --vo auto|kitty|window (mpv),
    /// --names auto|live|after, --cvlc (vlc), --wait SECS.
    /// Reader options for the preview reader started when no preview is running: --focus, -d,
    /// -o FILE, --json, ... After `--`: options passed to mpv or VLC unchanged.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "READER_OPTIONS [-- PLAYER_OPTIONS]")]
    pub rest: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Format;

    fn run(args: &[&str]) -> RunArgs {
        let mut v = vec!["mtgcat"];
        v.extend(args);
        Cli::parse_from(v).run
    }

    #[test]
    fn output_format_choices() {
        assert_eq!(run(&[]).resolve_format().unwrap().0, Format::Txt);
        assert_eq!(run(&["--json"]).resolve_format().unwrap().0, Format::Json);
        assert_eq!(run(&["--format", "json"]).resolve_format().unwrap().0, Format::Json);
        assert_eq!(run(&["--format", "yaml"]).resolve_format().unwrap().0, Format::Yaml);
        assert_eq!(run(&["--format", "HTML"]).resolve_format().unwrap().0, Format::Html);
        assert_eq!(run(&["--format", "csv", "--link", "--price"]).resolve_format().unwrap().0, Format::Csv);
        assert_eq!(run(&["--json", "--format", "json"]).resolve_format().unwrap().0, Format::Json);
        assert!(run(&["--json", "--format", "csv"]).resolve_format().is_err());
        assert_eq!(run(&["--format", "jsonl"]).resolve_format().unwrap().0, Format::Jsonl);
        assert!(run(&["--json", "--format", "jsonl"]).resolve_format().is_err());
        assert!(run(&["--format", "xml"]).resolve_format().unwrap_err().contains("txt, json, jsonl, yaml, html or csv"));
    }

    #[test]
    fn hires_still_defaults_to_auto_and_can_be_turned_off() {
        let a = run(&[]);
        assert_eq!((a.hires_still.as_str(), a.hires_still_after), ("auto", 1.0));
        let a = run(&["--hires-still", "off", "--hires-still-after", "2.5"]);
        assert_eq!((a.hires_still.as_str(), a.hires_still_after), ("off", 2.5));
        assert!(<Cli as clap::Parser>::try_parse_from(["mtgcat", "--hires-still", "maybe"]).is_err());
    }

    #[test]
    fn old_pixel_format_values_still_work() {
        let mut a = run(&["--format", "yuyv"]);
        let (f, note) = a.resolve_format().unwrap();
        assert_eq!(f, Format::Txt);
        assert_eq!(a.pixel_format, "yuyv");
        assert!(note.unwrap().contains("--pixel-format yuyv"));
        let mut a = run(&["--pixel-format", "mjpg", "--format", "csv"]);
        assert_eq!(a.resolve_format().unwrap().0, Format::Csv);
        assert_eq!(a.pixel_format, "mjpg");
        assert_eq!(run(&[]).pixel_format, "auto");
    }
}


#[cfg(test)]
mod scan_flag_tests {
    use super::*;

    #[test]
    fn max_card_count_flag_and_mode() {
        let r = Cli::try_parse_from(["mtgcat"]).unwrap().run;
        assert_eq!(r.max_card_count, 1);
        assert!(!r.multi_mode(), "default 1 is the single-card mode");
        let r = Cli::try_parse_from(["mtgcat", "--max-card-count", "1"]).unwrap().run;
        assert!(!r.multi_mode());
        let r = Cli::try_parse_from(["mtgcat", "--max-card-count", "4"]).unwrap().run;
        assert_eq!(r.max_card_count, 4);
        assert!(r.multi_mode(), "2 or more is the multi-card mode");
        assert!(Cli::try_parse_from(["mtgcat", "--max-card-count", "0"]).is_err(), "K >= 1");
        assert!(Cli::try_parse_from(["mtgcat", "--multiple-cards"]).is_err(), "removed, no alias");
        assert!(Cli::try_parse_from(["mtgcat", "--max-cards", "4"]).is_err(), "removed");
    }

    #[test]
    fn price_source_flag() {
        let r = Cli::try_parse_from(["mtgcat"]).unwrap().run;
        assert_eq!(r.price_source, PriceSource::Auto, "default auto");
        let r = Cli::try_parse_from(["mtgcat", "--price", "--price-source", "local"]).unwrap().run;
        assert_eq!(r.price_source, PriceSource::Local);
        let c = Cli::try_parse_from(["mtgcat", "price", "Fog", "--price-source", "api"]).unwrap();
        assert!(matches!(c.command, Some(Command::Price { price_source: PriceSource::Api, .. })));
        assert!(Cli::try_parse_from(["mtgcat", "price", "Fog", "--price-source", "disk"]).is_err());
    }

    #[test]
    fn save_scans_flags() {
        let r = Cli::try_parse_from(["mtgcat"]).unwrap().run;
        assert!(!r.no_save_scans && r.save_scans.is_none(), "saving is on by default");
        let r = Cli::try_parse_from(["mtgcat", "--no-save-scans"]).unwrap().run;
        assert!(r.no_save_scans);
        let r = Cli::try_parse_from(["mtgcat", "--save-scans", "/tmp/s"]).unwrap().run;
        assert_eq!(r.save_scans.as_deref(), Some(std::path::Path::new("/tmp/s")));
        assert!(Cli::try_parse_from(["mtgcat", "--save-scans", "/tmp/s", "--no-save-scans"]).is_err());
    }
}
