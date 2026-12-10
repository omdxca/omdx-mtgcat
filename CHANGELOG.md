# Changelog

## 0.0.18 (2026-12-10)

- **All printings that share the art are candidates, so the collector line can settle them.** `--set`
  used to drop a same-art printing from `set_candidates` when its picture match had fewer than 85% of the
  best match's inliers, and called the set `exact` if none was left. That is unreliable: Ryan's Karn
  Liberated from Modern Masters 2015 (MM2 #4, 2015 frame) matched New Phyrexia's (2003 frame) and The
  List's images better than its own, mm2 fell out, and the preview showed `nph #1?` for a card whose
  collector line says `004/249 M MM2 - EN`. Now every other printing with the same illustration is a
  candidate (the close matches first, then the other matched ones, then those the index does not hold),
  and a set is `exact` only when no other printing has the art, or after settling. As a result, results the
  index used to call `exact` by frame differences are `ambiguous` unless they settle.
- **Collector line, more robust.** The card image read for it now reaches 8% past the detected outline on
  every side, and when the usual boxes read nothing a taller band over the bottom left is tried (strict: a
  number only with its set size such as `004/249`, or a set code before `EN`). This reads cards whose
  outline stops short of the bottom edge or runs past it (a black-bordered card on a dark table, the
  case that failed on the Karn). A set code that matches no candidate (MM2 read as `M2`) no longer hides
  the number read with its set size. New guards against wrong picks, found on synthetic frames: a lone
  number needs to be 3 digits (`S2`, `7` in the copyright-line noise were read as numbers), is ignored when
  another candidate's number is one digit away (234 read as 254), and the right box's number counts only
  with its set size (`75/165` read as `165`).
- **Debugging.** With `-vv --debug-dir` the card image given to the collector line is saved as
  `NNNNN-settle-card.png` and its outline is logged; `MTGCAT_DEBUG_COLLECTOR=1` logs the OCR text.
- Measured on stills of the Karn (C920, 2304x1536 and 1920x1080, 30 frames each, camera not moved):
  single frames settled 3 and 1 of 30 on 0.0.14 and 30 and 14 now (28 of 29 at 1080p when the 700 px gate
  is lowered; the gate stays at 700). No wrong sets on any of the synthetic or real-scan runs at the
  default gate.

## 0.0.17 (2026-12-10)

- **Scryfall search syntax for sets on the preview.** The labels above the cards use Scryfall's
  advanced-search syntax, with the collector number always quoted: `(s:tmp cn:"310")`, guess
  `(s:mh3 cn:"71"?)`, unknown `(?)`. The status panel in the bottom-left corner shows the full Scryfall
  search under the `printed:` (or `guess:`) line, with no prefix, ready to copy:
  `!"Hymn to Tourach" s:fem cn:"38c"`. A guessed printing gets ` ?` after the query (query text unchanged);
  no printing found shows `?`. The query is never cut: if it is too wide for the panel it wraps onto a
  second line, broken after a space. Unquoted `cn:38c` is read as the number 38 and also matches 38a-38d on
  Scryfall, and `cn:XLN-217` or `cn:213★` match nothing; `cn:"..."` is exact.
- **Output: `scryfall` and `scryfall_url`.** When a card record has set info (`--set`, picture matches),
  every format gets `scryfall`, a ready-to-paste search `!"Hymn to Tourach" s:fem cn:"38c"` (double quotes
  in a name backslash-escaped; a guessed printing still names the best guess), and `scryfall_url`,
  `https://scryfall.com/card/{set}/{collector_number}` URL-encoded. txt: tab-indented lines under the card;
  json, jsonl, yaml: right after the set fields; csv: two columns after `scryfall_uri`; html: the set cell
  links to `scryfall_url` and shows the search on hover. `--link`'s `scryfall_uri` (page with the name slug,
  or the card's own page) is unchanged.

## 0.0.15 (2026-12-10)

- **Set on its own line in the preview's status panel.** The bottom-left panel now shows the set of the last
  printed card on a new line directly under `printed: ` (or under `guess: ` while nothing is printed yet),
  instead of in parentheses after the name: `set: tmp #310` when the printing is known exactly,
  `set: mh3 #71?` when it is only a guess, `set: ?` when picture matching found no printing. No set line
  with `--method text`. The tag comes from the same `set_tag` as the labels above the cards. With
  `--max-card-count` 2 or more, the panel's `printed:` line now also carries the set of the last printed
  card (it was missing there before). The panel grows by one line; long lines are cut with `...`.

## 0.0.14 (2026-12-09)

- **Shorter README.** The README now only covers what mtgcat is, the demo gifs, downloading, installing, the
  one-time card data setup and a few basic commands. The full documentation moved unchanged to `docs/USAGE.md`
  (only the title and relative link/image paths changed).
- **Packages install the full documentation.** The Debian package (cargo-deb and dpkg-deb paths) and
  `make install-local` now also install `docs/USAGE.md` as `/usr/share/doc/mtgcat/docs/USAGE.md` (the README's relative link works there); `make uninstall`
  removes it.
- **`make publish`** (new `scripts/publish.sh`): GitHub release for the latest local tag. Builds the .deb and the
  stripped release binary `mtgcat-linux-<arch>` into `target/release-assets/<TAG>/`, writes `SHA256SUMS`
  (signed as `SHA256SUMS.asc` when a GPG secret key is available), and creates the release or uploads the assets
  to it (`--clobber`). Never creates or pushes a tag; stops on a tag/version mismatch, HEAD not at the tag,
  changed tracked files, or a tag that differs on origin (`FORCE=1` overrides). `DRY_RUN=1` prints the gh commands.

## 0.0.13 (2026-12-09)

- **Ambiguous sets settled from the card itself.** With `--set`, when several printings share the art,
  mtgcat now reads what tells them apart, choosing only among `set_candidates`: the collector line
  (number and set code, read with tesseract when the card is at least 700 px tall in the frame; partial
  reads count) and printing marks (where two candidates' images differ in a few small places: promo
  stamps, border colour, set symbol). A printing is chosen only when every other candidate is ruled
  out; then `set_confidence` is `exact`, the price and link use that printing, and the new JSON field
  `set_resolved_by` is `collector_line` or `printing_marks` (`set_candidates` keeps the list it was
  chosen from). `--no-settle-set` turns it off. Synthetic test (815 printings from 287 groups of real
  ambiguous results): settled 7.5% at camera distance (540-680 px), 21.8% at 700-850 px and 29.2% at
  850-1000 px, none wrong; about 30 ms per check, 210 ms with the collector line, at most 3 checks per
  card. Set-symbol comparison against Scryfall's symbol files was not added (the symbol is too small at
  camera distance; the image comparison already covers symbol differences it can see).
- New `scripts/mp4-to-gif.sh`: converts a video (e.g. a screen recording) into a gif for the README demo.

## 0.0.12 (2026-12-09)

- **Price snapshots: all prices downloaded once, used offline.** New `scripts/fetch-scryfall-prices.sh`
  downloads Scryfall's bulk file `default_cards` (every printing) and saves a compact per-printing
  price list in `$XDG_DATA_HOME/mtgcat/prices/YYYY-MM-DD/` (local date): `prices.jsonl` (id, oracle_id,
  name, set, collector_number, usd, usd_foil, usd_etched, eur, eur_foil, tix) and `meta.json` (bulk
  updated_at, download time, count; a note when the bulk's UTC date differs from the folder date).
  The ~80 MB download (about 660 MB unpacked) is reduced on the fly and not kept unless `--keep-raw`.
  Running it again on the same day replaces that day's folder (written to a temporary folder, then
  renamed).
- **Price lookups use the newest snapshot first.** `--price`, `--include-price-preview` and
  `mtgcat price NAME|ID` look in the newest dated snapshot before the API: a known printing by its
  Scryfall id, otherwise every printing with that exact name (case-insensitive), with the same output
  as the API path. The JSON `price` object gains `price_source` (`snapshot` or `api`) and, for a
  snapshot, `snapshot_date`. Cards missing from the snapshot fall back to the API and its 24 h cache
  (`~/.cache/mtgcat/prices/`, unchanged). New `--price-source auto|local|api` (default `auto`;
  `local` never uses the network and fails for cards not in the snapshot; `api` ignores snapshots).
  The snapshot is loaded once, on the first price lookup: about 0.13 s and about 60 MB more memory
  for 120,286 printings (30 MB file).
- Fixed test attributes in `src/cli.rs` (from v0.0.10): `#[test]` was doubled on
  `max_card_count_flag_and_mode`, so `save_scans_flags` never ran.

## 0.0.11 (2026-12-09)

- **Preview: the set on the card labels.** With picture matching on (`--method image` or `--method
  both`), the preview shows the set and collector number after each card name, in the same forms as
  the text output: `Strix Serenade (mh3 #71)` when the printing is known exactly, `(mh3 #71?)` when the
  best printing is only a guess (other printings share the art, or the index does not list every
  printing), and `(?)` when picture matching found no printing for that name. This does not need
  `--set` (which only adds the set to the printed output). With `--method text` there is no set, so no
  tag. Single-card mode: on the `guess:` and `printed:` lines of the status panel (bottom-left).
  Multi-card mode (`--max-card-count` 2 or more): on each card's label above it.
- **Preview: long labels no longer run off the edge.** A label that does not fit (the frame's right
  edge, or in multi-card mode the next card's label to the right) cuts the card NAME with `...` (the
  8x8 overlay font has only ASCII, no ellipsis glyph) so the set and the price stay whole. In
  multi-card mode the letters get smaller first (down to 8 px) before the name is cut. The price line
  of the status panel (`price: Name: $12.34 (foil $20.00)`) also cuts the name instead of the price.
  Set or price are cut only when even an empty name does not fit.

## 0.0.10 (2026-12-09)

- **Detection: cards whose border blends into the background.** Black-bordered cards on a dark mat
  (lamp glare on the border) and white-bordered or white-framed cards on white paper were missed or
  flickered between found and SEARCHING; with nothing detected, the focus sweep (it starts on a found
  card), OCR and picture matching never ran. Causes measured on real frames: (1) the border leaves
  almost no edge (Infest against a dark shelf, live: 4% edge support, top side 0; a white border on paper:
  right and top sides 3% and 13%); (2) cards standing in a row lean back and look 5-10% shorter than
  63:88 with a narrower top, which the aspect and shape checks rejected. Changes, in the detector only
  (OCR, picture matching and the preview see the frame as captured):
  - an outline may be up to 10% shorter than 63:88 and keystoned (top/bottom down to 0.68) when it is
    not cut by the frame edge;
  - low-contrast fallback: where the normal search found no card, search again on a contrast-equalized
    copy (CLAHE, 8x8 tiles, clip 3) with its edges added to the normal ones; up to 20% lean; fallback
    outlines need the art and text box lines, 0.1 more total score and must lie inside the frame;
    outlines already found are blanked from its input (costs 2-100 ms when cards are found, the full
    search when none are). Tracking retries on the equalized edges before dropping a card.
  Measured, old -> new, cards found at IoU >= 0.7 (load average 2-5 on a desktop in use):

  | set | old | new |
  |---|---|---|
  | real frames (33 frames, 97 card views): white border on paper | 1/16 | 11/16 |
  | real: white frame on paper | 24/32 | 32/32 |
  | real: normal cards standing in a row | 6/16 | 16/16 |
  | real: borderless (Endless Sands, Sacred Foundry) on dark mat | 7/32 | 16/32 |
  | real: Infest on a dark shelf (live) | 0/1 | 1/1 |
  | real: false detections | 7 | 0 |
  | synthetic low-contrast (dark / white border / white frame / normal) | 11/16, 10/11, 7/9, 12/13 | 14/16, 11/11, 9/9, 13/13 |
  | synthetic multi-card scenes | 68/68, 0 false | 68/68, 0 false |
  | `--method both` on the synthetic multi-card set | 21/22 named, 0 wrong | 22/22 named, 0 wrong |

  Full search at 1080p: 589 -> 790 ms on the multi-card scenes, 308 -> 605 ms on the real frames (more
  cards found, each refined); tracking 47 -> 57 ms. Live, the Infest card was found in 117 of 162 frames,
  focused (sweep: position 25) and named by picture and by the vision model.
  Tried and dropped: CLAHE edges for the whole search (6 false outlines on wood grain and binder grids,
  62/68 multi-card), a border-uniformity check (did not separate true from false outlines), a silhouette
  search for borderless cards without inner boxes (4 false outlines, displaced a real card) and a coarse
  blurred pass (no gain). Still missed: dark borderless/showcase cards with no art or text box on a dark
  mat (Sacred Foundry, 0/16); v0.0.9 picture matching also named a mis-cropped Sacred Foundry "Godless
  Shrine" (same showcase frame). `tests/fixtures/lowcontrast` (drawn mock cards from
  `scripts/lowcontrast.py --mock`): 10/11 found, 6/11 without the fallback, nothing in empty scenes.
- **Preview: the status panel moved to the bottom-left corner** (state, last printed name, price, focus
  and sharpness), so it no longer covers cards near the top-left; card labels are drawn over it.
  `Unique: N` stays top-right.
- **Saved scan images** (on by default). Each printed card (or correction) is saved as a JPEG (quality 90):
  the perspective-corrected card, upright, at the size the card has in the frame, from the frame the naming
  read used (else the sharpest frame of its session). `--no-save-scans` turns it off, `--save-scans DIR`
  picks the folder. Default folder: one per run, `$XDG_DATA_HOME/mtgcat/scans/<run start YYYY-MM-DD_HHMMSS>/`
  (normally `~/.local/share/mtgcat/scans/`). Files: `<seq>-<track or session>-<name>[-<set>-<collector>].jpg`;
  a reused `--save-scans` folder continues the numbering. A correction gets its own new file; earlier files
  stay. With `--unique` only printed cards are saved. The events get an `image` field with the absolute path
  (json, jsonl, yaml; csv column before `ts`; html thumbnail linked to the file); txt shows a tab-indented
  `image:` line only with `-v`. Perspective correction, encoding and writing run on a background thread
  (queue of 16; a full queue drops the image with a warning), and queued images are written before exit.
  `mtgcat mpv` and `mtgcat vlc` pass the flags on. In csv the new `image` column also holds the picture-match
  name of a `disagree` event (that event's own `image` field).
- **`--max-card-count K`** replaces `--multiple-cards` and `--max-cards N` (removed, no alias). K is an integer
  >= 1, default 1. At any one time 0 to K cards are in view. K = 1 is the single-card mode, unchanged.
  K >= 2 is the multi-card mode, and the detector and card selection keep at most K cards per frame,
  best-scoring first (before, at most 9 by default). `mtgcat mpv` and `mtgcat vlc` pass it to the reader.
- **`make install`** builds the Debian package and installs it with
  `sudo apt install -y ./target/debian/mtgcat_<version>-1_amd64.deb`. The old `~/.local` install is
  `make install-local` (PREFIX, DESTDIR unchanged); `make uninstall` still removes that. New
  `make uninstall-deb` (`sudo apt remove mtgcat`). A `~/.local/bin/mtgcat` from `make install-local` shadows
  `/usr/bin/mtgcat`; remove it with `make uninstall` when switching to the package.
## 0.0.9 (2026-12-09)

- **Preview: `Unique: N` count in the top-right corner.** N is the number of distinct cards printed so
  far by this run of mtgcat (a session is one run). Shown by default in single-card and
  `--multiple-cards` mode, with or without `--unique`; `--no-count-preview` hides it. Same key as
  `--unique`: the card name, or with `--set` the printing when it is known exactly. A correction moves
  the count from the wrong name to the right one (no double count), unless the wrong name was also
  printed by another card of this run. Cards preloaded from an existing `-o` file by `--unique` and not
  printed are not counted. The count is kept by the preview itself, so it does not depend on the
  overlay updates of the recognition loop.

## 0.0.8 (2026-12-09)

- **Fix: `--price` no longer doubles the cards in json, jsonl, yaml, csv and html output.** The price was
  a second item (`event: price`) that also had a `name`, so `yq '.[]|.name'` (or `jq '.[].name'`) listed
  every card twice, and interleaved (A B C A B C) when several cards were in view. `--unique` was working:
  each card had exactly one `card` item. Now the price is folded into its card's item: a `price` object
  (json, jsonl, yaml; `scope`, `usd`, `usd_min`, `prices`, ... as before, without the fields the card
  already has), the price columns on the card's row (csv) and the price cell of its row (html). Items keep
  their order: a card is written once its price has arrived, the lookup failed, or 20 s have passed (at
  the end of a run, at once); a card never waits behind a card that is not in the file. A price that
  arrives after that is written alone as `event: price` with the card's name under `card` (not `name`).
  txt is unchanged (the price is the tab-indented line under the name). `--unique` loads the new files
  as before; old files with separate `price` items still load.
  To fix an old file (python `yq` 3): `yq -y 'map(select(.event != "price"))' cards.yaml > cards.new.yaml`.
- **Preview: stays smooth while recognition runs.** Cause: the picture search (rayon on every core) and
  tesseract kept all cores busy for up to half a second, so the preview's capture, encoder and HTTP threads
  waited for a core and the stream stalled, then caught up in a burst. Recognition now runs at a lower
  priority (nice 8, set once the preview threads exist; the rayon workers and tesseract inherit it), so the
  preview threads run first. Measured with all cores busy: longest gap between frames 331 ms to 178 ms,
  95th percentile 179 ms to 120 ms.
- **Preview: steady overlay.** The pipeline reports what it saw in each frame it processed, and one frame
  without a detection removed the outline and all colours (flicker), `#N` marks vanished and returned, a
  read flipping between "reading" and "poor picture" repainted the outline at each report, and outlines
  jumped between reports. New `preview/stabilize.rs` between the pipeline and the encoder: an outline or a
  card mark stays 0.9 s after the pipeline last saw it, with its colour and label; a new colour has to last
  0.4 s (a confident read shows at once); outlines move 60% of the way to their new place at each report
  (a jump of more than half the card is taken as is); a card that gets a new number in the same place is
  not drawn twice.


## 0.0.7 (2026-12-09)

- **Breaking: `--format json` (and `--json`) is now one JSON array**, not one object per line. On stdout
  `[` is written first, items are separated by `,` and a newline, and `]` closes the array on a clean exit
  (end of input, `--once`, `--timeout`, SIGINT, SIGTERM). An `-o` file is a valid array after every item,
  also after SIGKILL (the item is written over the closing `]`, which is written again), and later runs add
  to the same array. An existing `-o` file that is not a JSON array (e.g. JSON lines from an older version)
  is refused with an error and left untouched. **Use `--format jsonl` for the old one-object-per-line
  output.**
- **`--format jsonl`** (also `ndjson`): one JSON object per line, as `json` was before.
- **Breaking: `--format yaml` is one list** of `- event: ...` items, no `---` documents, so appending keeps
  one valid list. An old `-o` file with documents is converted to a list first (warning; old file kept as
  `FILE.bak`).
- **`--unique`** loads json arrays (also a cut-off one, item by item), JSON lines and yaml lists or the old
  yaml documents.
- **`--multiple-cards`** (off by default): find and follow every card in view (two side by side, a row,
  a 3x3 binder page), each with its own number, session, votes, corrections and swap detection. Full-frame
  search for new cards when none is followed, once a second, and soon after a card is lost; the cards
  found are followed in between (about 50 ms per frame at 1080p). Group outlines (a 2x2 block is
  card-shaped too) and outlines overlapping a card (art box, pocket) are rejected. One card is read per
  frame, unnamed cards first; vision-model answers go to the card they were asked for. Events carry
  `track` and `bbox`; csv gets `track` and `bbox` columns (an existing csv without them keeps its header,
  the values go to `detail`). `--max-cards N` (default 9). Synthetic scenes (`scripts/multicard.py`):
  every card found, nothing in empty scenes; 21/22 named with `--method both`, 15/22 by title alone,
  none wrong; a swap of one card for another is detected.
- **`--include-price-preview`**: each recognized card's USD price on the preview overlay (lookups also for
  `--unique` repeats; nothing printed; `--price` prints).
- Detector: one edge map shared by the single and multi-card searches; single-card results unchanged
  (detection regression set passes).
- `mtgcat mpv|vlc`: the new flags pass through to the reader. A viewer test that had lost its `#[test]`
  runs again.

## 0.0.6 (2026-12-09)

- **`--unique`** (off by default): print each card only the first time it is seen in a run. Key: the card
  name; with `--set`, the printing (name, set, collector number) when the picture match knows it exactly,
  else the name. A correction is printed even if the corrected-to card was seen before; the wrong name is
  forgotten if only that session printed it in this run. Suppressed repeats get no price lookup.
  With `-o FILE` (txt, json, yaml, csv) the cards already in the file are loaded first (malformed lines
  are skipped with a warning); html is rewritten each run and not loaded. `--unique-reset` skips loading.
  `-v` notes suppressed repeats on stderr; `--once` ignores them. `mtgcat mpv|vlc` pass both flags through.
- **README** reworked: contents, install (`make deps`, `make install`, the .deb), subcommands, main options,
  a "How models are used" section (tesseract, the optional local vision model as a fallback, picture matching
  without a neural model, Scryfall as the only network service), data files and locations, image download scripts.
- **Makefile**: `make deps` (opt-in: `sudo apt-get install` of `DEPS_APT` and `DEPS_VIEWERS`, rustup only if cargo
  is missing, cargo-deb only if missing). The optimized build target is renamed `release` -> `build-release`.
  New `make release`: publish a GitHub release `v<version>` with the .deb (clean tree, tag not on origin, tests,
  deb, annotated tag, push tag, `gh release create` with the CHANGELOG section or `--generate-notes`);
  `DRY_RUN=1` prints the steps only.

## 0.0.5 (2026-12-09)

- **`--format txt|json|yaml|html|csv`** (default `txt`); `--json` stays as an alias of `--format json`
  (JSONL unchanged). The format applies to stdout and `-o FILE` and to every event (card, corrected, price,
  disagree, timeout). yaml: a stream of `---` documents. csv: header row plus one row per event, 35 fixed
  columns, RFC 4180 quoting, ISO 8601 UTC `time`. html: a self-contained page, header first, one row per
  event, closed on a clean exit (end of input, `--once`, `--timeout`, SIGINT, SIGTERM); an html `-o` file is
  rewritten instead of appended; a csv file keeps one header.
- **Changed:** the camera pixel format option is now `--pixel-format auto|mjpg|yuyv`. `--format mjpg|yuyv|auto`
  still works, with a note on stderr.
- `mtgcat mpv|vlc` pass `--format`, `--link`, `--price` to their reader (tests added).
- JSON `score` and `ocr_conf` are rounded numbers as before (kept from f32 widening in the new writers).
- Fix: the viewer's preview probe sometimes failed its own test (`probe_recognises_mtgcat_other_and_closed`):
  a server that answers and closes early made the probe give up before reading; it now reads the answer.

## 0.0.4 (2026-12-09)

- **`--price`** (off by default): look up the card on the Scryfall API and print the price on its own
  line after the name, `$1.23 (foil $4.56)`. A printing known exactly (picture match, `--set`) gives that
  printing (`/cards/{id}`); otherwise the spread over all printings, `$0.25–$14.99 across 23 prints`
  (`/cards/search?q=!"NAME"&unique=prints`, all pages; nulls ignored). JSON: a separate
  `{"event":"price"}` record with usd, usd_foil, usd_etched, eur, eur_foil, tix and, for a spread, min/max,
  `print_count` and a `prices` array. Looks up in the background so the name is never delayed; 24 h disk
  cache in `~/.cache/mtgcat/prices/`; `User-Agent: mtgcat/<version>`; at least 100 ms between requests;
  offline gives one warning and no price.
- **`mtgcat price NAME|ID`**: one lookup without the camera.
- `--price-cache DIR|none`. `mtgcat mpv|vlc` pass `--price` through.
- JSON key order of `price` events follows insertion (serde_json `preserve_order`).
- The man page header said 0.0.2 in v0.0.3; fixed here.

## 0.0.3 (2026-12-09)

- **`--link`** (off by default): print the card's Scryfall page after the name; JSON gains `scryfall_uri`.
  A picture match links the matched printing (`https://scryfall.com/card/mh3/71/strix-serenade`, built from
  the set and collector number in the picture index, so no rebuild and no network); a title read links the
  card's own page from the name data. `mtgcat data update` now stores each card's page (`u` in
  `names-v1.jsonl`, utm parameters removed) and refetches once when the stored data lacks it; until then the
  link is Scryfall's exact-name search. `mtgcat data status` shows whether links are stored.
- `mtgcat mpv|vlc` pass `--link` through.

## 0.0.2 (2026-12-09)

- **Picture matching**: `--method image` recognises a card by its picture against a local index of
  Scryfall small images (hash/colour/thumbnail shortlist, then keypoint + RANSAC re-ranking; accept at
  30 or more inliers and twice the best different card). `--method both` tries the picture first, reads
  the title when the picture is not conclusive, and reports disagreements. The default stays `text`.
- **`--set`** (off by default): picture matches also print the set code and collector number,
  `Strix Serenade (mh3 #71)`; JSON gains `set`, `collector_number`, `set_exact`, `set_confidence` and
  `set_candidates`. Reprints that share an artwork are reported as ambiguous or unknown.
- **`mtgcat index build | info | query | eval`**: build the picture index (parallel, re-runnable,
  `--bulk unique_artwork|default_cards`), show it, query images against it, and evaluate it on the
  recorded frames in samples/.
- JSON records gain `method` (`text` or `image`), and `inliers` / `runner_up` for picture matches.
- No Scryfall data, images or index in the repo or the .deb.

## 0.0.1 (2026-12-09)

- Card name from a USB camera: card detection, title OCR with tesseract and an optional vision model,
  fuzzy matching against Scryfall names, voting, corrections, swap detection, `--preview`, focus control,
  Makefile with install and .deb.
