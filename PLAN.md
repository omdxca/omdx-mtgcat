# mtgcat v0.0.1 implementation plan

Status: plan for review. No Cargo.toml or source exists yet. Date: 2026-12-09. Author: omdx-mtgcat agent for Ryan Warren.

`mtgcat` is a Rust command line tool. It watches a USB camera, detects a Magic: The Gathering card held in front of it, and prints the card's name.

| Version | Scope |
| --- | --- |
| v0.0.1 | Card name only (this plan) |
| v0.0.2 | Also the set (only leave room for it now, see section 11) |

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

### 3.3 Camera: BLOCKER, not visible to the machine right now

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
      --format <mjpg|yuyv>    force pixel format (default: prefer MJPG, then YUYV)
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
5. Maintainer string for the `.deb`: `Ryan W <ryanw@buzz>` (what the omdx packages use), or another?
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

See `Makefile` in this directory. Targets: `build`, `release`, `test`, `install` (default `PREFIX=$(HOME)/.local`, `DESTDIR` supported), `uninstall`, `deb`, `clean`, plus `help`.
- `deb` uses `cargo deb` when it is installed (it is, 3.8.0), otherwise a `dpkg-deb` fallback that stages with `make install DESTDIR=... PREFIX=/usr`. The file name is `target/debian/mtgcat_<version>-1_<arch>.deb` in both cases. The version always comes from `Cargo.toml`.
- It never runs sudo, apt or any one-off system change, and never installs cargo-deb for you.
- `make install` as a normal user writes only to `~/.local` by default. For a system install use the `.deb` with `sudo dpkg -i` by hand.
- Until `Cargo.toml` exists (milestone 0) every target except `help` stops with a clear message.
