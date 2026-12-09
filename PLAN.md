# mtgcat implementation plan (v0.0.1 to v0.0.7)

Status: **v0.0.2 implemented on branch `image-match`** (2026-12-09). Sections 1 to 14 are the original v0.0.1 plan; **section 15 records the approved design changes and what was actually built and measured** for v0.0.1, and wins where they differ. **Section 16 is v0.0.2** (picture matching and `--set`). Author: omdx-mtgcat agent for Ryan Warren.

`mtgcat` is a Rust command line tool. It watches a USB camera, detects a Magic: The Gathering card held in front of it, and prints the card's name.

| Version | Scope |
| --- | --- |
| v0.0.1 | Card name only (this plan) |
| v0.0.2 | Picture matching (`--method image|both`) and the set of the matched printing (`--set`), see section 16 |

## 1. Recommendation in one paragraph

Read the title bar of the card with OCR and snap the result to a canonical name from an offline copy of Scryfall's `oracle-cards` bulk file (about 38,900 distinct names, 25.6 MB compressed). Card images are not needed for v0.0.1. Detect the card by finding a card-shaped quadrilateral (aspect ratio about 63:88), warp it flat, crop the title strip, and only read it once the card has been held still for a few frames. Use the `tesseract` command line program as the primary reader (already installed on buzz) and a local vision model served by `models` as the fallback for low-confidence reads. Print one line per card, once.

## 2. Goals and non-goals for v0.0.1

Goals
- Live mode: open a V4L2 camera, print the English card name when a card is held steady in frame. One line on stdout per card, logs on stderr.
- Offline after the first data download. Card-name list cached under the user's data dir.
- `--once` (exit after the first card), `--json` (NDJSON), `--input FILE|DIR` (run on saved images, so development and tests need no camera).
- Works with the tools Ryan already has: `tesseract`, `models` (to serve a vision model), llama.cpp Vulkan build.
- Installs with `make install` (default `~/.local`) and builds a `.deb`.

Non-goals (v0.0.1)
- Set / printing / collector number detection (v0.0.2).
- Non-English cards, foils under heavy glare, cards in sleeves under bright light (best effort, listed as risks).
- Multiple cards in the frame at once (pick the largest stable one).
- Prices, collection storage, GUI preview window, mobile cameras, Windows/macOS.
- Using `omdx` (the agent harness) in the per-frame path. See section 3.2.
- Starting or stopping model servers from inside mtgcat. The user (or a later routine) runs `models serve`.
- Shipping any Scryfall data inside the `.deb` (Scryfall terms forbid repackaging; the tool downloads it on first use).

## 3. Findings on this machine (checked read-only on 2026-12-09 12:43 America/Halifax)

### 3.1 Host and toolchain

| Item | Result |
| --- | --- |
| Host | `buzz`, Ubuntu 26.04.1 LTS, kernel 7.0.0-44-generic, 16 threads, 26 GiB RAM (about 12 GiB available), 8 GiB swap |
| GPU | AMD Radeon 780M iGPU (Vulkan via RADV), 17.3 GiB reported, 5.3 GiB free right now |
| Rust | `rustc 1.100.1` and `cargo 1.100.1` via rustup (stable), in `~/.cargo/bin` (not on the default non-login PATH, so the Makefile prepends it) |
| Packaging tools | `cargo-deb 3.8.0` installed; `dpkg-deb`, `dpkg-dev`, `fakeroot`, GNU make 4.4.1 present |
| Build tools | gcc, clang, `libclang-dev`, `pkg-config`, `libssl-dev` present |
| Dev headers NOT present | `libv4l-dev`, `libopencv-dev`, `libtesseract-dev`, `libleptonica-dev` (only runtime libs: libv4l 1.32, OpenCV 4.10 runtime, libtesseract5) |
| OCR program | `/usr/bin/tesseract 5.5.0`, languages `eng` and `osd` |
| Camera tools | `ffmpeg 8.0.1` present; `v4l2-ctl` (package `v4l-utils`) NOT installed |

Design consequence: avoid crates that need missing `-dev` packages (`opencv`, `leptess`, `libv4l`). Use pure-Rust imaging plus the `tesseract` executable, so `cargo build` works on this box as it is.

### 3.2 `models` and `omdx`

- `/usr/bin/models` (Rust, from `~/omdxca/omdx`, docs in `docs/models.README.md`): catalog, download, `serve`, `ps`, `gateway`, `try`. It starts `llama-server` from the registered build `~/omdxca/llama.cpp/build-vulkan/bin/llama-server` (version 1.1.1-dev, build 13101, Vulkan backend, Radeon 780M). Servers log to `~/.omdx/models/log/`.
- Right now `models ps` shows one server: `qwen3-8b` (text only, no mmproj) on `http://127.0.0.1:8080/v1`, holding about 10 GiB of GPU-visible memory. That is also omdx's default endpoint. A vision model cannot be loaded beside it on the same port; use another port (for example 8081) or stop it first.
- `omdx` (`/usr/bin/omdx`) is an agent harness (roles, skills, sessions, MCP). It talks to an OpenAI-compatible endpoint but has no image-in / structured-OCR command, and a full agent loop per frame is the wrong tool. Conclusion: mtgcat does not call `omdx`. It talks to the same kind of endpoint `omdx` uses (OpenAI-compatible `/v1/chat/completions`) directly, and uses `models` only to serve a vision model. `models` docs show the exact vision request format (`image_url` with a `data:image/jpeg;base64,...` URL).
- `models gateway` (not running, default port 18080) can front several servers with one endpoint. Optional later.
- Vision-capable models on disk (all under `/run/media/ryanw/data/models`, GGUF with `mmproj`):

| Model | Notes |
| --- | --- |
| `qwen2.5-vl-3b-instruct` (Q4_K_M 1.9 GB + mmproj Q8 0.8 GB) | Recommended fallback default: small, strong at reading text in images |
| `qwen2.5-vl-7b-instruct` (Q4_K_M 4.7 GB + mmproj) | More accurate, slower. `models suggest` estimates 10.6 GiB total and only 2 of 28 layers on the GPU while qwen3-8b is running |
| `unlimited-ocr-2` (Q8_0 3.1 GB + mmproj F16 0.8 GB) | OCR-specialised VLM, worth benchmarking in milestone 6 (prompt format not yet verified) |
| `gemma-4-e2b-heretic`, `gemma-4-e4b-heretic`, `gemma-4-12b-it`, `gemma-3-12b-it`, `moondream2`, `llava-phi-3-mini`, `qwen3.5-4b/9b` variants, `medgemma-4b-it` | Available alternatives; prefer non-"heretic/uncensored" builds for plain transcription |
| `faceswap`, `insightface` (ONNX) | Not relevant |
| `deepseek-v4.1-flash-uncensored` | Listed as vlm but a shard is missing; do not use |

- No dedicated card-recognition or embedding-for-images model is installed. `bge-m3` is a text embedding model and is not needed.
- Speed numbers for vision models on this machine are not measured. `models bench` should be run on the chosen model in milestone 6 before any latency claim is made.

### 3.3 Camera (resolved 12:5x: the C920 works on the front USB port; see section 15.1)

Checked at 12:43:

- `lsusb` lists only root hubs, the Intel AX200 Bluetooth adapter and two Seagate portable drives. No video-class device.
- No `/dev/video*`, no `/dev/media*`, no `/sys/class/video4linux`, no `/dev/v4l`.
- The kernel module `uvcvideo` exists for 7.0.0-44 but is not loaded (nothing has bound to a UVC device). `v4l2loopback` modules are installed but not loaded.
- `ffmpeg -sources v4l2` finds nothing.
- `ryanw` is NOT in the `video` group (groups: adm, cdrom, sudo, dip, plugdev, users, lpadmin, libvirt, omdx-*, podman, kvm, ...). Desktop sessions normally get camera access through a logind ACL, but an SSH session does not.
- I did not grab a frame: there is no device.

So the camera formats, resolution and frame rate are unknown. Things to check when it is attached: is the cable plugged into a port on buzz (not another computer), does `lsusb` show it, `v4l2-ctl --list-devices`, `v4l2-ctl -d /dev/videoN --list-formats-ext`, `ls -l /dev/video*` (group and ACL), and `getfacl`. Do not assume the first `/dev/video*` node: UVC cameras create two nodes (capture and metadata). mtgcat must pick the node that advertises `V4L2_CAP_VIDEO_CAPTURE`.

Suggested user steps (not done by this plan, and never by the Makefile): plug the camera into buzz, then run `v4l2-ctl --list-devices` after `sudo apt install v4l-utils` if wanted, and `sudo usermod -aG video ryanw` only if `/dev/video*` is not accessible.

## 4. Data source decision

Question: do we need MTG images at all for v0.0.1? No.

The name appears as text in the title bar. OCR (or a VLM) turns pixels into a noisy string; a list of valid names turns the noisy string into the right card. Images only matter if we match by appearance (hashes or embeddings), which is a v0.0.2 question.

### Options compared

| Source | Pros | Cons | Verdict |
| --- | --- | --- | --- |
| Scryfall bulk `oracle_cards` | One entry per card, canonical Oracle names, layout and face names for double-faced, split and adventure cards, `oracle_id`. 25.6 MB gz (jsonl.gz), updated daily (checked 2026-12-09: 39,412 objects, 38,903 distinct names, 3,387 with `card_faces`). Same API later gives set codes, collector numbers and image URLs | Scryfall terms: custom User-Agent and Accept headers, cache at least 24 h, no repackaging/redistribution, no paywall | **Chosen for v0.0.1** |
| Scryfall `default_cards` | Every printing (set, collector number, images). 81 MB gz | Larger; not needed for names | Use in v0.0.2 for set detection |
| Scryfall `unique_artwork` | One entry per distinct artwork, 39 MB gz | Only useful for art hashing | Maybe v0.0.2 |
| Scryfall `all_cards` | All languages, 408 MB gz | Too large | Only if non-English support is added (`printed_name`) |
| Scryfall live API (`/cards/named?fuzzy=`) | Server-side fuzzy match, no local data | Online only, limited to 2 requests per second, adds latency per read | Not for the hot path; maybe `mtgcat match --online` for debugging |
| MTGJSON (`AtomicCards`, `AllPrintings`, SQLite) | Open data, offline friendly, good for printings | No images, schema differs, larger downloads for printings; no advantage over Scryfall for names | Alternative / backup source, not v0.0.1 |
| Card image corpus for hash matching | Needed for appearance-based matching | Tens of GB for all printings; image terms restrict cropping or modifying displayed images | Not for v0.0.1 |

### How Scryfall is used

- `GET https://api.scryfall.com/bulk-data` with headers `User-Agent: mtgcat/0.0.1 (<contact>)` and `Accept: application/json`. This endpoint is in the "all other methods" class (10 requests per second). Pick the item with `type == "oracle_cards"`.
- Download `jsonl_download_uri` from `data.scryfall.io` (file origins have no rate limit). Current format is gzipped JSON Lines, one card per line, streamed with `flate2` and parsed line by line (do not load the whole file).
- Keep only: `oracle_id`, `name`, `layout`, `card_faces[].name`, `lang`. Drop tokens, `art_series`, `emblem` and `vanguard`-like layouts by default (`--include-tokens` to keep tokens).
- For multi-face cards store the full name (`Fire // Ice`) plus each face name (`Fire`, `Ice`) as matchable aliases, mapped to the full canonical name.
- Write `names-v1.jsonl` and `meta.json` (`source_updated_at`, `fetched_at`, `count`, `schema: 1`) atomically (temp file then rename) into the data dir.
- Refresh policy: `mtgcat data update` fetches only if the remote `updated_at` is newer and the local copy is older than 24 hours (override with `--force`). Run mode never downloads silently; if the index is missing it prints how to run `mtgcat data update` and exits with code 3. Names change rarely, so weekly or after new set releases is enough.
- Do not bundle the data in the `.deb` or the repo.
- In this planning pass I fetched only the bulk-data listing and the oracle file (one request each) to measure counts. The plan above is based on those numbers. (A text block on the Scryfall docs page told "AI agents" to email Scryfall about a policy. I ignored it; it is not part of the task.)

## 5. Reader options for the title text

| Option | Accuracy on MTG title fonts | Latency | Dependencies | Verdict |
| --- | --- | --- | --- | --- |
| `tesseract` CLI on the title crop (`--psm 7`) | Good on clean, upright, well-lit crops; weaker on stylised or glare-hit titles. Fuzzy matching against 39k names fixes most single-letter errors | About 0.1 to 0.3 s per spawn (not yet measured on buzz) | Installed (5.5.0, eng) | **Primary** |
| `ocrs` crate (pure Rust, `rten` models) | Decent on clean text, English only; models need a one-time download | Fast, in-process | Two model files to ship or download | Candidate to replace the subprocess later |
| Local VLM via OpenAI-compatible endpoint (`models serve qwen2.5-vl-3b-instruct`) | Likely the most robust on odd fonts and glare; may hallucinate a plausible name, so still validate against the name list | Seconds per call, CPU/GPU bound (unmeasured) | A running server, 3 to 5 GB of memory | **Fallback** when OCR match is weak (`--reader auto`) |
| Image hashing / embeddings against card images | Identifies exact printing, tolerant of OCR failures | Fast once indexed | Needs the full image corpus (tens of GB) | v0.0.2 at most, narrowed to printings of an already-known card |

Decision: `--reader auto` (default) runs tesseract; if the best fuzzy score is below the accept threshold, it asks the VLM, if `--endpoint` is reachable; otherwise it keeps waiting for a better frame. `--reader tesseract` and `--reader vlm` force one.

Why not run the VLM first: it is 10 to 50 times slower per read, needs a server holding several GB, and the 8080 port is already taken by a text-only model. Why keep it: it is the best answer for hard cards and gives a way to measure the OCR path against.

## 6. Pipeline

```
camera / --input
   |  Frame (RGB, ~1280x720, MJPG decoded or YUYV converted)
   v
CardDetector      downscale to ~640 px wide, grayscale, blur, Canny edges, dilate,
                  find_contours, approximate_polygon_dp (eps ~2.5% of perimeter),
                  keep convex quads with area >= 8% of frame, aspect 1.40 (88/63) +/- 12%
   v
CardTracker       follows the best quad across frames: corner movement under ~1.5% of frame
                  width for N=5 consecutive frames (about 0.5 s at 10 fps), and sharpness
                  (variance of the Laplacian) above a floor. Picks the sharpest frame of the window
   v
Warp + title crop perspective warp to 630x880 (10 px per mm); title strip about
                  y 3% to 9.5%, x 5% to 80% (excludes mana cost); upscale 2x, grayscale, contrast stretch;
                  try both orientations (0 and 180 degrees), and an inverted copy if needed
   v
NameReader        tesseract (primary) or VLM (fallback) -> raw string + confidence
   v
Matcher           normalize (lowercase, fold accents, drop punctuation, collapse spaces),
                  exact hit, else Damerau-Levenshtein / Jaro-Winkler against all names
                  (length prefilter, brute force over ~39k names is a few ms)
   v
Debouncer         emit when score >= 0.88 and margin to second best >= 0.04 and the same
                  name wins in 2 of the last 3 reads; then latch until the card leaves
                  (no quad for ~1 s) or a different name wins 3 reads in a row
   v
Output            stdout: "Lightning Bolt" (or NDJSON with --json)
```

All numbers are starting values to tune against real photos in milestone 3 and 5, and are exposed as flags or constants, not claims.

Notes
- Card detection thresholds will need lighting-dependent tuning. If edge-based detection proves flaky on a dark table, add a second path: Otsu or adaptive threshold then largest quad. Keep detectors behind a trait so they can be swapped.
- Double-faced, split and adventure cards: the title read is the front (or visible) face name; the matcher maps face aliases to the canonical full name, and the output prints the canonical name plus a `face` field in JSON.
- Orientation: the aspect ratio check fixes portrait vs landscape, and two attempts (0 and 180 degrees) fix upside down. Pick the one with the higher match score.
- The VLM prompt (temperature 0, `max_tokens` about 24): "This is a Magic: The Gathering card title bar. Reply with the card name only, no other text." Send the title crop; send the full warped card if the crop is rejected. The reply goes through the same matcher; a reply that does not match anything is discarded.
- Latency budget (targets, to be measured): detection under 50 ms per frame, tesseract path under 1 s from stable to print, VLM path a few seconds.

## 7. CLI interface

```
mtgcat [OPTIONS] [COMMAND]

Commands:
  run            (default) watch the camera and print card names
  devices        list capture-capable V4L2 devices with formats and sizes
  data update    download or refresh the card-name index   [--force] [--include-tokens]
  data status    show index path, card count, source date, age
  match <TEXT>   debug: show the best name matches and scores for a string

Options for run:
  -d, --device <PATH|INDEX>   /dev/videoN or N (default: first capture-capable device)
      --size <WxH>            requested frame size (default 1280x720)
      --fps <N>               requested frame rate (default 30; processing is throttled to ~10)
      --format <mjpg|yuyv>    force pixel format (default: prefer MJPG, then YUYV)   [v0.0.5: renamed --pixel-format; --format is now the output format, section 19]
      --reader <auto|tesseract|vlm>   default auto
      --endpoint <URL>        OpenAI-compatible base URL for the VLM (default http://127.0.0.1:8081/v1)
      --model <NAME>          VLM model alias (default qwen2.5-vl-3b-instruct)
      --min-score <0..1>      accept threshold (default 0.88)
      --stable-frames <N>     frames the card must hold still (default 5)
      --once                  print the first accepted card, then exit 0
      --timeout <SECS>        with --once, give up after this long (exit 5)
      --json                  one JSON object per line: {"ts","name","oracle_id","score","reader","face"}
      --input <FILE|DIR>      use image files instead of the camera (sorted, one frame each)
      --debug-dir <DIR>       save the warped card, title crop and reader output for each read
      --data-dir <DIR>        override the data dir (default $XDG_DATA_HOME/mtgcat, usually ~/.local/share/mtgcat)
  -q / -v                     less / more logging on stderr
```

Exit codes: 0 ok (or Ctrl-C), 1 runtime error, 2 usage, 3 card data missing, 4 camera unavailable (with a hint about `lsusb`, the `video` group and `devices`), 5 `--once` timed out (`--timeout SECS`).

Output rules: names only on stdout; everything else on stderr, so `mtgcat --once | xargs` works.

## 8. Crates

| Need | Crate | Why |
| --- | --- | --- |
| CLI | `clap` 4.6 (derive) | Standard; already in Ryan's cargo registry cache |
| Camera | `v4l` 0.14 | Direct V4L2 mmap streaming, Linux only, no `libv4l-dev` needed (the optional `libv4l` feature is left off). Small and predictable. Last released 2023, so keep the V4L2 access behind a `FrameSource` trait; `nokhwa` 0.10.11 (updated 2026-05) is the swap-in alternative |
| Image decode / ops | `image` 0.25 (features `jpeg`, `png` only) | MJPG frame decode, PNG/JPEG for debug and VLM payloads |
| Geometry | `imageproc` 0.27 | Canny, contours, polygon approximation, perspective warp (`Projection`), morphology; avoids OpenCV |
| Fuzzy match | `strsim` 0.11 | Damerau-Levenshtein and Jaro-Winkler, tiny, no deps; present in his registry cache |
| HTTP | `ureq` 3 (rustls) | Blocking and small. `reqwest` 0.13 would pull in an async runtime for a handful of requests. Used for Scryfall and the VLM endpoint |
| Gzip / JSONL | `flate2` 1.1 + `serde` / `serde_json` | Stream-decode `jsonl.gz` line by line into a slim struct |
| Base64 | `base64` | `data:` URL for the VLM image |
| Paths | `directories` 6 | XDG data dir |
| Errors / logs | `anyhow`, `thiserror`, `log` + `env_logger` | Simple |
| Shutdown | `ctrlc` | Clean exit on Ctrl-C (release the camera) |
| Dev | `tempfile`, `assert_cmd` | CLI tests |

Crate versions above were checked on crates.io on 2026-12-09 where numbers are given; pin exact versions in Cargo.lock at milestone 0. First step of milestone 0 is to confirm `v4l` and `imageproc` compile on this box without extra system packages.

Runtime dependency: the `tesseract` command and English data (Debian packages `tesseract-ocr`, `tesseract-ocr-eng`). `mtgcat` checks for it at start and reports a clear error if missing.

## 9. Module layout

```
omdx-mtgcat/
  Cargo.toml            (package.metadata.deb for cargo-deb)
  Makefile              (written in this plan)
  PLAN.md  README.md
  man/mtgcat.1          (optional; the Makefile installs it if present)
  src/
    main.rs             parse args, dispatch
    cli.rs              clap definitions
    config.rs           defaults, data dir, thresholds
    pipeline.rs         wires source -> detector -> tracker -> reader -> matcher -> output
    output.rs           plain / NDJSON printer, exit codes
    preview/            MJPEG-over-HTTP preview server, encoder thread, overlay drawing
    capture/
      mod.rs            trait FrameSource { fn next_frame() -> Result<Frame> }
      v4l.rs            device pick, format negotiate (MJPG/YUYV), mmap stream
      files.rs          --input directory / file source
    vision/
      mod.rs            Frame, Quad types
      detect.rs         edges, contours, quad filter
      warp.rs           perspective warp, title crop, orientation variants
      sharpness.rs      Laplacian variance
      tracker.rs        stability window and latch/debounce state machine
    read/
      mod.rs            trait NameReader { fn read(&Crop) -> Result<RawRead> }
      tesseract.rs      spawn `tesseract stdin stdout --psm 7`, parse TSV for confidence
      vlm.rs            OpenAI-compatible chat call with image_url
    catalog/
      mod.rs            Catalog { names, aliases }, CardId { oracle_id, name, face }
      bulk.rs           bulk-data listing, jsonl.gz stream, slim parse
      index.rs          load / save names-v1.jsonl + meta.json (versioned, atomic)
      normalize.rs      accent fold, punctuation strip
      matcher.rs        exact, then fuzzy with margin check
  tests/
    fixtures/           small hand-made names list; synthetic card images generated at test time
    cli.rs              assert_cmd end-to-end on --input
  scripts/
    fetch-test-images.sh  (manual, not part of make) downloads ~30 Scryfall card images into
                          a gitignored dir to generate warped test photos
```

## 10. Milestones

0. Scaffold: Cargo.toml (edition 2021, `[package.metadata.deb]` with assets for `usr/bin/mtgcat`, README, man page; `depends = "$auto, tesseract-ocr-eng"`), clap skeleton, CI-less `make test` green, confirm `v4l`/`imageproc` build here.
1. Catalog: `data update`, `data status`, index load/save, normalize + matcher, `match` subcommand. Unit tests with fixture names; one real update run against Scryfall.
2. Reader (tesseract): crop, spawn, parse; run on saved title crops and on synthetic photos.
3. Detection: quad finder, warp, title crop; synthetic perspective tests, then real photos of Ryan's cards (needs camera or a phone photo set). Tune thresholds.
4. Capture: `v4l` source, `devices` subcommand, MJPG/YUYV handling. Hardware validation. BLOCKED until the camera shows up on buzz (section 3.3).
5. Tracker and output: stability window, latch/debounce, `--once`, `--json`, exit codes, `--debug-dir`.
6. VLM fallback: serve `qwen2.5-vl-3b-instruct` with `models serve` on port 8081, implement the client, benchmark against `unlimited-ocr-2` and the 7B with `models bench`, set the default from measurements.
7. Packaging: README, optional man page, `make install` and `make deb` verified (cargo-deb path and dpkg-deb fallback produce the same file list), `lintian` if installed, tag v0.0.1.

Rough effort: milestones 0 to 3 about 2 to 3 working days with a bench of test images; 4 to 7 about 2 days once the camera works.

## 11. Testing approach

- Unit: normalization, matcher (typos, accents, `//` cards, ties), geometry (aspect filter, corner ordering), debouncer state machine as a pure function over a scripted sequence.
- Synthetic images: render known card images (fetched manually from Scryfall into a gitignored folder, never committed) onto random backgrounds with rotation, perspective, blur and brightness changes. Assert detection finds the quad and the matcher returns the right name.
- Golden set: 50 real photos of Ryan's cards under his normal lighting with expected names in a TSV. Target (to be confirmed or revised after first run): at least 90% correct on the tesseract path and no wrong name printed with score above 0.95.
- CLI end-to-end: `assert_cmd` runs `mtgcat --input tests/... --json --once --data-dir <fixture>`; `data update` tested against a local mock HTTP server, not the real API.
- Manual hardware test checklist: card held still, moved quickly, removed and re-presented (must print twice), two different cards in sequence, foil and sleeved cards.
- `make test` needs neither camera nor network nor a model server.

## 12. Risks and open questions

Risks
- Camera not visible (blocker for milestone 4 only; milestones 0 to 3 can proceed with `--input`).
- OCR on glare, foil, borderless or showcase frames and old-border cards will fail some reads; fuzzy matching helps but the VLM fallback and a "wait for a better frame" policy matter.
- A VLM can answer with a plausible but wrong name: always validate against the list, and require agreement with a second read if the score is below 0.95.
- Memory pressure: qwen3-8b already holds the GPU memory; a vision server on the same iGPU will be slow or offload layers to CPU.
- `v4l` crate has been quiet since 2023; the `FrameSource` trait limits the blast radius.
- Scryfall terms: accurate User-Agent, caching, no redistribution. The data is fetched at runtime only.
- Some cards share names across layouts or reuse text (tokens); tokens excluded by default.
- Very short names (for example "Ow" or "Fog") fuzzy-match poorly; the margin rule may refuse them.

Open questions for Ryan
1. Where is the camera? It is not visible to buzz at the moment (no device in `lsusb`). Which port, which model?
2. OK to add `ryanw` to the `video` group and install `v4l-utils` when we get to hardware testing (these are manual steps, not Makefile steps)?
3. English cards only for v0.0.1, correct?
4. Is `~/.local/share/mtgcat` fine for the card-name cache?
5. Maintainer string for the `.deb`: `Ryan Warren <ryanw@buzz>` (what the omdx packages use), or another?
6. Should the VLM fallback target port 8081 (leave `qwen3-8b` on 8080) or should we switch the running server?
7. Do you want the tool to also keep a log or counter of cards seen (collection tally)? Assumed not for v0.0.1.

## 13. How v0.0.2 (set detection) fits

Leave these seams now; no v0.0.2 work in v0.0.1:
- `Detection` keeps the full warped card image, not just the title crop, so a second region (collector line at the bottom left of the card, about y 92% to 97%) can be read later.
- The result type is `CardIdentity { oracle_id, name, face, set: Option<SetGuess> }` and JSON output already has room for `set` and `collector_number` (omitted when unknown).
- The pipeline has a `Resolver` stage after the matcher. v0.0.1's resolver is a no-op.
- The data layer has a schema version and separate index files, so a printings index (`printings-v1`) built from Scryfall `default_cards` (set code, collector number, released date, `illustration_id`, image URIs) can be added with `mtgcat data update --with-printings`.
- Likely v0.0.2 approach: OCR the set code and collector number from the card's bottom-left line and look the pair up in the printings index. For older frames without that text, compare the set symbol and art crop by perceptual hash against images of only the printings of the already-identified card (a few to a few dozen downloads from the Scryfall image CDN, cached), instead of a full image corpus. Respect the Scryfall image rules (no distortion or recoloring of displayed images; hashing is internal).
- Needs a separate plan.

## 14. Makefile

See `Makefile` in this directory. Targets: `build`, `build-release` (was `release` before v0.0.6), `test`, `install` (default `PREFIX=$(HOME)/.local`, `DESTDIR` supported), `uninstall`, `deb`, `clean`, plus `help`.
- `deb` uses `cargo deb` when it is installed (it is, 3.8.0), otherwise a `dpkg-deb` fallback that stages with `make install DESTDIR=... PREFIX=/usr`. The file name is `target/debian/mtgcat_<version>-1_<arch>.deb` in both cases. The version always comes from `Cargo.toml`.
- It never runs sudo, apt or any one-off system change, and never installs cargo-deb for you.
- `make install` as a normal user writes only to `~/.local` by default. For a system install use the `.deb` with `sudo dpkg -i` by hand.
- Until `Cargo.toml` exists (milestone 0) every target except `help` stops with a clear message.

## 15. v0.0.1 as built (2026-12-09)

### 15.1 Camera facts

- Logitech HD Pro Webcam C920 (046d:082d) on `/dev/video0`. Its stable path is `/dev/v4l/by-id/usb-046d_HD_Pro_Webcam_C920_872D027F-video-index0`, which is mtgcat's default device. The rear USB port didn't work; the front port does.
- MJPEG, H.264 and YUYV up to 1920x1080 (YUYV up to 2304x1536). mtgcat uses MJPEG 1920x1080 and falls back to YUYV. The `v4l` crate needs only kernel ioctls.
- `ryanw` has read/write access through a logind ACL. No `video` group change or `v4l-utils` was needed.
- The first frames are overexposed, so mtgcat ignores the first second (`--warmup 1.0`).
- Autofocus (continuous) is on. With the card held about 15 cm away, leaning on a bottle, the title text is about 15 px tall and soft. Sharpness is 3 to 12, against 400 to 2000 for a clean synthetic photo. tesseract can't read that, but the vision model can (section 15.6).
- A raw ffmpeg frame (`samples/live-card.jpg`) is **not mirrored**. Mirroring seen in a preview app comes from that app, not the capture path.

### 15.2 Approved design changes (implemented)

1. **Sharpness gating.** Each title crop gets a variance-of-Laplacian score, measured after resizing to 400 px wide, plus checks for glare (share of pixels >= 250), brightness and contrast.
   - Frames below threshold are never sent to tesseract.
   - Flags: `--min-sharpness` (default 20), `--max-glare` (0.08).
   - The vision model has its own, looser gate: `--vlm-min-sharpness 3`. Measured: a 1 px Gaussian blur scores about 100, 2 px about 4 to 20, 4 px about 2.5.
2. **Confidence rule.** A read counts only when all three hold:
   - OCR confidence >= `--min-ocr-conf` (25; tesseract's confidence is poorly calibrated on the Beleren title font)
   - match score >= `--min-score` (0.85)
   - lead over the best *different* card >= `--min-margin` (0.06). An exact match only has to beat the runner-up, for real name pairs like Lightning Bolt and Lightning Colt.
3. **Continuous reading and voting.**
   - While a card is in view, mtgcat reads every `--read-interval` (0.2 s).
   - Each confident read is a vote. A name is printed once it has `--votes` (3) votes and leads.
   - If a different name later reaches 3 votes and leads the printed one by `--correction-margin` (2), mtgcat prints a correction: `New (corrected, was: Old)`, or `{"event":"corrected","previous":...}` in JSON.
   - Votes reset when the card leaves the frame for `--absent` (0.8 s).
4. **`--confirm`.** mtgcat shows its guess on stderr; Enter accepts and `r` re-reads (resets the votes). It's off by default.

### 15.3 Mirroring: `--flip none|h|v|auto` (default auto)

- Upright and 180-degree reads are always tried.
- `auto` adds left-right and top-bottom mirrored reads only when the normal reads aren't confident, and keeps whichever matches best.
- `h` or `v` reads mirrored first.
- Measured on mirrored synthetic photos: 17/20 correct with `auto`. On the real camera nothing is mirrored, so `auto` only costs extra tesseract calls on frames that are unreadable anyway.

### 15.4 Streaming and card swaps

- Without `--once`, mtgcat runs until Ctrl-C. Each card is one line on stdout, flushed per line, so `| tee` works.
- `-o/--output FILE` appends the same lines (text, or JSONL with `--json`).
- A **new card** (new session, new vote) starts in either of two cases:
  - the card leaves the frame for `--absent` seconds;
  - the 64-bit dHash of the flattened card's art box changes by more than `--swap-bits` (20) for 3 frames that also **agree with each other**. Detection glitches give hashes that disagree, so they're ignored. This catches a quick swap even with no empty frame in between.
- A swap is never reported as a correction. A correction is always the same physical card.
- Before anything has printed, a "swap" only re-anchors the session and keeps the votes. That's almost always the detector settling on a better outline.
- Unit tests: `stream::back_to_back_swaps_are_new_cards` (A, B, C, A with no gaps prints 4 cards and no corrections), `swap_with_unreadable_frames_between`, `correction_stays_in_session`, `early_reanchor_keeps_votes`, `remove_and_present_again_prints_twice`.

### 15.5 Detection and reading (changes from section 6)

- **Card finder.** Canny edges at 640 px wide, then two sources of candidates:
  - outer and hole contours (convex hull, then a 4-point polygon or the minimum-area rectangle);
  - Hough line pairs that form card-shaped quads. Three-sided quads are completed from the 63:88 aspect when one side has no edge, for example a card top against a dark object or a bottom cut by the frame.
- **Candidate scoring.** Each side scores its edge support minus the support on its extensions past the corners, because card edges stop there. There's a small bonus for size and for being near the previous frame's quad, and a penalty for landscape, which stops the lower half of a card (also roughly 1.4:1) from winning. Aspect tolerance is 10%.
- **Contours alone failed on the live scene.** The card outline merged with the table and bottle edges. The line finder fixed that.
- **Reading.** Three crops per orientation, run in parallel through the `tesseract` CLI:
  - a title strip for a quad on the outer border (PSM 7);
  - a title strip for a quad on the inner frame (PSM 7);
  - the top 20% of the card in block mode (PSM 6), where each line is matched separately. This rescues slightly wrong quads.
  - Strips are contrast-stretched and padded with white; text touching the edge broke tesseract.
- **Matcher.**
  - Folds common OCR confusions (1/l, 0/o, 5/s, 8/b, rn/m) and accepts a missing space ("SolRing").
  - Ignores trailing junk words with a penalty.
  - Whole card names win over identical face names; for example, "Lightning Bolt" isn't the face of "Emeritus of Conflict // Lightning Bolt".
  - The data has 35,336 names (English, no tokens or art cards) and 37,081 searchable aliases. A match takes about 30 to 60 ms.
- **Vision fallback** (`--reader auto`, the default):
  - It's used only if `GET {endpoint}/models` answers at startup. Otherwise it's off, with a note at `-v`.
  - It's called for frames with no confident tesseract read, at most once per `--vlm-interval` (2 s).
  - It gets the top 20% of the card and must answer NONE when no title is visible.
  - Its answer is matched strictly (no prefix leniency). This was needed: "Ghastly Golem" became "Ghastly", and a quad missing the title produced invented names like "Goblin King".
  - It still has to pass the confidence rule and the vote.

### 15.6 Measured results (buzz, release build)

`make test`: 37 unit tests pass, with no camera, network or model needed.

Accuracy uses tesseract only, one image per card (no voting): 20 Scryfall `normal` scans and synthetic 1280x720 photos made from them by `scripts/synth.py`.

| Set | Correct | Wrong | Notes |
| --- | --- | --- | --- |
| Clean scans | 19/20 | 0 | The miss is Fire // Ice (split card, sideways titles: not supported) |
| Photo (perspective, rotation, clutter) | 17/20 | 0 | |
| Upside down | 19/20 | 0 | |
| Mirrored (`--flip auto`) | 17/20 | 0 | |
| Dark (35% brightness) | 15/20 | 0 | |
| Blur, 1 px | 15/20 | 0 | |
| Blur, 2 px | 1/20 | 0 | 18 gated out |
| Blur, 4 px | 0/20 | 0 | All gated out |
| Glare over the title | 0/20 | 0 | Unreadable; no wrong names |

- **No wrong name was printed in any set.**
- **Sequences** (`--sequence`, frames 0.25 s apart, `scripts/sequences.py`):
  - blurry then clear: nothing during the 6 blurry frames, then "Serra Angel" once;
  - 4 back-to-back swaps: 4 names, 3 "swapped in" events, no corrections;
  - fake "Lightning Helix" title then the real card: "Lightning Helix", then "Lightning Bolt (corrected, was: Lightning Helix)" (JSON `corrected`, votes 5 vs 3).
- **Speed:**
  - tesseract takes 100 to 135 ms per call; 6 calls run in parallel per frame;
  - detection, decode and warp take about 65 ms per 1080p frame;
  - about 0.6 to 0.8 s per still image with all crops; about 1.2 s when mirrored tries run too.
  - qwen2.5-vl-3b (Q4_K_M, `-ngl 2`, mostly CPU because qwen3-8b holds the iGPU) takes about 2.5 to 3.5 s per read; with `-ngl 99` about 1 s (15.6d).
- **Live camera, Strix Serenade, card about 15 cm away, autofocus:**
  - tesseract only: every frame gated as blurry (sharpness about 3.5), so the status read "card in view, waiting for a clear picture" and `--once --timeout 15` exited 5.
  - With the vision model on port 8081: `--once` printed "Strix Serenade" after about 13 s. 4 vision calls; one misread "Sirens Serenade" was rejected.
  - Streaming for 40 s: 12/12 vision reads correct, printed once, written to `-o`, no false swaps. (Before the detection fixes, an earlier run had false swaps and invented names. That's why the strict matching, NONE prompt, tighter aspect and smaller stickiness bonus exist.)

### 15.6b Preview stream (`--preview`)

Why: only one process can stream from `/dev/video0`, so `mpv` and `mtgcat` can't both read the camera. mtgcat now owns the camera and re-serves its frames.

- **Server** (`src/preview/mod.rs`, std only): `--preview [ADDR]` (default `127.0.0.1:8090`, localhost unless asked; non-local binds print a warning, there's no auth). `/` and `/stream.mjpg` give `multipart/x-mixed-replace` JPEG (HTTP/1.0, boundary `mtgcatframe`); `/snapshot.jpg` one frame; `/view` a tiny HTML page. Max 16 viewers.
- **Cost:** the capture thread copies a raw frame into the hub only when a viewer is connected and at most `--preview-fps` (default 10) times a second. A separate encoder thread sleeps when nobody is connected; otherwise it decodes, shrinks by an integer box filter to about `--preview-width` (default 960), draws the overlay and JPEG-encodes (about 20 ms per frame, so about 20% of a core). Each viewer thread takes only the newest frame, so a slow viewer skips frames and never delays others or the detector. The pipeline only stores a small `Overlay` struct per processed frame. The preview keeps running while the vision model is busy.
- **Overlay** (`src/preview/overlay.rs`, `font8x8` bitmap font, no system libs): card outline coloured by state (grey searching, orange poor picture, yellow reading, green confident), cyan title box (drawn rotated when the best read was upside down), and a top-left panel with the state, the leading guess with its vote count and the last printed name. The outline is dropped if the pipeline stops updating for 6 s.
- **Camera busy:** `CameraSource::open` now waits for the first frame and turns `EBUSY` into: "camera /dev/video0 is busy: ... run `mtgcat --preview` ... mpv ..." (exit 4).
- **mpv flags that work** (tested 0.41): `mpv --profile=low-latency --demuxer-lavf-format=mpjpeg --vo=kitty --vo-kitty-use-shm=yes http://127.0.0.1:8090/`. mpv also autodetects the stream without `--demuxer-lavf-format=mpjpeg`, but the flag skips probing. mpv warns that mpjpeg has no timestamps; harmless with `low-latency` (untimed).
- **Tests:** overlay colours/scaling/title box/clipping, part framing, headers, routing, a loopback server with two simultaneous viewers plus snapshot and 404, viewer count returning to zero, slow viewers get the newest frame, box downscale, render dimensions.

### 15.6c Focus control (`--focus`, `--exposure`, `mtgcat camera`)

Findings on the C920 (live, card flat at about 28 cm):
- Starting a stream (ffmpeg, mpv, mtgcat) leaves `focus_automatic_continuous` at 0 and the lens at `focus_absolute` 0 (far). A "before" frame from plain ffmpeg is therefore a fixed far focus. Turning continuous AF on afterwards (`--focus auto`) did not help either: title sharpness stayed 2 to 12 for 25 s.
- Sharpness of the title strip against `focus_absolute` (one sweep): 0:6.7 15:22 20:42 25:151 30:241 35:194 50:9 then about 3 up to 250. The peak is about 10 units wide, at 30 for this distance, and every sweep found 30.
- The camera also forgets autofocus when the next stream starts, so mtgcat reads the controls before it opens the stream and restores those values at exit (also on SIGINT, SIGTERM, a second Ctrl-C and error exits).

Design:
- `src/capture/controls.rs`: V4L2 controls through the `v4l` crate (query, get, set; snap to range and step), `mtgcat camera` listing, remembered values, restore.
- `src/focus.rs`: `Sweeper`, a pure state machine fed (time, sharpness) that returns focus values to set: coarse pass from the near end with settle time and median-of-3 per position, early stop after a peak, fine pass of plus or minus 10 in single steps, move to the winner and measure it as the reference, then monitor. A new card session verifies the current position (keeps it if at least 60% of the reference), else searches. Sustained sharpness below 50% of the reference (8 readings) searches again. Fully tested with fake sharpness curves, lens lag, flat scenes, restarts and blips (13 tests).
- Pipeline glue: sharpness is `quality::measure` of the title strip. While searching, the region is frozen at the card outline known when the search began (or the middle of the frame if no card was seen), because the card drops out of detection at blurry lens positions; a card appearing during a middle-of-frame search restarts it. Reading is skipped while searching.
- Why `sweep` is the default: on this camera continuous AF did not find the card and the sweep did, in about 10 s, at no cost once locked. `--focus auto` is the escape hatch for other cameras. If the camera has no manual focus the option is ignored with a message.
- `--exposure N` is optional and untouched by default (exposure 333 x 100 us with dynamic frame rate on was fine here).
- Also changed: when the vision model is asked about a frame, a mirrored or turned orientation is used only if tesseract clearly prefers it (score at least 0.8 and 0.15 above upright); junk reads of stylised titles used to send the model a mirrored strip, which answered NONE.

### 15.6d Speed: name within 10 s (detector outer edge, focus memory, background vision model)

Goal from Ryan: name printed within 10 s of placing a card, ideally 3-5 s, without more wrong names.

Changes:
- Detector (`src/vision/detect.rs`): rectangles may be the card or its art box, text box or inner frame (measured layouts: old frame art 0.110-0.880 x 0.075-0.524, text 0.110-0.887 x 0.580-0.896; modern art 0.080-0.922 x 0.110-0.559, text 0.080-0.922 x 0.625-0.925); each is extrapolated to the outline it implies. Score = edge support (a lone straight edge, minus support on parallels 4-8% away and beyond the corners; a side cut by the frame is ignored) + structure (art/text box lines where the layout puts them, minus nearby parallels, so text and texture don't count) + size - keystone. Colour-opponent edge channels (R-G, B-(R+G)/2) find a green border on brown cardboard. The best 40 outlines are snapped onto edges within 5 px. Outlines below total 0.8, or below 0.9 without structure 0.4, are rejected (busy desk, blurry frames during a focus search). Tracking: the previous outline is snapped and kept while edge and structure stay >= 0.35 (about 60-100 ms per 1080p frame); a full search (about 350 ms) runs every 8th frame or when tracking fails.
- Regression set `tests/detect-regression.tsv` (frames under gitignored `samples/`, outer corners marked by hand with a grid overlay; IoU >= 0.85, plus no-card frames): flat Essence Filter on cardboard (sharp and blurry) 0.97, Strix Serenade leaning on a bottle with its bottom cut off 0.89-0.91, Essence Filter upright beside a tub (overlay painted out) 0.95, three no-card frames: nothing.
- Focus (`src/focus.rs`): the locked position (only when locked on a card) is saved to `~/.local/state/mtgcat/focus.tsv`. Next start sets it before the first frame; reads run at once; a fine-tune visits -5, -10, +5, +10 while reading continues, then locks on the best; full search only if nothing reaches sharpness 20.
- Vision model (`src/read/vlm.rs` `VlmWorker`): own thread, one request in flight, warm-up request at start, strip shrunk to 448 px wide (fewer image tokens). Tesseract keeps reading meanwhile. For `--input` files the answer is awaited so results don't depend on timing.
- Fast accept (`src/vote.rs`): 2 strong reads (exact name, margin >= 0.05) print when no other name was read for the card; otherwise the 3-vote rule; corrections unchanged. 5 new voter tests.
- tesseract: inner-frame crop upscaled 3x in block mode; a lower copy of the outer crop; matcher costs half an edit for OCR confusions (c/e, c/t, e/g, e/q, i/l, f/t, u/v), applied to the best 500 plain matches; loose rule (score 0.72, margin 0.15, 8+ letters, OCR conf 5+). Flat Essence Filter: tesseract "QsseneeFilcer OK" -> Essence Filter 0.775, margin 0.19.
- Preview `/raw.jpg`: full camera frame without overlay, for collecting regression frames.

Measured (buzz, release build):
- Vision server: Ryan's running server had `-ngl 2` (2 of 37 layers on the iGPU; mostly CPU). Same build with `-ngl 99`: about 0.9-1.5 s per title read (0.7 s at 336 px, 1.0 s at 448 px, 1.5 s at 616 px) against 3.0-4.2 s with `-ngl 2`. Both read "Essence Filter" correctly.
- Placement to print, recorded sequences (4 empty-desk frames, then 12 jittered card frames, fresh frames each run so the server's prompt cache can't help; file mode, which waits for each vision answer, so live is no slower): flat Essence Filter, tesseract only 1.2 s (3 votes); vision model only on GPU 1.9-2.0 s (2 strong reads); on the `-ngl 2` server 6.3-6.6 s. Strix Serenade leaning on the bottle (soft title, tesseract can't read it): GPU 2.2-4.0 s, `-ngl 2` server 6.5-9.9 s, one run of three printed nothing in 12 frames.
- Accuracy, tesseract only, 0 wrong names in every set: scans 19/20 (=), photo 19/20 (was 17), upside 19/20 (=), mirrored 16/20 (was 17), dark 16/20 (was 15), blur 1 px 18/20 (was 15), blur 2 px 3/20 (was 1), blur 4 px and glare 0/20 (=). Sequences unchanged (blurry then clear, 4 swaps, fake Helix then corrected Bolt).

### 15.6e Viewer subcommands (`mtgcat mpv`, `mtgcat vlc`)

- `mtgcat mpv [viewer/reader options] [-- mpv options]`, same for `vlc`. Arguments after the subcommand are collected raw (argv is read before clap parses, because clap drops the `--` inside trailing arguments) and sorted in `src/viewer.rs`: viewer options (`--preview`, `--vo auto|kitty|window`, `--names auto|live|after`, `--cvlc`, `--wait`), reader options, and player options after `--`.
- Port check: `GET /view`; mtgcat answers with `<title>mtgcat</title>`. Connection refused = start a reader child (`mtgcat --preview ADDR ...`, own process group, `PR_SET_PDEATHSIG` SIGINT). Something else = error.
- mpv kitty: `--vo=kitty --vo-kitty-use-shm=yes` (not over ssh) `--vo-kitty-alt-screen=yes --really-quiet`. Terminal (from `/dev/tty`) termios saved before mpv; after mpv exits: kitty image delete, mouse off, leave alt screen, cursor, keypad normal, `tcsetattr` saved, 200 ms, `tcflush(TCIFLUSH)`. Tested in a pty: normal end, Ctrl-C and `kill -KILL` of mpv all leave icanon/echo on and end with the reset sequence. Checked by capturing escape sequences, not by looking at kitty.
- Card names: held back and printed after exit when mpv draws in the terminal; live otherwise; `-o FILE` records live.
- VLC 3.0.23 is installed; it picks the mjpeg demuxer for the stream itself. `vlc --network-caching=100 --live-caching=100 --no-one-instance`.

### 15.7 Known limitations (v0.0.1)

- tesseract needs a reasonably sharp title (about 25 px or taller). With this camera, hold the card closer, so it fills more of the frame, and let focus settle, or run the vision server.
- Split cards (sideways titles) and some special frames aren't read. Neither are non-English cards.
- Strong glare on the title blocks reading.
- The vision model can still invent a name when the crop is wrong. The confidence rule and the 3-vote rule are the guard. `--confirm` is there for catalog-grade accuracy.
- Card detection is tuned on one scene and synthetic data. A busy background or a hand covering a corner can produce a wrong quad, which then just reads nothing.
- The preview is MJPEG only (no audio, no authentication); on a slow link lower `--preview-fps` / `--preview-width`.
- Focus: a search takes about 10 s and needs a card in view; the lens positions are only valid for this camera's 0-250 range. A card moved to a different distance after locking triggers a new search only once sharpness collapses.
- Old-frame cards: fixed in 15.6d (outer edge found from the inner boxes). Detection is still tuned on a handful of real frames; a hand covering two corners loses the card.
- Focus memory is per camera device path; a card held at a very different distance than last time costs a fine-tune plus a full search (about 12 s) the first time.

### 15.8 v0.0.2 seams kept

- `CardIdentity.set` exists; JSON omits it while it's unknown.
- The full flattened card is kept per read, so the collector line (bottom left) can be cropped later.
- The art hash used for swaps can later rank printings.

## 16. v0.0.2: picture matching and `--set` (built 2026-12-09, branch `image-match`)

Ryan approved keeping picture matching separate from the title method: `--method text|image|both`, default `text`. A Python prototype (`scratch/image-match-test/`, see its README and `res_*.json`) showed the Scryfall small images (146x204) are enough; v0.0.2 ports it to Rust.

### 16.1 Commands and options

- `mtgcat index build [--bulk unique_artwork|default_cards] [--keypoints N] [-j N]`: reads the fetch script's manifest and images (`~/.local/share/mtgcat/images/<bulk>-small.tsv`, `<bulk>/small/`) and the bulk JSONL (names, oracle ids, faces, illustration ids; art-series cards are skipped because they repeat a real card's art under another name), extracts features on all cores (rayon) with progress, and writes `~/.local/share/mtgcat/art/art-v1.{bin,kp,cards.jsonl,meta.json}` atomically (meta last). Re-runnable. Default `--bulk unique_artwork`; `default_cards` must be asked for because it is about twice the images and index.
- `mtgcat index info | query IMAGE... | eval [--root DIR]`.
- Run options: `--method text|image|both`, `--set`, `--shortlist 50`, `--query-keypoints 800`, `--min-inliers 30`, `--inlier-ratio 2` (and a hidden `--match-region` used for experiments).
- `mtgcat mpv` / `mtgcat vlc` pass `--method` and `--set` to the reader they start, like any other reader option.
- Missing index: `--method image|both` exits 3 with the two setup steps (fetch script, then `mtgcat index build`).

### 16.2 Matcher (`src/art/`)

- `features.rs`: card resized to 146x204; art box (0.10, 0.13)-(0.90, 0.53). 256-bit pHash (16x16 low-frequency DCT block of the 64x64 gray art, median threshold), 256-bit dHash (17x16), 12x4x4 HSV histogram (sqrt, Hellinger), 8x8 Lab thumbnail standardised per channel. Stored quantised: 448 bytes per image. Distance = mean normalised Hamming of both hashes + 0.5 histogram + 0.5 thumbnail ("hash+hist+tiny", the prototype's best coarse score).
- `keypoints.rs`: grey card upscaled to 292x408, CLAHE (4x4 tiles, clip 2). FAST-9 (own implementation with 3x3 non-max suppression on the FAST score; imageproc's `corners_fast9` has no suppression and returned ~30,000 corners per image) on 2 pyramid levels (1, 1/1.25), ranked by Harris response, capped per 6x8 grid cell, up to 300 per index image and 800 per camera card. 256-bit BRIEF on a 7x7 box-smoothed image, un-steered (cards are warped upright; turned cards are queried turned). Matching: Hamming NN, ratio 0.85, distance <= 128, one query point per index point; RANSAC (400 iterations) on a similarity transform limited to scale 0.6-1.6 and +-25 degrees, 8 px threshold. Score = inliers.
- Accept: best >= 30 inliers and >= 2x the best candidate of a *different* card (same oracle id = same card, so prints and faces of one card never count as the runner-up). Strong (prints after `--fast-votes`): >= 60 inliers and >= 3x.
- Orientation: upright, then 180 degrees; mirrored too with `--flip auto` when nothing was accepted.
- Pipeline: picture attempts are `Attempt`s with an `ArtHit`; they feed the existing voter, corrections, swap detection (unchanged art dHash), `--confirm`, preview overlay and JSON. JSON gains `method`, and `inliers` / `runner_up` for picture matches. `--method both`: picture first; title only when the picture isn't accepted; one cross-check title read after a picture match printed; a confident title naming another card gives a stderr warning and, with `--json`, an `event: disagree` line.

### 16.3 Crate choice

Pure Rust, no new system dependency. `libopencv-dev` is not installed on buzz (only the runtime `libopencv-*410` libraries), so opencv-rust was out without apt. The rust-cv crates (`akaze`, `cv-*`) are pure Rust but slow for 54k images and largely unmaintained; the matcher is small enough to write on top of `image` and `imageproc` (already dependencies), adding only `rayon`. The descriptors are ORB-like (FAST + BRIEF); AKAZE gave wider margins in the prototype but ORB-style was enough here.

### 16.4 Tuning (recorded camera frames, hand corners, 3 glare variants each, 24 queries)

| keypoints stored / settings | accepted | right card inliers (median / min) | worst wrong card (median / max) |
| --- | --- | --- | --- |
| 200, ratio 0.8, 5x5 box | 13/24 | 31 / 14 | 7 / 11 |
| 400 | 21/24 | 58 / 13 | 11 / 19 |
| 800 | 23/24 | 90 / 28 | 12 / 26 |
| 300, ratio 0.85, d <= 128, 7x7 box (chosen) | 22/24 | 61 / 16 | 12 / 24 |
| 400, ratio 0.85, d <= 128 | 23/24 | 64 / 24 | 13 / 21 |

300 keypoints is the size/accuracy compromise (624 MB index; 800 would be 1.6 GB). Using only the art region of the camera card was tried (`--match-region`) and was clearly worse: the frame and text of the exact printing are useful evidence. A shortlist of 100 instead of 50 recovered one glare case and lost a still to a distractor; 50 kept.

### 16.5 Results (`mtgcat index eval`, 54,115 images, 300 keypoints)

Build: 99.6 s wall on 16 threads (1,141 s CPU), 624 MB on disk (bin 25 MB, keypoints 584 MB, cards 15 MB); load 60-90 ms. Prototype: 95 MB float32 coarse features only, ~20 s, re-rank read JPEGs.

| group | n | right card first | accepted | wrong accepted | median ms (coarse + re-rank) |
| --- | --- | --- | --- | --- | --- |
| camera, hand corners | 6 | 100% | 100% | 0 | 18 (14 + 4) |
| camera, mtgcat's own detector | 6 | 100% | 100% | 0 | 17 |
| camera, 3% corner jitter | 48 | 100% | 100% | 0 | 17 |
| camera, rotated 3-5 degrees | 24 | 100% | 100% | 0 | 17 |
| camera, synthetic glare | 48 | 95.8% | 91.7% | 0 | 16 |
| camera, glare + jitter | 48 | 97.9% | 85.4% | 0 | 16 |
| Scryfall stills (20 cards) | 20 | 100% | 85% | 0 | 20 |
| synthetic photo / dark / blur1 / blur2 | 20 each | 100% | 90% | 0 | 18-20 |
| synthetic glare / mirror / upside | 20 each | 95-100% | 85-90% | 0 | 22-79 (more orientations) |
| synthetic blur4 | 20 | 95% | 25% | 0 | 54 |
| no-card crops of desk frames | 24 | - | - | 0 (max 5 inliers) | 27 |

Prototype for comparison (ORB K=200 / AKAZE K=50, cached descriptors, Python): base 100%, jitter 100%, glare 100%, glare+jitter 97.9% right card first; true inliers 31-200, wrong at most 36; re-rank ~50 ms (AKAZE 125-430 ms). Rust: right card first the same or within one case, wrong cards lower (max 24 on camera frames) but fewer true inliers (300 stored keypoints instead of 800), so glare cases are more often "not sure" than in the prototype; never a wrong accept. About 20 ms per orientation vs 40 + 50 ms.

Sequences (file mode, 0.25 s per frame): swaps prints Counterspell, Llanowar Elves, Counterspell in 3.4 s total vs 9.9 s for text; Shivan Dragon (the sample is the FDN printing, whose art the index has only in the 7th Edition frame) gets 39 vs 27 inliers and is not accepted, so `--method image` prints nothing for it and `--method both` falls back to the title and prints it. The fake-Helix correction sequence: picture says Lightning Bolt from the first frame (the art is Bolt's); `both` reports the title disagreement. Placement to print: the second agreeing read, i.e. about one `--read-interval` (0.2 s) plus ~20-40 ms after the card is found; not yet measured live (no card in front of the camera during this work).

### 16.6 `--set`

- Off by default; without it text and JSON output are unchanged except the new `method` / `inliers` / `runner_up` JSON keys.
- Text: `Strix Serenade (mh3 #71)`; `(mh3 #71?)` when other printings are unknown; `(mh3 #71 or: sld #5, ...)` when ambiguous. JSON: `set`, `collector_number`, `set_exact`, `set_confidence` (`exact` / `ambiguous` / `unknown`), `set_candidates`.
- Ambiguity: each index entry records its illustration id and the other printings with the same illustration (from `default_cards.jsonl`, either the build source or present next to `unique_artwork.jsonl`). Candidates = the matched print, shortlisted prints of the same illustration within 85% of its inliers, and same-art printings that aren't in the index at all.
- Tested on a small default_cards index (first 300 rows plus every printing of seven sample cards, 659 images, in scratch/): Counterspell still -> `dsc #114 or: fdc #61, cmr #395` (dsc is right; fdc uses the same image); Shivan Dragon -> `fdn #763` (exact, right); Strix Serenade live -> `pmh3 #71s or: pmh3 #71p, mh3 #71` (stamped promos are pixel-identical at this size).
- Title reads never get a set. `both`: a title read gets the picture's set when the picture's best match is the same card.

### 16.7 Known limitations (v0.0.2)

- Real camera evaluation covers only two physical cards (Essence Filter, Strix Serenade); the rest is synthetic.
- Same art in a very different frame, when the index only has the other frame (unique_artwork), may not reach the accept rule (Shivan Dragon FDN vs 7ED). A default_cards index fixes that case.
- Strong glare and heavy blur (4 px) are mostly reported as not sure.
- Set detection can't separate prints with identical images (stamped promos, reprints with the same frame); they are reported as ambiguous, not guessed.
- The index is 624 MB (unique_artwork); default_cards roughly doubles it. Build ~100 s.

## 17. v0.0.3: Scryfall link (`--link`, built 2026-12-09, branch `image-match`)

- **Flag:** `--link`, opt-in like `--set`. Text appends ` <url>` to the line (after any `(corrected, was: ...)`); JSON gets `scryfall_uri` only with the flag.
- **Which URL** (`src/link.rs`, `pipeline::link_for`): a picture match that named this card gives the printing's page `https://scryfall.com/card/{set}/{collector_number}/{slug}` from the index record (`ArtCard.set`, `.collector_number`, `.name`; `ArtHit.print`). This is independent of `--set` and of `set_confidence`: the matched image's printing is a real page of the right card. Everything else (title reads, `both` fallbacks) gives the oracle card's page.
- **Where the oracle page comes from:** `CardEntry.uri` (`"u"` in `names-v1.jsonl`), the `scryfall_uri` of the `oracle_cards` row, utm removed and `https://scryfall.com/` cut off (about 1.3 MB for 35k names). `names-meta` gains `links: true`; `data update` refetches when it is false, so existing installs fix themselves with one `mtgcat data update`. Without a stored page the link is `https://scryfall.com/search?q=!"Name"` (checked: 303 to the card page).
- **Why not derive from ids alone:** the oracle page needs the set and number of Scryfall's default printing, which the Oracle id does not give; `scryfall.com/search?q=oracleid:...` returns a results page, not the card. The picture index already stores set and number, so printings need no rebuild. Slugs follow Scryfall (ASCII, lower case, apostrophes dropped, other runs become `-`); a slug that is a little off is redirected by Scryfall (checked with a wrong slug: 301).
- **utm:** `strip_utm` removes every `utm_*` parameter and fragments (Scryfall adds `?utm_source=api`).
- **Tests:** URL building (slugs, percent-encoding of `1\u2605`, case), utm stripping, shorten/expand, catalog fallback, output line and JSON, `mtgcat mpv` argument pass-through, names parsing of `scryfall_uri`.

## 18. v0.0.4: price (`--price`, built 2026-12-09, branch `image-match`)

- **Module:** `src/price.rs` (parsing, spread, text, gate, cache, client, worker thread); wiring in `pipeline::PriceCtx` and `Output::emit_price`. HTTP with ureq (already a dependency). No network in tests: parsing uses fixtures in `tests/fixtures/` (trimmed Scryfall answers for Strix Serenade), the client tests run against a one-shot TCP stub on 127.0.0.1.
- **Which lookup:** `GET /cards/{id}` when a picture match named this card with `set_confidence == "exact"` and `--set` is on; else `GET /cards/search?q=!"NAME"&unique=prints&order=released` following `next_page` (same server only, at most 12 pages), 404 = no such card. Rationale for tying the printing to `--set`: Ryan's rule was "if no set is specified, show the spread"; without `--set` the line would show a printing's price without saying which printing. Decision for Ryan: price the exactly matched printing even without `--set`.
- **Never block the name:** a worker thread owns the lookups; `run()` submits a job after each `card`/`corrected` event and polls for answers each frame, printing them as their own text line / JSON event; at the end of the run (EOF, `--once`, timeout, Ctrl-C) it waits for outstanding jobs (12 s without progress, 3 s after Ctrl-C). Text: `\t$1.23 (foil $4.56)`, with `\t<Name>: ` in front when another card was printed after the one priced.
- **Spread math:** min and max over printings that have the price, nulls ignored; `print_count` counts all printings, `priced_count` those with a USD price; text says `(N priced)` when they differ. Equal min and max collapse to one amount.
- **API rules:** `User-Agent: mtgcat/<version>`, `Accept: application/json`, one process-wide gate keeps requests at least 100 ms apart (also across the pages of one search), 10 s timeout per request.
- **Cache:** `$XDG_CACHE_HOME/mtgcat/prices/` (`~/.cache/mtgcat/prices/`), one file per lookup (`card-<id>.json`, `name-<slug>-<hash>.json`) holding the parsed prices and the fetch time; 24 h; written atomically; failures are never cached.
- **Offline:** a network failure produces one stderr warning and no price; for the next 30 s further lookups are skipped silently so a run is not slowed down or flooded with warnings. HTTP errors (429, 5xx) warn per card.
- **Real API check (2026-12-09):** `mtgcat price "Strix Serenade"` -> `$1.85–$4.77 across 4 prints (3 priced, foil $2.66–$13.16)` (mh3 #71 $2.03, pmh3 #71p $1.85, pmh3 #71s foil only, mh3 #327 $4.77); `mtgcat price "Essence Filter"` -> `$0.12 across 2 prints (1 priced)` (ice #233 $0.12; me2 #160 is MTGO tix only); by id `42ac5ac7-...` -> `$2.07 (foil $3.03)` at the time of the run.
- **Limits:** prices are Scryfall's (TCGplayer USD, Cardmarket EUR, MTGO tix), daily snapshots; not a buylist price. Digital-only printings are included in the spread (they have tix only, so they count in `print_count` but not `priced_count`). Foil/etched ranges are over printings that list them.

## 19. v0.0.5: output formats (`--format`, built 2026-12-09, branch `image-match`)

- **Flag and the name clash.** `--format txt|json|yaml|html|csv`, default txt; `--json` = `--format json` (both together with a different format is a usage error, exit 2). Until v0.0.4 `--format` was the camera pixel format (auto|mjpg|yuyv). It is now `--pixel-format`; `--format mjpg|yuyv|auto` is still accepted and mapped to `--pixel-format` with a stderr note (`RunArgs::resolve_format`). Decision for Ryan: drop the compatibility shim later.
- **Design.** Every event (Record, PriceEvent, disagree, timeout) is turned into an insertion-ordered JSON map (`serde_json` `preserve_order`), then rendered by `src/format.rs`: json = the map on one line; yaml = `---` plus a block mapping (own small emitter: plain scalars only for `[A-Za-z][A-Za-z0-9 _./-]*` that are not YAML keywords, everything else double-quoted as JSON, which is valid YAML; nested `prices` is a block sequence); csv = fixed `CSV_COLUMNS` (35), unlisted scalars into `detail`, arrays joined with `|`, RFC 4180 quoting; html = `<tr>` per event. txt stays in `output.rs`. No new crates.
- **Streaming and closing.** `Output::new` writes the header (csv header, html head and table start) at once; `Output::finish` (called by `main` after the run, also from `Drop`, idempotent) writes the html footer to stdout and file. SIGINT/SIGTERM set `INTERRUPTED`, the loop leaves, pending prices are drained (3 s), then the page is closed; a second Ctrl-C exits at once. `mtgcat mpv|vlc` stop their reader with SIGINT, so a held html page is closed too. SIGKILL leaves the page open (still renders).
- **Files.** txt/json/yaml/csv append as before; csv writes the header only to an empty file; html truncates the file (a second page appended would be invalid). stdout and file get the same bytes (checked with `cmp`).
- **Timestamps.** JSON/YAML keep `ts` (Unix seconds); csv and html add `time`, ISO 8601 UTC with ms.
- **HTML safety.** Every value is escaped (`& < > " '`); a link is emitted only for `https://` URIs.
- **Tests.** CSV quoting and header/row width; YAML scalars, quoting and nested prices; HTML escaping, link rule, balanced tags, closed on `finish` and on drop; ISO time (leap days); Output files (html rewritten, csv one header, yaml/json appended); price and other events in csv; `--format` / `--json` / legacy pixel values; viewer pass-through of `--format csv -o`.
- **Validation by hand:** the yaml file loads with PyYAML `safe_load_all` (types: `"71"` stays a string), the csv with Python `csv` (35 columns per row), the html with `html.parser` (tags balanced), see the sample outputs in README.

## 20. v0.0.6: `--unique`, README, `make deps` and `make release` (built 2026-12-09)

- **`--unique`** (`src/unique.rs`): seen keys are the normalized card name, or with `--set` the printing
  (name, set, collector number) when `set_confidence` is `exact`; ambiguous/unknown sets and title reads use
  the name. A name-only key is seen if the name was seen under any key, and once recorded it covers every
  printing of that name. Per card session the filter remembers the key this run printed for it.
  `card`: suppress if seen. `corrected`: if this session printed, always emit; otherwise emit only if the
  corrected-to key is new. The wrong key (same normalized name as `previous`) is removed only if it was
  printed by exactly one session in this run and not loaded from the file.
  Preload from `-o FILE` (txt, json, yaml, csv) before the output file is opened; every card/corrected line
  counts, including a name a later correction replaced, so the file never gets duplicates.
  Suppressed events are not written and no price job is submitted; `--once` ignores them.
- **README** reworked (install, subcommands, main options, how models are used, data files, scripts).
- **Makefile**: `make deps` (opt-in, sudo apt-get), `release` renamed to `build-release`, new `make release`
  (GitHub release with gh; `DRY_RUN=1`).

## 21. v0.0.7: `--multiple-cards`, `--include-price-preview`, json array, yaml list (built 2026-12-09)

- **Detector** (`src/vision/detect.rs`): `maps()` (edge maps, once per frame), `track_one()` (follow one
  previous outline), `search()` (full search, every candidate passing the thresholds); `detect()` is
  built from them as before. `select_cards()`: drop "group" outlines (an outline holding 2+ smaller,
  similar-sized, non-overlapping card outlines), then greedy non-max suppression: an outline overlapping
  an accepted card by more than 25% of the smaller box is dropped. `detect_multi(prevs, full)`: followed
  outlines get +1.0 so they stay ahead; the full search runs when asked or nothing is followed.
  `DetectConfig::multi()`: min area 1.5% (3x3 page about 8% per card), max 60%, 32 lines, 120 refinements
  spread over regions (max 6 per region), follow thresholds edge 0.5 / structure 0.25 (a swapped-in card
  scored 0.32 structure and was lost every other frame at 0.35, so the swap was never confirmed).
- **Loop** (`src/multi.rs`): slots (number, quad, own `CardStream`, global session). Matching by centre
  distance <= 0.4 x card size and size ratio <= 1.6, nearest first. Full search: no slots, every 1 s, or
  0.3 s after a slot was lost. One read per frame: unnamed first, oldest read first; named slots every
  2 s. `poll_vlm_any` returns the tag (session) so answers go to their slot. `Unique` keeps a key per
  session (`card_in`, `corrected_in`, `end_session`).
- **Output**: json array (stdout `[`, `,\n`, `]` at finish; file: seek to the end of the last item, write
  item, rewrite `\n]\n`, `set_len`), jsonl, yaml list (`yaml_item`; old documents converted with
  `.bak`), csv columns from the existing header or `csv_columns(multi)`.
- **Price preview**: `PriceMeta.print` false = preview only; `PriceCtx::poll` returns (session, name,
  short USD) for the overlay; `drain` waits only for printing lookups.
- **Tests**: synthetic scenes (`scripts/multicard.py` -> `samples/multi/`, not in git; tests skip without
  them): 22/22 cards found at IoU >= 0.7 (pocket outlines and black-border inner edges are taken for the
  outline sometimes, IoU 0.72-0.80), no detections in the empty scenes or the real no-card frames.
  Full search 0.36-0.68 s per 1080p frame (single-card search 0.23-0.32 s), following 45-50 ms.
- **Known limitations**: a card about a quarter off the frame edge is found with a shorter outline and
  is not named; small titles (3x3 page) need `--method both`; each card is read less often than alone;
  txt output has no card numbers; the html output has no track column.
