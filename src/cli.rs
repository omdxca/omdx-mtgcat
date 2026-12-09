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

#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    /// Camera device (default: first /dev/v4l/by-id/*-video-index0, else /dev/video0)
    #[arg(short = 'd', long)]
    pub device: Option<String>,
    /// Capture size WxH
    #[arg(long, default_value = "1920x1080")]
    pub size: String,
    /// Pixel format: auto (MJPG, then YUYV), mjpg, yuyv
    #[arg(long, default_value = "auto")]
    pub format: String,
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
    /// One JSON object per line (events: card, corrected)
    #[arg(long)]
    pub json: bool,
    /// Also append printed lines to this file (text, or JSONL with --json)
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
