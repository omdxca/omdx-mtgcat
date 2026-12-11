// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Card prices from the Scryfall API (`--price`).
//!
//! - a known printing: `GET /cards/{id}`;
//! - otherwise every printing of the card: `GET /cards/search?q=!"NAME"&unique=prints`, following
//!   `next_page`; the answer is the spread of prices over the printings.
//!
//! API etiquette (https://scryfall.com/docs/api): `User-Agent: mtgcat/<version>`,
//! `Accept: application/json`, at least 100 ms between requests (one process-wide gate, whatever the
//! number of lookups in flight). Parsed answers are cached on disk (`~/.cache/mtgcat/prices/`, XDG)
//! for 24 hours, since Scryfall refreshes prices once a day.
//!
//! Lookups run on a worker thread ([`PriceService`]) so the name is never held up: the pipeline
//! prints the name, submits a job, and prints the price as a separate event when the answer arrives.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const API_BASE: &str = "https://api.scryfall.com";
pub const USER_AGENT: &str = concat!("mtgcat/", env!("CARGO_PKG_VERSION"));
/// Scryfall asks for 50-100 ms between requests; we keep to 100.
pub const MIN_GAP: Duration = Duration::from_millis(100);
pub const CACHE_TTL: Duration = Duration::from_secs(24 * 3600);
/// Safety limit on search pages (175 printings each).
const MAX_PAGES: usize = 12;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// After a network failure no new request is tried for this long (one warning, no repeated waiting).
const OFFLINE_BACKOFF: Duration = Duration::from_secs(30);

/// Prices of one printing (US dollars, euros, MTGO tickets); None = Scryfall has none.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PrintPrice {
    pub id: String,
    pub set: String,
    pub collector_number: String,
    #[serde(default)]
    pub usd: Option<f64>,
    #[serde(default)]
    pub usd_foil: Option<f64>,
    #[serde(default)]
    pub usd_etched: Option<f64>,
    #[serde(default)]
    pub eur: Option<f64>,
    #[serde(default)]
    pub eur_foil: Option<f64>,
    #[serde(default)]
    pub tix: Option<f64>,
}

/// What to look up.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// One printing by Scryfall id.
    Print(String),
    /// Every printing of a card by exact name.
    Name(String),
    /// The printings of a card in one matched set: one printing is chosen (see [`choose_in_set`]).
    Set { name: String, set: String, collector_number: Option<String> },
}

/// The one printing to price for a matched set, out of all printings of the card.
/// The exact collector number when known and in that set; otherwise the set's regular printing:
/// the lowest plain collector number with a non-foil USD price, else the lowest with any USD price
/// (foil or etched, for foil-only printings), else the lowest plain collector number.
pub fn choose_in_set<'a>(prints: &'a [PrintPrice], set: &str, collector_number: Option<&str>) -> Option<&'a PrintPrice> {
    let inset: Vec<&PrintPrice> = prints.iter().filter(|p| p.set.eq_ignore_ascii_case(set)).collect();
    if let Some(cn) = collector_number.filter(|c| !c.is_empty()) {
        if let Some(p) = inset.iter().find(|p| p.collector_number.eq_ignore_ascii_case(cn)) {
            return Some(p);
        }
    }
    let num = |p: &PrintPrice| p.collector_number.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(u64::MAX);
    let plain = |p: &&PrintPrice| p.collector_number.chars().all(|c| c.is_ascii_digit());
    let key = |p: &&PrintPrice| (!plain(p), num(p), p.collector_number.clone());
    let mut order = inset.clone();
    order.sort_by_key(key);
    order
        .iter()
        .find(|p| p.usd.is_some())
        .or_else(|| order.iter().find(|p| p.usd_foil.is_some() || p.usd_etched.is_some()))
        .or_else(|| order.first())
        .copied()
}

/// Narrow a lookup's printings to the answer: a set lookup keeps only its chosen printing.
pub fn narrow(l: &Lookup, prints: Vec<PrintPrice>) -> Vec<PrintPrice> {
    match l {
        Lookup::Set { set, collector_number, .. } => choose_in_set(&prints, set, collector_number.as_deref()).cloned().into_iter().collect(),
        _ => prints,
    }
}

// ---------------------------------------------------------------------------------------------
// Parsing

fn money(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => s.trim().parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// One Scryfall card object.
pub fn parse_card(v: &Value) -> Option<PrintPrice> {
    let id = v.get("id")?.as_str()?.to_string();
    let p = v.get("prices");
    let g = |k: &str| p.and_then(|p| p.get(k)).and_then(money);
    Some(PrintPrice {
        id,
        set: v.get("set").and_then(Value::as_str).unwrap_or("").to_string(),
        collector_number: v.get("collector_number").and_then(Value::as_str).unwrap_or("").to_string(),
        usd: g("usd"),
        usd_foil: g("usd_foil"),
        usd_etched: g("usd_etched"),
        eur: g("eur"),
        eur_foil: g("eur_foil"),
        tix: g("tix"),
    })
}

/// One page of a Scryfall list: the printings and the `next_page` URL (when `has_more`).
pub fn parse_list(v: &Value) -> (Vec<PrintPrice>, Option<String>) {
    let cards = v.get("data").and_then(Value::as_array).map(|a| a.iter().filter_map(parse_card).collect()).unwrap_or_default();
    let next = if v.get("has_more").and_then(Value::as_bool).unwrap_or(false) { v.get("next_page").and_then(Value::as_str).map(str::to_string) } else { None };
    (cards, next)
}

/// `!"NAME"` search expression (exact name; quotes and backslashes escaped).
pub fn exact_name_query(name: &str) -> String {
    format!("!\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

// ---------------------------------------------------------------------------------------------
// Spread

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

/// Min and max of the values that exist (None when none does).
pub fn range(values: impl Iterator<Item = Option<f64>>) -> Option<Range> {
    values.flatten().fold(None, |r: Option<Range>, v| match r {
        None => Some(Range { min: v, max: v }),
        Some(r) => Some(Range { min: r.min.min(v), max: r.max.max(v) }),
    })
}

pub struct Spread {
    /// All printings considered.
    pub prints: usize,
    /// Printings with a USD price.
    pub priced: usize,
    pub usd: Option<Range>,
    pub usd_foil: Option<Range>,
    pub usd_etched: Option<Range>,
    pub eur: Option<Range>,
    pub eur_foil: Option<Range>,
    pub tix: Option<Range>,
}

pub fn spread(prints: &[PrintPrice]) -> Spread {
    let r = |f: fn(&PrintPrice) -> Option<f64>| range(prints.iter().map(f));
    Spread {
        prints: prints.len(),
        priced: prints.iter().filter(|p| p.usd.is_some()).count(),
        usd: r(|p| p.usd),
        usd_foil: r(|p| p.usd_foil),
        usd_etched: r(|p| p.usd_etched),
        eur: r(|p| p.eur),
        eur_foil: r(|p| p.eur_foil),
        tix: r(|p| p.tix),
    }
}

// ---------------------------------------------------------------------------------------------
// Results and their text

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The price of one printing.
    Print,
    /// The spread over every printing of the card.
    AllPrints,
}

/// The answer to one lookup.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub scope: Scope,
    pub prints: Vec<PrintPrice>,
    /// Where the prices came from (None: not recorded, e.g. in tests).
    pub origin: Option<Origin>,
}

fn usd(v: f64) -> String {
    format!("${v:.2}")
}

fn usd_range(r: Range) -> String {
    if (r.max - r.min).abs() < 0.005 {
        usd(r.min)
    } else {
        format!("{}\u{2013}{}", usd(r.min), usd(r.max))
    }
}

impl Report {
    /// Text of the price line: `$1.23 (foil $4.56)` for one printing,
    /// `$0.25–$14.99 across 23 prints (foil $0.60–$40.00)` for the spread.
    pub fn text(&self) -> String {
        match self.scope {
            Scope::Print => match self.prints.first() {
                None => "no price found".to_string(),
                Some(p) => {
                    let mut extra = Vec::new();
                    if let Some(f) = p.usd_foil {
                        extra.push(format!("foil {}", usd(f)));
                    }
                    if let Some(e) = p.usd_etched {
                        extra.push(format!("etched {}", usd(e)));
                    }
                    let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
                    match (p.usd, extra.is_empty()) {
                        (Some(u), _) => format!("{}{extra}", usd(u)),
                        (None, false) => format!("no USD price{extra}"),
                        (None, true) => "no price listed".to_string(),
                    }
                }
            },
            Scope::AllPrints => {
                if self.prints.is_empty() {
                    return "no prints found".to_string();
                }
                let s = spread(&self.prints);
                let n = s.prints;
                let across = format!("across {n} print{}", if n == 1 { "" } else { "s" });
                let mut extra = Vec::new();
                if s.usd.is_some() && s.priced != n {
                    extra.push(format!("{} priced", s.priced));
                }
                if let Some(r) = s.usd_foil {
                    extra.push(format!("foil {}", usd_range(r)));
                }
                if let Some(r) = s.usd_etched {
                    extra.push(format!("etched {}", usd_range(r)));
                }
                let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
                match s.usd {
                    Some(r) => format!("{} {across}{extra}", usd_range(r)),
                    None if !extra.is_empty() => format!("no USD price {across}{extra}"),
                    None => format!("no price listed {across}"),
                }
            }
        }
    }

    /// Short USD text for the preview (ASCII): `$1.23`, `foil $4.56`, `$0.25-$14.99`.
    pub fn short_usd(&self) -> String {
        let range = |r: Range| if (r.max - r.min).abs() < 0.005 { usd(r.min) } else { format!("{}-{}", usd(r.min), usd(r.max)) };
        match self.scope {
            Scope::Print => match self.prints.first() {
                Some(PrintPrice { usd: Some(u), .. }) => usd(*u),
                Some(PrintPrice { usd_foil: Some(f), .. }) => format!("foil {}", usd(*f)),
                Some(PrintPrice { usd_etched: Some(e), .. }) => format!("etched {}", usd(*e)),
                _ => "no price".to_string(),
            },
            Scope::AllPrints => {
                let s = spread(&self.prints);
                match (s.usd, s.usd_foil) {
                    (Some(r), _) => range(r),
                    (None, Some(f)) => format!("foil {}", range(f)),
                    _ => "no price".to_string(),
                }
            }
        }
    }

    /// The JSON fields of a `price` event (without event/name/session/ts).
    pub fn fields(&self) -> Map<String, Value> {
        let mut m = Map::new();
        let num = |v: f64| json!((v * 100.0).round() / 100.0);
        let put = |m: &mut Map<String, Value>, k: &str, v: Option<f64>| {
            if let Some(v) = v {
                m.insert(k.to_string(), num(v));
            }
        };
        match self.scope {
            Scope::Print => {
                m.insert("scope".into(), json!("print"));
                if let Some(p) = self.prints.first() {
                    m.insert("set".into(), json!(p.set));
                    m.insert("collector_number".into(), json!(p.collector_number));
                    put(&mut m, "usd", p.usd);
                    put(&mut m, "usd_foil", p.usd_foil);
                    put(&mut m, "usd_etched", p.usd_etched);
                    put(&mut m, "eur", p.eur);
                    put(&mut m, "eur_foil", p.eur_foil);
                    put(&mut m, "tix", p.tix);
                }
            }
            Scope::AllPrints => {
                m.insert("scope".into(), json!("all_prints"));
                let s = spread(&self.prints);
                m.insert("print_count".into(), json!(s.prints));
                m.insert("priced_count".into(), json!(s.priced));
                for (k, r) in [("usd", s.usd), ("usd_foil", s.usd_foil), ("usd_etched", s.usd_etched), ("eur", s.eur), ("eur_foil", s.eur_foil), ("tix", s.tix)] {
                    if let Some(r) = r {
                        m.insert(format!("{k}_min"), num(r.min));
                        m.insert(format!("{k}_max"), num(r.max));
                    }
                }
                let arr: Vec<Value> = self
                    .prints
                    .iter()
                    .map(|p| {
                        let mut e = Map::new();
                        e.insert("set".into(), json!(p.set));
                        e.insert("collector_number".into(), json!(p.collector_number));
                        e.insert("id".into(), json!(p.id));
                        put(&mut e, "usd", p.usd);
                        put(&mut e, "usd_foil", p.usd_foil);
                        put(&mut e, "usd_etched", p.usd_etched);
                        put(&mut e, "eur", p.eur);
                        put(&mut e, "eur_foil", p.eur_foil);
                        put(&mut e, "tix", p.tix);
                        Value::Object(e)
                    })
                    .collect();
                m.insert("prices".into(), Value::Array(arr));
            }
        }
        if let Some(o) = &self.origin {
            m.insert("price_source".into(), json!(o.name()));
            if let Some(d) = o.snapshot_date() {
                m.insert("snapshot_date".into(), json!(d));
            }
        }
        m
    }
}

// ---------------------------------------------------------------------------------------------
// Request gate

/// Process-wide: no two requests start less than `gap` apart.
pub struct Gate {
    last: Mutex<Option<Instant>>,
}

impl Gate {
    pub const fn new() -> Self {
        Gate { last: Mutex::new(None) }
    }
    /// Block until a request may start, and record that one does.
    pub fn wait(&self, gap: Duration) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = *last {
            let since = t.elapsed();
            if since < gap {
                std::thread::sleep(gap - since);
            }
        }
        *last = Some(Instant::now());
    }
}

static GATE: Gate = Gate::new();

// ---------------------------------------------------------------------------------------------
// Cache

#[derive(Serialize, Deserialize)]
struct CacheFile {
    fetched_at: u64,
    prints: Vec<PrintPrice>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// File name of a lookup's cache entry.
pub fn cache_name(l: &Lookup) -> String {
    match l {
        Lookup::Print(id) => format!("card-{}.json", id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()),
        Lookup::Name(n) => {
            let mut s = crate::link::slug(n);
            s.truncate(40);
            format!("name-{}-{:016x}.json", s.trim_end_matches('-'), fnv(n))
        }
        // A set lookup reads the card's cached list of printings and narrows it afterwards.
        Lookup::Set { name, .. } => cache_name(&Lookup::Name(name.clone())),
    }
}

/// Default cache directory: `$XDG_CACHE_HOME/mtgcat/prices` (`~/.cache/mtgcat/prices`).
pub fn default_cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "mtgcat").map(|p| p.cache_dir().join("prices"))
}

fn cache_read(dir: &Path, l: &Lookup, ttl: Duration) -> Option<Vec<PrintPrice>> {
    let f: CacheFile = serde_json::from_slice(&std::fs::read(dir.join(cache_name(l))).ok()?).ok()?;
    (now_secs().saturating_sub(f.fetched_at) < ttl.as_secs()).then_some(f.prints)
}

fn cache_write(dir: &Path, l: &Lookup, prints: &[PrintPrice]) {
    // Best effort: a cache that cannot be written only costs a request next time.
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let name = cache_name(l);
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let body = serde_json::to_vec(&CacheFile { fetched_at: now_secs(), prints: prints.to_vec() }).unwrap_or_default();
    if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, dir.join(&name)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

// ---------------------------------------------------------------------------------------------
// Client

/// Why a lookup failed.
#[derive(Debug)]
pub enum PriceError {
    /// No connection (DNS, connect, timeout, I/O).
    Network(String),
    /// Scryfall answered with an error status.
    Status(u16),
    Other(String),
}

impl std::fmt::Display for PriceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PriceError::Network(e) => write!(f, "cannot reach Scryfall ({e})"),
            PriceError::Status(429) => write!(f, "Scryfall says too many requests (HTTP 429)"),
            PriceError::Status(c) => write!(f, "Scryfall answered HTTP {c}"),
            PriceError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// `--price-source`: where prices come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PriceSource {
    /// The newest local snapshot when it has the card, else the API (and its 24 h cache).
    #[default]
    Auto,
    /// Only the newest local snapshot.
    Local,
    /// Only the API (and its 24 h cache).
    Api,
}

/// Where an answer came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Snapshot { date: String },
    Api,
}

impl Origin {
    pub fn name(&self) -> &'static str {
        match self {
            Origin::Snapshot { .. } => "snapshot",
            Origin::Api => "api",
        }
    }
    pub fn snapshot_date(&self) -> Option<&str> {
        match self {
            Origin::Snapshot { date } => Some(date),
            Origin::Api => None,
        }
    }
}

pub struct PriceClient {
    agent: ureq::Agent,
    base: String,
    cache: Option<PathBuf>,
    ttl: Duration,
    gap: Duration,
    source: PriceSource,
    /// Snapshot folder root; None = default. Loaded on the first lookup.
    snapshot_root: Option<PathBuf>,
    snapshot: std::sync::OnceLock<Option<crate::price_snapshot::Snapshot>>,
}

impl PriceClient {
    pub fn new(cache: Option<PathBuf>) -> Self {
        Self::with_base(API_BASE, cache, MIN_GAP)
    }

    pub fn with_base(base: &str, cache: Option<PathBuf>, gap: Duration) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(HTTP_TIMEOUT)).user_agent(USER_AGENT).build().into();
        PriceClient { agent, base: base.trim_end_matches('/').to_string(), cache, ttl: CACHE_TTL, gap, source: PriceSource::Auto, snapshot_root: None, snapshot: std::sync::OnceLock::new() }
    }

    fn get(&self, url: &str) -> std::result::Result<Value, PriceError> {
        GATE.wait(self.gap);
        let mut resp = self.agent.get(url).header("Accept", "application/json").call().map_err(|e| match e {
            ureq::Error::StatusCode(c) => PriceError::Status(c),
            other => PriceError::Network(other.to_string()),
        })?;
        resp.body_mut().read_json::<Value>().map_err(|e| PriceError::Other(format!("unreadable Scryfall answer: {e}")))
    }

    /// Set `--price-source` and the snapshot root (None = `$XDG_DATA_HOME/mtgcat/prices`).
    pub fn with_source(mut self, source: PriceSource, snapshot_root: Option<PathBuf>) -> Self {
        self.source = source;
        self.snapshot_root = snapshot_root;
        self
    }

    fn snapshot(&self) -> Option<&crate::price_snapshot::Snapshot> {
        self.snapshot
            .get_or_init(|| {
                let root = self.snapshot_root.clone().unwrap_or_else(crate::price_snapshot::default_prices_dir);
                let (_date, dir) = crate::price_snapshot::newest_snapshot_dir(&root)?;
                match crate::price_snapshot::Snapshot::load(&dir) {
                    Ok(s) => {
                        Some(s)
                    }
                    Err(_) => None,
                }
            })
            .as_ref()
    }

    /// The printings (one for `Lookup::Print`) with their prices, and where they came from.
    pub fn lookup_with_origin(&self, l: &Lookup) -> std::result::Result<(Vec<PrintPrice>, Origin), PriceError> {
        if self.source != PriceSource::Api {
            if let Some(s) = self.snapshot() {
                let hit = match l {
                    Lookup::Print(id) => s.print(id),
                    Lookup::Name(name) => s.by_name(name),
                    Lookup::Set { name, .. } => s.by_name(name),
                };
                if let Some(prints) = hit {
                    return Ok((prints, Origin::Snapshot { date: s.date.clone() }));
                }
            }
            if self.source == PriceSource::Local {
                return Err(PriceError::Other(match self.snapshot() {
                    Some(s) => format!("not in the local price snapshot of {}", s.date),
                    None => "no local price snapshot (run scripts/fetch-scryfall-prices.sh)".to_string(),
                }));
            }
        }
        self.lookup_api(l).map(|p| (p, Origin::Api))
    }

    fn lookup_with_origin_narrowed(&self, l: &Lookup) -> std::result::Result<(Vec<PrintPrice>, Origin), PriceError> {
        self.lookup_with_origin(l).map(|(p, o)| (narrow(l, p), o))
    }

    /// The printings (one for `Lookup::Print`) with their prices, from the snapshot or the API.
    pub fn lookup(&self, l: &Lookup) -> std::result::Result<Vec<PrintPrice>, PriceError> {
        self.lookup_with_origin(l).map(|(p, _)| p)
    }

    fn lookup_api(&self, l: &Lookup) -> std::result::Result<Vec<PrintPrice>, PriceError> {
        if let Some(c) = self.cache.as_deref().and_then(|d| cache_read(d, l, self.ttl)) {
            return Ok(c);
        }
        let prints = match l {
            Lookup::Print(id) => {
                let v = self.get(&format!("{}/cards/{}", self.base, crate::link::pct(id)))?;
                vec![parse_card(&v).ok_or_else(|| PriceError::Other("Scryfall card without an id".into()))?]
            }
            Lookup::Name(name) | Lookup::Set { name, .. } => {
                let mut url = format!("{}/cards/search?q={}&unique=prints&order=released", self.base, crate::link::pct(&exact_name_query(name)));
                let mut all = Vec::new();
                for _ in 0..MAX_PAGES {
                    let v = match self.get(&url) {
                        Ok(v) => v,
                        Err(PriceError::Status(404)) => break, // no card of that name
                        Err(e) => return Err(e),
                    };
                    let (mut page, next) = parse_list(&v);
                    all.append(&mut page);
                    match next {
                        // Only follow pages on the same server.
                        Some(n) if n.starts_with(&format!("{}/", self.base)) => url = n,
                        _ => break,
                    }
                }
                all
            }
        };
        if let Some(d) = &self.cache {
            cache_write(d, l, &prints);
        }
        Ok(prints)
    }
}

// ---------------------------------------------------------------------------------------------
// Worker thread

/// One card to price. `tag` identifies it to the caller.
#[derive(Debug, Clone)]
pub struct Job {
    pub tag: u64,
    pub lookup: Lookup,
}

pub struct Done {
    pub job: Job,
    pub result: std::result::Result<Report, String>,
    /// True when the failure was only skipped because the network was already known to be down.
    pub silent: bool,
}

/// Background price lookups: [`submit`](Self::submit) returns at once, [`poll`](Self::poll) collects answers.
pub struct PriceService {
    tx: Option<Sender<Job>>,
    rx: Receiver<Done>,
    pending: usize,
}

impl PriceService {
    pub fn start(client: PriceClient) -> Self {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (done_tx, rx) = mpsc::channel::<Done>();
        std::thread::spawn(move || {
            let mut offline_since: Option<Instant> = None;
            while let Ok(job) = jobs.recv() {
                let mut silent = false;
                let result = if offline_since.is_some_and(|t| t.elapsed() < OFFLINE_BACKOFF) {
                    silent = true;
                    Err("offline".to_string())
                } else {
                    match client.lookup_with_origin_narrowed(&job.lookup) {
                        Ok((prints, origin)) => {
                            offline_since = None;
                            let scope = if matches!(job.lookup, Lookup::Name(_)) { Scope::AllPrints } else { Scope::Print };
                            Ok(Report { scope, prints, origin: Some(origin) })
                        }
                        Err(e) => {
                            if matches!(e, PriceError::Network(_)) {
                                offline_since = Some(Instant::now());
                            }
                            Err(e.to_string())
                        }
                    }
                };
                if done_tx.send(Done { job, result, silent }).is_err() {
                    break;
                }
            }
        });
        PriceService { tx: Some(tx), rx, pending: 0 }
    }

    pub fn submit(&mut self, job: Job) {
        if let Some(tx) = &self.tx {
            if tx.send(job).is_ok() {
                self.pending += 1;
            }
        }
    }

    #[cfg(test)]
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Answers that are ready now.
    pub fn poll(&mut self) -> Vec<Done> {
        let v: Vec<Done> = self.rx.try_iter().collect();
        self.pending = self.pending.saturating_sub(v.len());
        v
    }

    /// Wait for the answers still outstanding (at most `idle` without a new one).
    pub fn drain(&mut self, idle: Duration) -> Vec<Done> {
        let mut out = self.poll();
        while self.pending > 0 {
            match self.rx.recv_timeout(idle) {
                Ok(d) => {
                    self.pending -= 1;
                    out.push(d);
                }
                Err(_) => break,
            }
        }
        out
    }
}

/// Decide what to look up for a printed card.
/// Known printing (a picture match with an exact set, shown because `--set` is on): that printing.
/// Anything else: every printing of the card.
pub fn lookup_for(name: &str, print_id: Option<&str>) -> Lookup {
    match print_id {
        Some(id) => Lookup::Print(id.to_string()),
        None => Lookup::Name(name.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const CARD: &str = include_str!("../tests/fixtures/scryfall-card-strix-mh3-71.json");
    const PAGE1: &str = include_str!("../tests/fixtures/scryfall-search-strix-page1.json");
    const PAGE2: &str = include_str!("../tests/fixtures/scryfall-search-strix-page2.json");

    fn pp(usd: Option<f64>, foil: Option<f64>) -> PrintPrice {
        PrintPrice { id: "i".into(), set: "s".into(), collector_number: "1".into(), usd, usd_foil: foil, ..Default::default() }
    }

    #[test]
    fn short_usd_for_the_preview() {
        let pp = |usd: Option<f64>, foil: Option<f64>| PrintPrice { id: "x".into(), set: "m10".into(), collector_number: "1".into(), usd, usd_foil: foil, ..Default::default() };
        assert_eq!(Report { origin: None, scope: Scope::Print, prints: vec![pp(Some(1.234), Some(5.0))] }.short_usd(), "$1.23");
        assert_eq!(Report { origin: None, scope: Scope::Print, prints: vec![pp(None, Some(5.0))] }.short_usd(), "foil $5.00");
        assert_eq!(Report { origin: None, scope: Scope::Print, prints: vec![] }.short_usd(), "no price");
        assert_eq!(Report { origin: None, scope: Scope::AllPrints, prints: vec![pp(Some(0.25), None), pp(Some(14.99), None), pp(None, None)] }.short_usd(), "$0.25-$14.99");
        assert_eq!(Report { origin: None, scope: Scope::AllPrints, prints: vec![pp(Some(2.0), None)] }.short_usd(), "$2.00");
        assert!(Report { origin: None, scope: Scope::AllPrints, prints: vec![pp(Some(0.25), None), pp(Some(1.0), None)] }.short_usd().is_ascii());
    }

    #[test]
    fn parses_a_card() {
        let p = parse_card(&serde_json::from_str(CARD).unwrap()).unwrap();
        assert_eq!((p.set.as_str(), p.collector_number.as_str()), ("mh3", "71"));
        assert_eq!((p.usd, p.usd_foil, p.usd_etched), (Some(2.03), Some(3.03), None));
        assert_eq!((p.eur, p.eur_foil, p.tix), (Some(2.05), Some(2.88), Some(0.02)));
    }

    #[test]
    fn parses_list_pages_and_next_page() {
        let (a, next) = parse_list(&serde_json::from_str(PAGE1).unwrap());
        assert_eq!(a.len(), 2);
        assert!(next.unwrap().contains("page=2"));
        let (b, next) = parse_list(&serde_json::from_str(PAGE2).unwrap());
        assert_eq!(b.len(), 2);
        assert!(next.is_none());
        assert_eq!(b[1].usd, Some(4.77));
        // a null price stays None, never 0
        assert_eq!(b[0].usd, None);
        assert_eq!(b[0].usd_foil, Some(5.78));
    }

    #[test]
    fn money_strings_and_junk() {
        assert_eq!(money(&json!("0.25")), Some(0.25));
        assert_eq!(money(&json!(null)), None);
        assert_eq!(money(&json!("n/a")), None);
    }

    #[test]
    fn spread_ignores_nulls() {
        let v = vec![pp(Some(2.03), Some(3.03)), pp(Some(1.85), Some(2.66)), pp(None, Some(5.78)), pp(Some(4.77), Some(13.16))];
        let s = spread(&v);
        assert_eq!((s.prints, s.priced), (4, 3));
        assert_eq!(s.usd, Some(Range { min: 1.85, max: 4.77 }));
        assert_eq!(s.usd_foil, Some(Range { min: 2.66, max: 13.16 }));
        assert_eq!(s.usd_etched, None);
        assert_eq!(range(std::iter::empty()), None);
        assert_eq!(range([None, None].into_iter()), None);
        assert_eq!(range([Some(3.0)].into_iter()), Some(Range { min: 3.0, max: 3.0 }));
    }

    #[test]
    fn text_for_one_printing() {
        let r = |p| Report { origin: None, scope: Scope::Print, prints: vec![p] };
        assert_eq!(r(pp(Some(1.23), Some(4.56))).text(), "$1.23 (foil $4.56)");
        assert_eq!(r(pp(Some(1.2), None)).text(), "$1.20");
        assert_eq!(r(pp(None, Some(5.78))).text(), "no USD price (foil $5.78)");
        assert_eq!(r(pp(None, None)).text(), "no price listed");
        let mut e = pp(Some(1.0), Some(2.0));
        e.usd_etched = Some(3.5);
        assert_eq!(r(e).text(), "$1.00 (foil $2.00, etched $3.50)");
        assert_eq!(Report { origin: None, scope: Scope::Print, prints: vec![] }.text(), "no price found");
    }

    #[test]
    fn text_for_a_spread() {
        let many = |v: Vec<PrintPrice>| Report { origin: None, scope: Scope::AllPrints, prints: v }.text();
        assert_eq!(many(vec![pp(Some(0.25), Some(0.6)), pp(Some(14.99), Some(40.0)), pp(Some(3.0), None)]), "$0.25\u{2013}$14.99 across 3 prints (foil $0.60\u{2013}$40.00)");
        assert_eq!(many(vec![pp(Some(0.25), None), pp(None, None), pp(Some(1.0), None)]), "$0.25\u{2013}$1.00 across 3 prints (2 priced)");
        assert_eq!(many(vec![pp(Some(2.0), None), pp(Some(2.0), None)]), "$2.00 across 2 prints");
        assert_eq!(many(vec![pp(Some(2.0), None)]), "$2.00 across 1 print");
        assert_eq!(many(vec![pp(None, Some(5.0)), pp(None, Some(7.0))]), "no USD price across 2 prints (foil $5.00\u{2013}$7.00)");
        assert_eq!(many(vec![pp(None, None)]), "no price listed across 1 print");
        assert_eq!(many(vec![]), "no prints found");
    }

    #[test]
    fn json_fields() {
        let single = Report { origin: None, scope: Scope::Print, prints: vec![PrintPrice { eur: Some(2.05), tix: Some(0.02), ..pp(Some(2.03), Some(3.03)) }] }.fields();
        assert_eq!(single["scope"], "print");
        assert_eq!(single["usd"], 2.03);
        assert_eq!(single["eur"], 2.05);
        assert_eq!(single["tix"], 0.02);
        assert!(single.get("usd_etched").is_none());
        let all = Report { origin: None, scope: Scope::AllPrints, prints: vec![pp(Some(1.0), None), pp(None, Some(3.0)), pp(Some(9.0), None)] }.fields();
        assert_eq!(all["scope"], "all_prints");
        assert_eq!((all["print_count"].clone(), all["priced_count"].clone()), (json!(3), json!(2)));
        assert_eq!((all["usd_min"].clone(), all["usd_max"].clone()), (json!(1.0), json!(9.0)));
        let arr = all["prices"].as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[1]["usd_foil"], 3.0);
        assert!(arr[1].get("usd").is_none());
        assert_eq!(arr[0]["set"], "s");
    }

    #[test]
    fn query_and_cache_names() {
        assert_eq!(exact_name_query("Strix Serenade"), "!\"Strix Serenade\"");
        assert_eq!(exact_name_query("\"Ach! Hans, Run!\""), "!\"\\\"Ach! Hans, Run!\\\"\"");
        assert_eq!(cache_name(&Lookup::Print("42ac5ac7-b2f9".into())), "card-42ac5ac7-b2f9.json");
        let n = cache_name(&Lookup::Name("Fire // Ice".into()));
        assert!(n.starts_with("name-fire-ice-") && n.ends_with(".json"), "{n}");
        assert_ne!(cache_name(&Lookup::Name("A".into())), cache_name(&Lookup::Name("a".into())));
        assert!(!cache_name(&Lookup::Print("../../x".into())).contains('/'));
        assert_eq!(lookup_for("Fog", None), Lookup::Name("Fog".into()));
        assert_eq!(lookup_for("Fog", Some("id")), Lookup::Print("id".into()));
    }

    #[test]
    fn cache_roundtrip_and_expiry() {
        let d = tempfile::tempdir().unwrap();
        let l = Lookup::Name("Fog".into());
        assert!(cache_read(d.path(), &l, CACHE_TTL).is_none());
        cache_write(d.path(), &l, &[pp(Some(1.0), None)]);
        assert_eq!(cache_read(d.path(), &l, CACHE_TTL).unwrap(), vec![pp(Some(1.0), None)]);
        assert!(cache_read(d.path(), &l, Duration::from_secs(0)).is_none(), "expired");
        std::fs::write(d.path().join(cache_name(&l)), "not json").unwrap();
        assert!(cache_read(d.path(), &l, CACHE_TTL).is_none(), "corrupt entry ignored");
    }

    #[test]
    fn gate_spaces_requests() {
        let g = Gate::new();
        let gap = Duration::from_millis(60);
        let t = Instant::now();
        g.wait(gap);
        g.wait(gap);
        g.wait(gap);
        assert!(t.elapsed() >= Duration::from_millis(120), "{:?}", t.elapsed());
    }

    /// A one-shot local stand-in for api.scryfall.com: answers each request from `route(path)`,
    /// and records the request line and headers. No real network.
    struct Stub {
        base: String,
        seen: std::sync::Arc<Mutex<Vec<(String, String, Instant)>>>,
    }

    fn stub(route: impl Fn(&str, &str) -> (u16, String) + Send + 'static, requests: usize) -> Stub {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (s2, b2) = (seen.clone(), base.clone());
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut buf = [0u8; 4096];
                let mut req = String::new();
                while !req.contains("\r\n\r\n") {
                    let n = c.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                s2.lock().unwrap().push((path.clone(), req.clone(), Instant::now()));
                let (code, body) = route(&path, &b2);
                let _ = write!(c, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Stub { base, seen }
    }

    #[test]
    fn client_follows_pages_sends_headers_and_caches() {
        let route = |path: &str, base: &str| -> (u16, String) {
            if path.starts_with("/cards/search") && path.contains("page=2") {
                (200, PAGE2.to_string())
            } else if path.starts_with("/cards/search") {
                (200, PAGE1.replace("http://BASE", base))
            } else {
                (404, "{}".into())
            }
        };
        let s = stub(route, 2);
        let d = tempfile::tempdir().unwrap();
        let c = PriceClient::with_base(&s.base, Some(d.path().to_path_buf()), Duration::from_millis(100)).with_source(PriceSource::Api, None);
        let l = Lookup::Name("Strix Serenade".into());
        let prints = c.lookup(&l).unwrap();
        assert_eq!(prints.len(), 4);
        let report = Report { origin: None, scope: Scope::AllPrints, prints };
        assert_eq!(report.text(), "$1.85\u{2013}$4.77 across 4 prints (3 priced, foil $2.66\u{2013}$13.16)");
        {
            let seen = s.seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            let (p, req, t0) = &seen[0];
            assert!(p.starts_with("/cards/search?q=%21%22Strix%20Serenade%22&unique=prints"), "{p}");
            let low = req.to_ascii_lowercase();
            assert!(low.contains(&format!("user-agent: mtgcat/{}", env!("CARGO_PKG_VERSION"))), "{req}");
            assert!(low.contains("accept: application/json"), "{req}");
            assert!(seen[1].2.duration_since(*t0) >= Duration::from_millis(100), "requests at least 100 ms apart");
        }
        // second lookup is served from the disk cache: the stub would not answer a third request
        assert_eq!(c.lookup(&l).unwrap().len(), 4);
        assert_eq!(s.seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn client_single_print_and_errors() {
        let route = |path: &str, _: &str| -> (u16, String) {
            match path {
                "/cards/42ac5ac7-b2f9-4e6f-af41-7e42ac816374" => (200, CARD.to_string()),
                p if p.starts_with("/cards/search") => (404, "{}".into()),
                _ => (429, "{}".into()),
            }
        };
        let s = stub(route, 3);
        let c = PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(PriceSource::Api, None);
        let one = c.lookup(&Lookup::Print("42ac5ac7-b2f9-4e6f-af41-7e42ac816374".into())).unwrap();
        assert_eq!(Report { origin: None, scope: Scope::Print, prints: one }.text(), "$2.03 (foil $3.03)");
        assert!(c.lookup(&Lookup::Name("No Such Card".into())).unwrap().is_empty(), "404 on search = no such card");
        assert!(matches!(c.lookup(&Lookup::Print("x".into())), Err(PriceError::Status(429))));
    }

    #[test]
    fn offline_is_a_network_error_and_service_backs_off() {
        // nothing listens on this port
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        drop(l);
        let c = PriceClient::with_base(&base, None, Duration::from_millis(1)).with_source(PriceSource::Api, None);
        assert!(matches!(c.lookup(&Lookup::Name("Fog".into())), Err(PriceError::Network(_))));
        let mut svc = PriceService::start(c);
        for tag in 1..=2 {
            svc.submit(Job { tag, lookup: Lookup::Name("Fog".into()) });
        }
        let done = svc.drain(Duration::from_secs(10));
        assert_eq!(done.len(), 2);
        assert!(done[0].result.is_err() && !done[0].silent, "first failure is reported");
        assert!(done[1].result.is_err() && done[1].silent, "then no more attempts or warnings while offline");
        assert_eq!(svc.pending(), 0);
    }
    /// Write a snapshot folder `root/date/prices.jsonl` from Scryfall card objects (as the fetch
    /// script does: prices lifted out of the `prices` object).
    fn write_snapshot(root: &std::path::Path, date: &str, cards: &[Value]) {
        let d = root.join(date);
        std::fs::create_dir_all(&d).unwrap();
        let mut out = String::new();
        for c in cards {
            let p = c.get("prices").cloned().unwrap_or(json!({}));
            let g = |k: &str| p.get(k).cloned().unwrap_or(Value::Null);
            let row = json!({"id": c["id"], "oracle_id": c.get("oracle_id").cloned().unwrap_or(Value::Null), "name": c["name"],
                "set": c["set"], "collector_number": c["collector_number"], "usd": g("usd"), "usd_foil": g("usd_foil"),
                "usd_etched": g("usd_etched"), "eur": g("eur"), "eur_foil": g("eur_foil"), "tix": g("tix")});
            out.push_str(&row.to_string());
            out.push('\n');
        }
        std::fs::write(d.join("prices.jsonl"), out).unwrap();
    }

    fn fixture_prints() -> Vec<Value> {
        let mut v = Vec::new();
        for page in [PAGE1, PAGE2] {
            let j: Value = serde_json::from_str(page).unwrap();
            v.extend(j["data"].as_array().unwrap().iter().cloned());
        }
        v
    }

    fn strip_source(mut m: Map<String, Value>) -> Map<String, Value> {
        m.remove("price_source");
        m.remove("snapshot_date");
        m
    }

    #[test]
    fn snapshot_parsing_and_newest_folder() {
        let root = tempfile::tempdir().unwrap();
        let cards = fixture_prints();
        write_snapshot(root.path(), "2026-12-01", &cards[..1]);
        write_snapshot(root.path(), "2026-12-08", &cards);
        std::fs::create_dir_all(root.path().join(".tmp-2026-12-09.abc")).unwrap(); // unfinished write
        std::fs::create_dir_all(root.path().join("2026-12-09")).unwrap(); // no prices.jsonl
        std::fs::create_dir_all(root.path().join("notes")).unwrap();
        let (date, dir) = crate::price_snapshot::newest_snapshot_dir(root.path()).unwrap();
        assert_eq!(date, "2026-12-08");
        let s = crate::price_snapshot::Snapshot::load(&dir).unwrap();
        assert_eq!(s.len(), 4);
        assert_eq!(s.date, "2026-12-08");
        let one = s.print("42ac5ac7-b2f9-4e6f-af41-7e42ac816374").unwrap();
        assert_eq!((one[0].set.as_str(), one[0].usd, one[0].usd_foil, one[0].tix), ("mh3", Some(2.03), Some(3.03), Some(0.02)));
        assert!(s.print("nope").is_none());
        let all = s.by_name("strix serenade").unwrap();
        assert_eq!(all.len(), 4, "name match is case-insensitive");
        assert!(all.iter().any(|p| p.usd.is_none() && p.usd_foil == Some(5.78)), "null price stays None");
        assert!(s.by_name("No Such Card").is_none());
        assert!(crate::price_snapshot::newest_snapshot_dir(&root.path().join("missing")).is_none());
    }

    #[test]
    fn snapshot_answers_match_the_api_path() {
        let route = |path: &str, base: &str| -> (u16, String) {
            if path.starts_with("/cards/search") && path.contains("page=2") {
                (200, PAGE2.to_string())
            } else if path.starts_with("/cards/search") {
                (200, PAGE1.replace("http://BASE", base))
            } else if path == "/cards/42ac5ac7-b2f9-4e6f-af41-7e42ac816374" {
                (200, CARD.to_string())
            } else {
                (404, "{}".into())
            }
        };
        let s = stub(route, 3);
        let root = tempfile::tempdir().unwrap();
        let cards = fixture_prints();
        write_snapshot(root.path(), "2026-12-09", &cards);
        let api = PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(PriceSource::Api, None);
        let local = PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(PriceSource::Local, Some(root.path().to_path_buf()));
        // all printings
        let l = Lookup::Name("Strix Serenade".into());
        let (a, oa) = api.lookup_with_origin(&l).unwrap();
        let (b, ob) = local.lookup_with_origin(&l).unwrap();
        assert_eq!(oa, Origin::Api);
        assert_eq!(ob, Origin::Snapshot { date: "2026-12-09".into() });
        let key = |p: &PrintPrice| p.id.clone();
        let (mut a2, mut b2) = (a.clone(), b.clone());
        a2.sort_by_key(key);
        b2.sort_by_key(key);
        assert_eq!(a2, b2, "same printings and prices");
        let fa = Report { origin: Some(oa), scope: Scope::AllPrints, prints: a }.fields();
        let fb = Report { origin: Some(ob), scope: Scope::AllPrints, prints: b }.fields();
        assert_eq!(fa["price_source"], json!("api"));
        assert_eq!(fb["price_source"], json!("snapshot"));
        assert_eq!(fb["snapshot_date"], json!("2026-12-09"));
        for k in ["print_count", "priced_count", "usd_min", "usd_max", "usd_foil_min", "usd_foil_max"] {
            assert_eq!(fa[k], fb[k], "{k}");
        }
        // one printing
        let l = Lookup::Print("42ac5ac7-b2f9-4e6f-af41-7e42ac816374".into());
        let (a, oa) = api.lookup_with_origin(&l).unwrap();
        let (b, ob) = local.lookup_with_origin(&l).unwrap();
        let fa = Report { origin: Some(oa), scope: Scope::Print, prints: a }.fields();
        let fb = Report { origin: Some(ob), scope: Scope::Print, prints: b }.fields();
        assert_eq!(strip_source(fa), strip_source(fb));
    }

    #[test]
    fn price_source_auto_local_api_and_missing_cards() {
        let route = |path: &str, _: &str| -> (u16, String) {
            if path.starts_with("/cards/search") {
                (200, r#"{"object":"list","has_more":false,"data":[{"id":"api-1","name":"Only Online","set":"x","collector_number":"1","prices":{"usd":"9.99"}}]}"#.into())
            } else {
                (404, "{}".into())
            }
        };
        let s = stub(route, 4);
        let root = tempfile::tempdir().unwrap();
        write_snapshot(root.path(), "2026-12-09", &fixture_prints());
        let mk = |src| PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(src, Some(root.path().to_path_buf()));
        let strix = Lookup::Name("Strix Serenade".into());
        let online = Lookup::Name("Only Online".into());
        // auto: in the snapshot -> snapshot, no request
        let (_, o) = mk(PriceSource::Auto).lookup_with_origin(&strix).unwrap();
        assert_eq!(o, Origin::Snapshot { date: "2026-12-09".into() });
        assert_eq!(s.seen.lock().unwrap().len(), 0);
        // auto: missing from the snapshot -> API
        let (p, o) = mk(PriceSource::Auto).lookup_with_origin(&online).unwrap();
        assert_eq!(o, Origin::Api);
        assert_eq!(p[0].usd, Some(9.99));
        let n = s.seen.lock().unwrap().len();
        assert_eq!(n, 1);
        // local: missing -> error, no request
        let e = mk(PriceSource::Local).lookup_with_origin(&online).unwrap_err();
        assert!(e.to_string().contains("not in the local price snapshot of 2026-12-09"), "{e}");
        assert_eq!(s.seen.lock().unwrap().len(), n);
        // api: in the snapshot, but the API is used
        let (_, o) = mk(PriceSource::Api).lookup_with_origin(&strix).unwrap();
        assert_eq!(o, Origin::Api);
        // local with no snapshot at all
        let empty = tempfile::tempdir().unwrap();
        let c = PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(PriceSource::Local, Some(empty.path().to_path_buf()));
        let e = c.lookup_with_origin(&strix).unwrap_err();
        assert!(e.to_string().contains("no local price snapshot"), "{e}");
        // auto with no snapshot: API
        let c = PriceClient::with_base(&s.base, None, Duration::from_millis(1)).with_source(PriceSource::Auto, Some(empty.path().to_path_buf()));
        assert_eq!(c.lookup_with_origin(&online).unwrap().1, Origin::Api);
    }

    fn pr(id: &str, set: &str, cn: &str, usd: Option<f64>, foil: Option<f64>) -> PrintPrice {
        PrintPrice { id: id.into(), set: set.into(), collector_number: cn.into(), usd, usd_foil: foil, ..Default::default() }
    }

    /// Lightning Bolt across sets, with two printings in m11 and a foil-only printing in sld.
    fn bolt() -> Vec<PrintPrice> {
        vec![
            pr("lea", "lea", "161", Some(698.23), None),
            pr("m11-a", "m11", "149", Some(1.50), Some(4.0)),
            pr("m11-b", "m11", "149s", None, Some(9.0)),
            pr("m11-c", "m11", "150", Some(2.25), None),
            pr("2x2", "2x2", "117", Some(0.62), None),
            pr("sld", "sld", "901", None, Some(13.94)),
        ]
    }

    fn set_report(prints: Vec<PrintPrice>, set: &str, cn: Option<&str>) -> Report {
        let l = Lookup::Set { name: "Lightning Bolt".into(), set: set.into(), collector_number: cn.map(str::to_string) };
        Report { origin: None, scope: Scope::Print, prints: narrow(&l, prints) }
    }

    #[test]
    fn matched_set_with_collector_number_prices_that_exact_printing() {
        let r = set_report(bolt(), "m11", Some("150"));
        assert_eq!(r.prints.len(), 1);
        assert_eq!(r.prints[0].id, "m11-c");
        assert_eq!(r.text(), "$2.25");
        assert_eq!(r.short_usd(), "$2.25");
        assert_eq!(r.fields()["scope"], "print");
        // Before: the spread over every printing was a range.
        let all = Report { origin: None, scope: Scope::AllPrints, prints: bolt() };
        assert!(all.text().contains('\u{2013}'), "{}", all.text());
    }

    #[test]
    fn matched_set_without_collector_number_prices_the_sets_regular_printing() {
        let r = set_report(bolt(), "M11", None);
        assert_eq!(r.prints[0].id, "m11-a", "lowest plain collector number with a non-foil price");
        assert_eq!(r.short_usd(), "$1.50");
        assert!(!r.text().contains('\u{2013}'));
        // The collector number is not in that set: fall back to the set's regular printing, not a range.
        let r = set_report(bolt(), "m11", Some("999"));
        assert_eq!(r.prints[0].id, "m11-a");
    }

    #[test]
    fn matched_set_foil_only_or_missing() {
        let r = set_report(bolt(), "sld", None);
        assert_eq!(r.prints[0].id, "sld");
        assert_eq!(r.short_usd(), "foil $13.94");
        assert_eq!(r.text(), "no USD price (foil $13.94)");
        // Exact collector number that is foil-only keeps that printing.
        let r = set_report(bolt(), "m11", Some("149s"));
        assert_eq!(r.short_usd(), "foil $9.00");
        // Set not among the printings: no price, never a cross-set range.
        let r = set_report(bolt(), "xyz", None);
        assert!(r.prints.is_empty());
        assert_eq!(r.text(), "no price found");
        assert_eq!(r.short_usd(), "no price");
    }

    #[test]
    fn set_lookup_shares_the_name_cache_entry() {
        let n = Lookup::Name("Lightning Bolt".into());
        let s = Lookup::Set { name: "Lightning Bolt".into(), set: "m11".into(), collector_number: None };
        assert_eq!(cache_name(&n), cache_name(&s));
        assert_eq!(narrow(&n, bolt()).len(), 6, "a name lookup is not narrowed");
    }
}
