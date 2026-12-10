# mtgcat usage guide

Hold a Magic: The Gathering card in front of a USB camera and `mtgcat` prints its name.

- **Recognise** the card by its title (tesseract, with an optional local vision model) or by its picture
  (`--method image|both`, matched against a local index of Scryfall images).
- **Add details** on request: the set and collector number (`--set`), the Scryfall page (`--link`) and the
  price (`--price`).
- **Several cards at once** (`--max-card-count K`, K >= 2): side by side or a binder page, each card followed and
  named on its own.
- **Output** as text, JSON, JSON lines, YAML, CSV or HTML (`--format`), to stdout and/or `-o FILE`;
  `--unique` prints each card only once.
- **Watch** the camera while it runs: mtgcat serves a preview stream that `mtgcat mpv` and `mtgcat vlc` show.

See [CHANGELOG.md](../CHANGELOG.md) for what each version added.

<!-- Demo video: uncomment when ready.
<video src="../demo.mp4" controls></video>
-->
![mtgcat single card demo](../demo-single-card.gif)
![mtgcat multiple card demo](../demo-multiple-cards.gif)

## Contents

- [Install](#install)
- [Quick start](#quick-start)
- [Subcommands](#subcommands)
- [Main options](#main-options)
- [Preview: watching the camera while mtgcat runs](#watching-the-camera-while-mtgcat-runs-preview)
- [Focus](#focus-the-c920-starts-out-blurry-for-close-cards)
- [How it decides](#how-it-decides)
- [How models are used](#how-models-are-used)
- [Picture matching, set, link, price](#picture-matching---method-image)
- [Output formats](#output-formats---format)
- [Unique cards](#unique-cards---unique-off-by-default)
- [Several cards at once](#several-cards-at-once---max-card-count-k)
- [Saved scan images](#saved-scan-images)
- [Card data, images and files on disk](#data-files)
- [License](#license)

## Install

```sh
git clone git@github.com:omdxca/omdx-mtgcat.git && cd omdx-mtgcat
make deps            # build and runtime dependencies (sudo apt-get; rustup and cargo-deb only if missing)
make build-release   # target/release/mtgcat
make install         # builds the .deb and installs it with sudo apt install -y ./target/debian/mtgcat_<version>-1_amd64.deb
# make install-local # ~/.local/bin/mtgcat, man page and docs, no sudo (PREFIX=... to change)
```

- **`make deps`** installs `build-essential`, `pkg-config`, `cmake`, `clang`, `libclang-dev` (to build),
  `tesseract-ocr`, `tesseract-ocr-eng` (to read titles), `curl`, `jq`, `gzip` (for the image fetch scripts),
  `dpkg-dev` and `gh` (packaging and releases), plus the optional viewers `mpv` and `vlc`. The apt list is
  the `DEPS_APT` variable; `DEPS_VIEWERS=` skips the viewers. Besides `make install` and `make uninstall-deb`,
  it is the only target that uses sudo.
- **`make install`** builds the Debian package and installs it with `sudo apt install -y ./target/debian/mtgcat_<version>-1_amd64.deb`
  (apt resolves the dependencies; the program goes to `/usr/bin/mtgcat`). `make uninstall-deb` removes it (`sudo apt remove mtgcat`).
  **`make install-local`** installs to `~/.local` without sudo (`make uninstall` removes that). A `~/.local/bin/mtgcat` from
  `make install-local` comes before `/usr/bin/mtgcat` on the PATH and shadows the Debian package: remove it with
  `make uninstall` when switching to the package.
- **Debian package:** `make deb` writes `target/debian/mtgcat_<version>-1_amd64.deb` (cargo-deb, or a
  dpkg-deb fallback). Install it with `sudo apt install ./target/debian/mtgcat_<version>-1_amd64.deb`.
  It depends on `tesseract-ocr` and `tesseract-ocr-eng`.
- **`make release`** publishes a GitHub release `v<version>` with the .deb (see [Build / install / package](#build--install--package)).

Then get the card names once: `mtgcat data update` (see [Data files](#data-files)).

## Quick start

```sh
make build-release                 # target/release/mtgcat
./target/release/mtgcat data update   # one-time: Scryfall card names -> ~/.local/share/mtgcat
./target/release/mtgcat            # watch the camera, print each card as it is recognized
```

Stdout gets one line per card and is flushed per line. Status messages go to stderr.

```sh
mtgcat --once --timeout 30                 # print the first card, then exit (exit 5 on timeout)
mtgcat | tee -a cards.txt                  # stream: show cards one after another
mtgcat --json -o cards.json                # one JSON array; later runs add to the file's array
mtgcat --format jsonl -o cards.jsonl       # one JSON object per line (what --json was before v0.0.7)
mtgcat --format csv -o cards.csv           # also yaml, html (see "Output formats")
mtgcat --max-card-count 9 --method both    # up to 9 cards in view, e.g. a binder page
mtgcat --confirm                           # ask before each card: Enter accepts, r re-reads
mtgcat --input photos/                     # recognize saved images (each file = one card)
mtgcat --input frames/ --sequence          # treat files as consecutive camera frames
mtgcat match "Lightnmg Bo1t"               # debug the name matcher
mtgcat devices                             # list cameras
```

## Subcommands

| Command | What it does |
|---|---|
| `mtgcat [OPTIONS]` / `mtgcat run [OPTIONS]` | Watch the camera (or `--input`) and print card names (default) |
| `mtgcat data update [--force] [--include-tokens]` | Download or refresh the card-name list from Scryfall (`oracle_cards`) |
| `mtgcat data status` | Where the name list is, how old it is, whether card links are stored |
| `mtgcat match TEXT` | Show the best name matches for a piece of text (debug the matcher) |
| `mtgcat index build [--bulk unique_artwork\|default_cards]` | Build the picture index for `--method image` from the downloaded Scryfall small images |
| `mtgcat index info` | Where the picture index is, its size and when it was built |
| `mtgcat index query IMAGE...` | Best candidates in the picture index for image files |
| `mtgcat index eval` | Accuracy and timing of picture matching on the recorded frames in `samples/` |
| `mtgcat price NAME\|ID [--json]` | One price lookup on Scryfall without the camera (name: spread; card id: that printing) |
| `mtgcat devices` | List capture-capable V4L2 cameras |
| `mtgcat camera [-d DEV] [--focus auto\|N] [--exposure auto\|N]` | List the camera's controls; with options set them and leave them set |
| `mtgcat mpv [OPTIONS] [-- MPV OPTIONS]` | Show the preview in mpv (in kitty, or a window) and leave the terminal clean |
| `mtgcat vlc [OPTIONS] [-- VLC OPTIONS]` | Show the preview in VLC (`--cvlc` for cvlc) |

## Main options

| Option | Meaning |
|---|---|
| `--method text\|image\|both` | Recognise by title (default), by picture, or picture first and title when the picture is not conclusive |
| `--set` | Also print the set code and collector number of the matched printing (picture matches) |
| `--link` | Also print the card's Scryfall page |
| `--price` | Also look up and print the price (printing price, or the spread over all printings) |
| `--format txt\|json\|jsonl\|yaml\|html\|csv` | Output format, default `txt` (`--json` = `--format json`, one array) |
| `-o, --output FILE` | Also write the output to FILE (txt, json, jsonl, yaml, csv add to it; html is rewritten) |
| `--unique` | Print each card only the first time it is seen ([details](#unique-cards---unique-off-by-default)) |
| `--max-card-count K` | How many cards can be in view at one time, K >= 1 (default 1 = single-card mode; K >= 2 finds and follows up to K cards) ([details](#several-cards-at-once---max-card-count-k)) |
| `--include-price-preview` | Show each recognized card's USD price on the preview (prints no prices; `--price` does) |
| `--no-count-preview` | Hide the `Unique: N` count (top-right of the preview): distinct cards printed so far this run |
| `--no-save-scans` / `--save-scans DIR` | Do not save a JPEG of each printed card (saved by default) / save them in DIR ([details](#saved-scan-images)) |
| `--focus auto\|sweep\|N` | Lens focus (default `sweep`; see [Focus](#focus-the-c920-starts-out-blurry-for-close-cards)) |
| `--preview [ADDR]` | Serve an MJPEG preview of the camera (default `127.0.0.1:8090`) |
| `--input FILE\|DIR [--sequence]` | Read image files instead of the camera |
| `--once`, `--timeout SECS` | Stop after the first printed card; give up after SECS (exit 5) |
| `--reader auto\|tesseract\|vlm` | Title readers (see [How models are used](#how-models-are-used)) |
| `-d, --device PATH` | Camera (default: first `/dev/v4l/by-id/*-video-index0`, else `/dev/video0`) |
| `-v`, `-q` | More logging on stderr; only errors on stderr |

All options and thresholds: `mtgcat --help` and `man mtgcat`.

## Watching the camera while mtgcat runs (preview)

Only one program can read `/dev/video0`. If mpv has the camera, mtgcat can't open it (it says so and suggests this). So let mtgcat own the camera and serve what it sees:

```sh
# terminal 1: recognize cards and serve the preview (default 127.0.0.1:8090)
mtgcat --preview | tee -a cards.txt

# terminal 2, in kitty: watch it, with the detected card outline, title box, guess and last printed name
mpv --profile=low-latency --demuxer-lavf-format=mpjpeg --vo=kitty --vo-kitty-use-shm=yes http://127.0.0.1:8090/
```

`--vo-kitty-use-shm=yes` makes mpv hand frames to kitty through shared memory (much less terminal traffic; local kitty only; drop it over ssh). Add `--vo-kitty-cols=100 --vo-kitty-rows=30` to size the picture. The stream also opens in VLC, `ffplay http://127.0.0.1:8090/` or a browser (`http://127.0.0.1:8090/view`); `/snapshot.jpg` returns a single frame with the overlay, `/raw.jpg` the camera frame as captured (full size, no overlay; handy for collecting test frames).

Outline colours: grey = no card (text only), orange = card found but the picture is blurry/glared/dark so it is not reading, yellow = reading, green = last read was confident. The cyan box is the title strip being read. Top-left text: state, current leading guess with its vote count, last printed name.

`--include-price-preview` adds the card's USD price to the preview (a line `price: Fog: $0.25`, or
under each card's label with `--max-card-count` 2 or more): the printing's price when `--set` knows it exactly, else
the range over all printings (`$0.25-$14.99`). It looks the price up on Scryfall (cached for a day) even
for `--unique` repeats, so the overlay always shows the card in view, but it prints nothing; `--price`
prints prices. Without `--preview` (or `mtgcat mpv|vlc`) it does nothing.

**Set on the labels (v0.0.11).** With picture matching on (`--method image` or `--method both`), the
preview adds the set and collector number after each card name, in the same forms as the text output:
Since v0.0.17 the tag uses Scryfall's advanced-search syntax: `Strix Serenade (s:mh3 cn:"71")` when the
printing is known exactly, `(s:mh3 cn:"71"?)` when the best printing is only a guess, and `(?)` when picture
matching found no printing for that name (before v0.0.17: `(mh3 #71)`, `(mh3 #71?)`). The collector number
is always quoted, because unquoted `cn:38c` is read as the number 38 and also matches 38a, 38b and 38d on
Scryfall, and `cn:NPH-1` or `cn:213★` match nothing, while `cn:"..."` finds exactly that print.
This works whether or not
`--set` is given (`--set` only adds the set to the printed output). With `--method text` no set is known,
so no tag is shown. With `--max-card-count` 2 or more each card's label above it shows it.

**Scryfall search in the status panel (v0.0.15, v0.0.17).** The status panel in the bottom-left corner shows,
on its own line directly under the `printed:` line (or under the `guess:` line while nothing is printed yet),
the full Scryfall search for that printing, with no prefix, ready to copy: `!"Hymn to Tourach" s:fem cn:"38c"`.
For a guessed printing, ` ?` is added after the query (`!"Strix Serenade" s:mh3 cn:"71" ?`); the query text
itself is unchanged. When picture matching found no printing the line is `?`. With `--method text` there
is no such line. With `--max-card-count` 2 or more the panel's `printed:` line is the last card printed, and
its query goes under it. The query is never cut with `...`: if it is wider than the panel it wraps onto a
second line, broken after a space (the space stays at the end of the first line), and the panel grows for it.

**Long names (v0.0.11).** When a label would run past the right edge of the preview (or, with several
cards, into the next card's label to the right), the card name is cut with `...` so the set and the price
stay fully visible: `price: Asmoranomardicadaistinacul...: $12.34 (foil $20.00)`. With several cards the
letters are made smaller first. The preview is 960 px wide by default and the overlay letters are 16 px
wide there, so about 58 characters fit on a line.

**Unique count.** The preview shows `Unique: N` in the top-right corner: the number of distinct cards
printed so far by this run of mtgcat (a session is one run). It is always shown, in single-card and
single-card and multi-card mode and whether or not `--unique` is on; `--no-count-preview` hides it. It uses the
same key as `--unique` (the card name; with `--set`, the printing when the picture match knows it
exactly). A correction moves the count from the wrong name to the right one instead of counting both,
unless the wrong name was also printed by another card of this run. Cards that `--unique` loads from an
existing `-o` file, and does not print, are not counted.

Options: `--preview [ADDR]` (use `0.0.0.0:8090` to share on the LAN; there is no password, so mtgcat warns), `--preview-fps N` (default 10), `--preview-width PX` (default 960). With nobody connected the preview costs nothing; with a viewer it uses roughly 20% of one core in its own thread, and a slow viewer only drops its own frames. While cards are being recognized the recognition runs at a lower CPU priority (since v0.0.8), so the picture search and tesseract do not stall the stream, and the overlay is steady: an outline or card mark stays 0.9 s after the last detection, a new colour must last 0.4 s, and outlines glide instead of jumping.

### One command: `mtgcat mpv` and `mtgcat vlc`

```sh
mtgcat mpv                      # in kitty: preview in the terminal with kitty graphics; elsewhere: an mpv window
mtgcat mpv --vo window          # force a normal mpv window (gpu)
mtgcat mpv --focus 30 -o cards.txt          # reader options go to the preview reader it starts
mtgcat mpv -- --vo-kitty-cols=100 --vo-kitty-rows=30   # after -- : options for mpv itself
mtgcat vlc                      # VLC window on the same stream
mtgcat vlc --cvlc               # cvlc instead of vlc
```

Both check the preview address (default `127.0.0.1:8090`, change it with `--preview ADDR`; put `--preview` before the `--`). If an mtgcat preview is already serving there, the player just attaches to it (and reader options are ignored, with a note). If nothing is serving, mtgcat starts a preview reader in the background (`mtgcat --preview ADDR ...`), waits until it answers (`--wait SECS`, default 20), opens the player, and stops that reader when the player exits (SIGINT, so the camera's focus/exposure settings are put back). If something that is not an mtgcat preview uses the port, it says so.

- **mpv in kitty** (`--vo kitty`, or `--vo auto` inside kitty, detected by `$KITTY_WINDOW_ID` or `TERM=*kitty*`): runs `mpv --profile=low-latency --demuxer-lavf-format=mpjpeg --no-audio --vo=kitty --vo-kitty-use-shm=yes --vo-kitty-alt-screen=yes --really-quiet URL` (shared memory is dropped over ssh). Before mpv starts, mtgcat saves the terminal settings; after mpv exits (q, Ctrl-C, or mpv crashing) it deletes leftover kitty images, leaves the alternate screen, turns off mouse reporting, shows the cursor, restores the saved terminal settings, waits 0.2 s and discards pending input, which removes the stray characters kitty sends back as replies to mpv's queries. Press q in mpv to quit.
- **Card names:** when mpv draws in this terminal, names and reader messages from a reader started by `mtgcat mpv` are held back and printed after mpv exits, so they don't overwrite the picture. Otherwise they are printed live on stdout. `--names live|after` overrides this. For live names while watching in kitty, add `-o cards.txt` and run `tail -f cards.txt` in another terminal. If you attached to a preview started elsewhere, names go wherever that mtgcat prints them.
- **VLC** runs `vlc --network-caching=100 --live-caching=100 --no-one-instance URL`; VLC picks its MJPEG demuxer for the stream by itself. If `vlc` (or `cvlc`) is not installed, mtgcat says so and does not install it.

## Focus (the C920 starts out blurry for close cards)

On this camera, starting a video stream leaves autofocus off and the lens at its far end (`focus_absolute` 0), and even with continuous autofocus switched on it never settled on a card lying 25-30 cm away: title sharpness stayed around 2-12, below the 20 gate, so nothing was read. mtgcat therefore sets the focus itself, straight through V4L2 (no `v4l2-ctl` needed):

```sh
mtgcat                      # --focus sweep (default): autofocus off, search for the sharpest lens position
mtgcat --focus auto         # leave the camera's continuous autofocus on
mtgcat --focus 30           # autofocus off, focus_absolute 30 (range 0-250, steps of 5)
mtgcat --exposure 300       # optional: manual exposure (units of 100 us); default: automatic
mtgcat camera               # list every camera control with range and current value
mtgcat camera --focus 30    # set and leave (also --focus auto, --exposure auto|N)
```

`sweep` steps the lens from the near end (250) down in steps of 25, waits 0.45 s after each move, takes 3 sharpness readings of the card's title strip and keeps the median, stops early once sharpness has fallen away after a peak, refines in single steps around the peak, moves there and locks. About 10 s, with no reading meanwhile. It searches again when a new card session starts and the locked position is no longer sharp, or when sharpness collapses for a while.

The position it locks on a card is remembered in `~/.local/state/mtgcat/focus.tsv` (one line per camera; `--focus-memory FILE|none`). The next start goes straight there and reads immediately; a fine-tune of `--focus-tune` (10) either side runs while reading continues, and the full search only happens if nothing near the remembered position reaches `--focus-min-sharpness` (20). The preview overlay shows the focus position, the phase and the current sharpness.

On exit (also Ctrl-C and SIGTERM) mtgcat puts focus and exposure back to what they were before it opened the camera. The camera itself resets autofocus when the next program starts a stream, so other programs still start unfocused; `mtgcat camera --focus 30` is a quick way to fix the focus for a session.

## How it decides

1. Find the card's outer edge. Closed contours and Hough lines (on brightness and two colour-difference
   channels, so a green border on brown cardboard still has an edge) give rectangles. A rectangle may be
   the card, or its art box, text box or inner frame; each of those is extended outward to the card
   outline its position implies (old and modern frame layouts). Outlines are scored by edge support
   (a lone straight edge that stops at the corners), by whether the art and text box lines sit where a
   card has them, by size, and against keystone shapes; the best few are snapped onto nearby edges.
   Weak outlines are rejected, so a busy desk with no card shows nothing. Next frames track the outline
   (cheap) with a full search every 8th frame. The quad is then flattened to 630x880.
   `tests/detect-regression.tsv` lists real frames with hand-marked outer corners.
   **Low-contrast cards (v0.0.10).** A black border on a dark mat or a white border on white paper
   leaves almost no edge (on a live frame of Infest against a dark shelf the outline had 4% edge
   support, the top side none). Where the normal search found no card, a fallback searches a
   contrast-equalized copy of the frame (CLAHE, 8x8 tiles) whose edges bring those borders back; a
   fallback outline must lie inside the frame and have the art and text box lines where a card has
   them (stricter than the normal search), so wood grain, binder pockets and empty paper stay empty.
   Following a card also retries on that copy when its normal edges fade. Only the detector sees the
   equalized copy: OCR, picture matching and the preview get the frame as captured.
   Cards standing in a row lean back and look shorter than 63:88 with a narrower top; an outline may
   be up to 10% shorter (20% in the fallback) and keystoned, if it is not cut by the frame edge.
   Borderless and showcase cards without the usual art and text box (e.g. dark full-art lands) can
   still be missed on a dark mat. Tips: a light, matte background for black-bordered cards and a mid or
   dark one for white-bordered cards, even light without lamp glare on the border, and the whole card
   inside the frame.
2. Quality gate on the title strip: sharpness (variance of the Laplacian), glare, brightness and contrast.
   Frames that fail are never sent to tesseract (`--min-sharpness`, `--max-glare`).
3. Read the title with `tesseract`. Four crops run in parallel for the upright and upside-down card:
   - the title line for a quad on the outer border, and the same a little lower
   - the title region for a quad on the inner frame, upscaled 3x in block mode (old-frame titles)
   - the top band in block mode
   With `--flip auto`, mirrored versions are tried only when nothing was confident.
4. Match each line against the card names, ignoring accents and punctuation and tolerating OCR typos.
   Letters OCR mixes up in title fonts (the old stylised E read as G or Q, c/e/t) cost half an edit,
   so "GssencOFilcer" still finds Essence Filter. A read is **confident** when OCR confidence >=
   `--min-ocr-conf`, match score >= `--min-score` and a lead of at least `--min-margin` over the best
   *different* card; or, for garbled stylised titles, score >= `--loose-score` (0.72) with a lead of
   `--loose-margin` (0.15) and at least 8 letters.
5. Optional vision model: if `--endpoint` (default `http://127.0.0.1:8081/v1`) answers, it gets a warm-up
   request at start, and a frame without an exact tesseract read sends the title strip (shrunk to
   `--vlm-width`, 448 px) to the model in the background while tesseract keeps reading. One request at a
   time, back to back until a name is printed, then at most every `--vlm-interval` s. Its answer is
   matched strictly and must pass the same rule. It reads softer images than tesseract
   (`--vlm-min-sharpness`).
6. Voting per physical card: a name is printed after `--votes` confident reads, or sooner after
   `--fast-votes` (2) *strong* reads (an exact real card name with a lead of `--fast-margin`, from either
   reader) when no other name was read for this card. If a different name
   later leads by `--correction-margin` votes, a correction is printed: `New (corrected, was: Old)`,
   or `"event":"corrected"` in JSON.
7. A new card starts a new vote. That happens when the card leaves the frame for `--absent` seconds,
   or when the art's perceptual hash changes by more than `--swap-bits` for 3 frames that agree with
   each other. Agreement is required so one glitchy frame doesn't count. This catches quick swaps with
   no empty frame in between. A swap is never reported as a correction.

## Picture matching (`--method image`)

Instead of reading the title, mtgcat can recognise the card by its picture: the flattened card is
compared against a local index of Scryfall's small card images (146x204). It is fast (about 20 ms per
look against ~54,000 images; a name prints after two agreeing looks, so roughly 0.25 s after a steady
card is found, estimated from recorded sequences) and doesn't care about stylised or dark titles. The text method stays the default.

One-time setup (about 600 MB of images, 620 MB of index):

```sh
scripts/fetch-scryfall-images.sh        # one image per artwork -> ~/.local/share/mtgcat/images/
mtgcat index build                      # ~100 s on 16 threads -> ~/.local/share/mtgcat/art/
mtgcat index info                       # where it is, size, when built
```

Then:

```sh
mtgcat --method image                   # recognise by picture
mtgcat --method image --set             # "Strix Serenade (mh3 #71)"
mtgcat --method image --set --link     # "Strix Serenade (mh3 #71) https://scryfall.com/card/mh3/71/strix-serenade"
mtgcat --method both                    # picture first, title read when the picture is not conclusive
mtgcat index query photo.jpg            # show the best candidates for an image
mtgcat index eval --root .              # accuracy and timing over samples/ (see tests/art-queries.tsv)
mtgcat mpv --method image --set         # viewer + reader: reader options pass through as usual
```

How it decides:

1. **Shortlist.** Quick fingerprints of the art (256-bit perceptual and difference hashes, a colour
   histogram and a standardised 8x8 Lab thumbnail) are compared with all ~54,000 indexed images; the
   closest 50 (`--shortlist`) go on. About 15 ms.
2. **Re-rank.** Keypoints (FAST corners with BRIEF descriptors) of the camera card are matched against
   the stored keypoints of each shortlisted image, and RANSAC counts the matches that agree on one
   near-identity transform (inliers). About 5 ms. The index stores the keypoints, so no JPEG is decoded
   while matching.
3. **Accept** when the best image has at least `--min-inliers` (30) inliers and at least
   `--inlier-ratio` (2) times the inliers of the best image of a *different* card. Upright and
   upside-down are tried, mirrored too with `--flip auto`. Accepted matches go through the same voting,
   corrections and swap detection as title reads; one with twice the inliers needed and three times the
   runner-up counts as strong (prints after `--fast-votes`).

`--method both` matches the picture first and reads the title (tesseract, vision model) only when the
picture is not conclusive. After the picture printed a name it reads the title once more; if the title
names a different card, stderr says `picture and title disagree`, and `--json` adds an
`{"event":"disagree","image":...,"text":...}` line. Printed names are not changed by that check.

Accuracy on recorded and synthetic frames (`mtgcat index eval`, 54,115 images, 0 wrong cards accepted
anywhere, 0 accepts on no-card crops): real camera frames 100% right and accepted, also with 3% corner
jitter and 3 to 5 degree rotation; with synthetic glare 96 to 98% right and 85 to 92% accepted (the rest
are reported as not confident, never as a wrong card); synthetic photos 95 to 100% right; heavy blur
(blur4) is the weak spot. Real camera tests so far cover only two cards (Essence Filter, Strix Serenade).

### Set and collector number (`--set`, off by default)

With `--set`, a picture match also gives the printing it matched: text output becomes
`Strix Serenade (mh3 #71)` and JSON gains `set` (Scryfall set code, lowercase), `collector_number`,
`set_exact`, `set_confidence` and, when ambiguous, `set_candidates`. Without `--set` the output is the
same as before. Title reads (`--method text`) never give a set; with `--method both` a title read gets
the picture's set when the picture named the same card.

The default index has one image per *artwork* (`unique_artwork`), and the same art is often reprinted
in several sets, so the set can only be as precise as the images:

| `set_confidence` | meaning | text output |
|---|---|---|
| `exact` | no other printing has this artwork, or the index told the printings apart | `Name (mh3 #71)` |
| `ambiguous` | other printings with the same art could be it; all in `set_candidates`, best first | `Name (mh3 #71 or: sld #5, ...)` |
| `unknown` | the index doesn't know about other printings | `Name (mh3 #71?)` |

To know which printings share an artwork, mtgcat needs Scryfall's `default_cards` bulk file (every
printing). Two ways:

- `scripts/fetch-scryfall-images-all-prints.sh` (same as `fetch-scryfall-images.sh -b default_cards`) downloads every printing's image (about twice
  the images), then `mtgcat index build --bulk default_cards` indexes all of them. Prints that share art
  but differ in frame or border are not told apart by the picture match (inlier counts do not separate
  them reliably); since 0.0.18 all of them are candidates (`ambiguous`), those with 85% or more of the best
  match's inliers first, and the card itself settles it where it can (below).
- Or keep the `unique_artwork` index: if `~/.local/share/mtgcat/images/default_cards.jsonl` exists when
  you run `mtgcat index build`, the other printings of each artwork are recorded, so answers become
  `exact` or `ambiguous` instead of `unknown`.

`mtgcat index build` uses `unique_artwork` unless you pass `--bulk default_cards`.

#### Settling ambiguous sets from the card itself (v0.0.13)

When several printings share the art (`ambiguous`), mtgcat looks at the card for what tells the
candidates apart, and only ever chooses among `set_candidates`:

- **Collector line** (bottom left: `071/261 R` and `MH3 • EN` on 2015-2022 frames, `R 0071` and
  `MH3 • EN` since 2023; `75/165` at the end of the copyright line on 2003-2014 frames; nothing before
  8th Edition). Read with tesseract from the card at its full size in the frame, matched against each
  candidate's printed code and number (The List shows the original set's, promos `pmh3 #71p` show
  `MH3 071`; O/0, I/1, S/5, B/8, Z/2 confusions allowed). A partial read (only the number, only the
  code) still rules candidates out. Only tried when the card is at least **700 px tall in the frame**:
  below that the 1.5 mm line is a few blurred pixels and tesseract reads nothing (`MTGCAT_COLLECTOR_MIN_PX`
  overrides it, for testing).
- **Printing marks.** For each pair of candidates whose Scryfall images differ in a few small places
  (a promo-pack planeswalker stamp, a prerelease date stamp, a white instead of black border, a set
  symbol), the card is compared with both there; the one that fits at least 2.2 times worse is ruled out.
  Pairs that differ all over (different scans) or in a mark smaller than about 20 pixels of the 146x204
  image (The List's corner icon) say nothing. Groups of more than 8 candidates are skipped.

Since 0.0.18 the collector line is read from the card image padded by 8% past the detected outline, with a
taller band over the bottom left as a second try (a number only with its set size, `004/249`; a set code
before `EN`), and a lone number is ignored when another candidate's differs in one digit only. `-vv` with
`--debug-dir` saves the image it read (`NNNNN-settle-card.png`); `MTGCAT_DEBUG_COLLECTOR=1` logs the OCR text.

A printing is chosen only when every other candidate is ruled out; a read that contradicts every
candidate changes nothing (better ambiguous than wrong). Then `set_confidence` is `exact`, `set_exact`
true, `set`/`collector_number` (and the `--link` page and `--price`) are that printing's, the new field
`set_resolved_by` says how (`collector_line` or `printing_marks`) and `set_candidates` still lists the
printings it was chosen from. Text output is `Name (mh3 #71)` as for any exact set. `--no-settle-set`
turns it off.

It runs only for accepted picture matches with an ambiguous set, on the reading thread (not the
preview's), at most 3 tries per card and candidate group (a choice, once made, stays for that card).
Cost per try: about 30 ms (p90 56 ms) for the marks, about 210 ms when the collector line is read.
`-v` logs each check (`set check ... -> ...`); the run summary counts them.

Measured (`scratch`-built eval, 815 printings from 287 groups of Ryan's ambiguous results, rendered
from Scryfall large images with camera-like blur, colour, noise, JPEG and outline errors; same
printings and scans as the index images, so the numbers are optimistic):

| card height in frame (blur sigma) | ambiguous before | settled after | wrong | of which collector line |
|---|---|---|---|---|
| 540-680 px (1.4-2.2), the C920 at the usual distance | 710 | 53 (7.5%) | 0 | 0 |
| 700-850 px (0.9-1.4) | 729 | 159 (21.8%) | 0 | 86 |
| 850-1000 px (0.6-1.1) | 718 | 210 (29.2%) | 0 | 143 |

Since 0.0.18 (all same-art printings are candidates, so more cards count as ambiguous; same eval):
540-680 px 34 of 815 settled (the cases the old numbers settled by dropping candidates are now
ambiguous), 700-850 px 142 (17.4%), 850-1000 px 226 (27.7%), 1000-1080 px 221 (27.1%), 0 wrong in all.
Lowering the 700 px gate to 450 settled 36 of the 540-680 px set but 2 wrongly, so it stays at 700.

On 108 of Ryan's saved scans (540-680 px), 31 ambiguous sets gave 1 settled (Deafening Silence, the
white-bordered mb2 printing over eld). Most remaining ambiguity is between printings that look the
same at this resolution (reprints with the same frame, The List).

### Scryfall search and page of the printing (`scryfall`, `scryfall_url`, v0.0.17)

When a card record has set info (`--set`, picture matches only), every output format also gets:

- `scryfall`: a ready-to-paste Scryfall search for that printing, `!"Hymn to Tourach" s:fem cn:"38c"`:
  the exact card name in double quotes (`!`), the set (`s:`) and the collector number (`cn:`, always
  quoted). A double quote inside a name is backslash-escaped. For a guessed printing
  (`set_confidence` ambiguous or unknown) it still names the best guess.
- `scryfall_url`: the printing's page, `https://scryfall.com/card/{set}/{collector_number}`, URL-encoded
  (for example `https://scryfall.com/card/9ed/213%E2%98%85`); Scryfall redirects it to the page with the
  name slug.

In txt they are tab-indented lines under the card, like the price line; json, jsonl and yaml get the two
fields right after the set fields; csv gets two columns after `scryfall_uri`; in html the set cell links
to `scryfall_url` and shows the search as its hover title.

`--link` is separate: it adds `scryfall_uri`, the printing's page with the name slug
(`https://scryfall.com/card/mh3/71/strix-serenade`) for a picture match, or the card's own page for a title
read. `scryfall_url` is the same page without the slug and appears only with set info, so the two do not
replace each other.

### Scryfall link (`--link`, off by default, v0.0.3)

`--link` appends the card's Scryfall page to each name and adds `scryfall_uri` to JSON:

```
$ mtgcat --method image --set --link
Strix Serenade (mh3 #71) https://scryfall.com/card/mh3/71/strix-serenade
$ mtgcat --link
Strix Serenade https://scryfall.com/card/mh3/71/strix-serenade   (the card's own page, from the names data)
```

- After a **picture match** the link is that printing's page, `https://scryfall.com/card/{set}/{number}/{slug}`,
  built from the set code and collector number stored in the picture index (no lookup, no rebuild).
  It follows the matched image even when `--set` says the printing is only a guess (`?` or `or:`): it is
  always the right card, perhaps another printing of it.
- For a **title read** (and a `both` read where the picture did not name the card) it is the card's own page,
  Scryfall's `scryfall_uri` for the Oracle card (the default printing). `mtgcat data update` stores it with
  each name from v0.0.3 on; names data fetched by an older version has none, so `mtgcat data update`
  refetches once (`mtgcat data status` says whether links are stored). Until then the link is Scryfall's
  exact-name search, `https://scryfall.com/search?q=!"Name"`, which redirects to the card page.
- Scryfall's `?utm_source=api` is removed. No network is used.
- `mtgcat mpv` and `mtgcat vlc` pass `--link` to their reader.

### Price (`--price`, off by default, v0.0.4)

`--price` looks the card up on the Scryfall API and prints its price on its own line, after the name:

```
$ mtgcat --method image --set --price
Strix Serenade (mh3 #71)
	$2.03 (foil $3.03)
$ mtgcat --price
Strix Serenade
	$1.85–$4.77 across 4 prints (3 priced, foil $2.66–$13.16)
```

- **Which price.** A printing known exactly (a picture match whose `set_confidence` is `exact`, with `--set`
  on) gets that printing's price (`GET /cards/{id}`: `usd`, `usd_foil`, `usd_etched`). Everything else, i.e.
  no `--set`, an ambiguous or unknown set, or a title read, gets the **spread over all printings**
  (`GET /cards/search?q=!"NAME"&unique=prints`, every page): the lowest and highest USD price, nulls
  ignored, and the number of printings. When some printings have no USD price, `(N priced)` says how many
  count. Foil and etched ranges follow in the brackets. EUR and MTGO tix are in the JSON only.
- **The name comes first.** The lookup runs in the background; the price line is printed when the answer
  arrives (usually well under a second) and is indented with a tab so it reads as part of the card above.
  If another card was printed in between, the line names its card (`\tFog: $0.10`). At the end of a run
  (end of `--input`, `--once`, Ctrl-C) mtgcat waits briefly for prices still on their way.
- **Structured output (changed in v0.0.8).** The price is part of its card's item, not a second item with
  the same `name` (that made `.[]|.name` list every card twice): in json, jsonl and yaml a `price`
  object on the `card` item, in csv the price columns of the card's row, in html the price cell. The
  card is written (in order) when its price has arrived, failed, or after 20 s; at the end of a run at
  once. A price that comes later is written alone as `event: price` with the card's name under `card`.
  Before v0.0.8 it was a separate `{"event":"price",...}` item (`session`, `name`, `oracle_id`). The
  `price` object: `scope` is `print` or `all_prints`. A print has `set`,
  `collector_number`, `usd`, `usd_foil`, `usd_etched`, `eur`, `eur_foil`, `tix` (absent when Scryfall has
  none). The spread has `usd_min`/`usd_max` (and `usd_foil_*`, `usd_etched_*`, `eur_*`, `eur_foil_*`,
  `tix_*`), `print_count`, `priced_count` and a `prices` array with every printing's set, collector number,
  id and prices.
- **Scryfall's rules.** `User-Agent: mtgcat/<version>`, `Accept: application/json`, at least 100 ms
  between requests (one limiter for the whole process). Answers are cached for 24 h in
  `~/.cache/mtgcat/prices/` (`XDG_CACHE_HOME` is honoured; `--price-cache DIR|none`).
- **Offline.** A warning on stderr (`mtgcat: no price for X: cannot reach Scryfall ...`, then quiet for

- **Local price snapshots (v0.0.12).** `scripts/fetch-scryfall-prices.sh` downloads all prices at once
  (Scryfall bulk data `default_cards`) and saves `prices.jsonl` and `meta.json` in
  `~/.local/share/mtgcat/prices/YYYY-MM-DD/` (local date; `XDG_DATA_HOME` is honoured). `--price`,
  `--include-price-preview` and `mtgcat price` use the newest snapshot first: a known printing by its
  Scryfall id, otherwise every printing with that exact name, with the same text and JSON as the API
  path. The JSON `price` object says where it came from: `"price_source": "snapshot"` with
  `"snapshot_date": "2026-12-09"`, or `"price_source": "api"`. A card that is not in the snapshot is
  looked up on the API (and its 24 h cache) as before. `--price-source auto|local|api` (default
  `auto`): `local` uses only the snapshot (exit status 6 in `mtgcat price` when the card or the
  snapshot is missing), `api` only the API. The snapshot is read once, on the first price lookup
  (about 0.13 s, about 60 MB of memory for 120k printings). The snapshot has the printings in
  `default_cards` (English, plus printings that exist only in another language); Scryfall's search can
  list a few more, so the per-printing list can differ slightly from the API's. Re-run the script to
  refresh prices; the same day replaces that day's folder.
  30 s) and no price line; names are unaffected.
- `mtgcat price "Strix Serenade"` (or a Scryfall card id) does one lookup without the camera, `--json` for
  the event; useful to check what `--price` will show.
- `mtgcat mpv` and `mtgcat vlc` pass `--price` to their reader.

## Output formats (`--format`)

`--format txt|json|jsonl|yaml|html|csv` (default `txt`; `--json` is the same as `--format json`). The format
applies to stdout and to `-o FILE`, and to every event: cards, corrections, prices (`--price`), and the
picture/title `disagree` and `timeout` events (txt reports those on stderr only). `--set`, `--link` and
`--price` add their fields in every format. `mtgcat mpv` and `mtgcat vlc` pass `--format` to their reader.

```
$ mtgcat --method image --set --link --price --format yaml
- event: card
  name: Strix Serenade
  oracle_id: "7ca3aa03-e62d-464a-9111-e754abe17f76"
  score: 0.835
  ...
  set: mh3
  collector_number: "71"
  set_confidence: unknown
  scryfall_uri: "https://scryfall.com/card/mh3/71/strix-serenade"
  ...
  price:                      # v0.0.8: inside the card's item, so `.[]|.name` lists the card once
    scope: all_prints
    print_count: 4
    priced_count: 3
    usd_min: 1.85
    usd_max: 4.77
    prices:
    - set: pmh3
      collector_number: "71p"
      usd: 1.85
    ...
  ts: 1796857167.744
```

- **json** (changed in v0.0.7): one JSON array holding every event of the run. On stdout `[` is written
  at start, the events follow separated by `,` and a newline, and `]` closes the array when the run ends
  cleanly (end of `--input`, `--once`, `--timeout`, Ctrl-C or `kill`). An `-o` file is a valid array after
  every event, also if mtgcat is killed with SIGKILL: each event is written over the closing `]`, which
  is written again after it. Later runs add their events to the same array. An existing `-o` file must be
  a JSON array (or empty); anything else, such as JSON lines from before v0.0.7, is refused with an error
  and left untouched: use `--format jsonl` for it, or a new file. For a consumer that reads line by line,
  use `jsonl` (on stdout an array item is completed by the separator that follows it).
- **jsonl**: one compact object per line, each flushed as it happens (what `json` was before v0.0.7).
- **yaml** (changed in v0.0.7): one list; every event is one `- event: ...` item, nested values (the
  `prices` list) indented under it. There are no `---` documents, so appending more items keeps the file
  one valid list (`yq '.[]'`, `python -c 'yaml.safe_load'`). An `-o` file in the old form (`---` before
  each event) is converted to a list first, with a warning; the old file is kept as `FILE.bak`.
  Strings that YAML could misread (`"71"`, `yes`, anything with punctuation) are double-quoted.
- **csv**: a header row, then one row per event, always the same 35 columns, 37 with `--max-card-count` 2 or more
  (`track` and `bbox` after `session`) (RFC 4180 quoting; fields that do not apply are empty). Appending
  to a file keeps that file's header; a file without the `track`/`bbox` columns gets them in `detail`. `time` is ISO 8601 UTC, `ts` the same instant as Unix seconds; set
  candidates are joined with `|`; anything without a column of its own (`disagree`, `timeout`) goes to
  `detail` as `key=value`. The per-printing `prices` list is JSON/YAML only. With `-o FILE` the header is
  written once: appending to a csv that already has content adds rows only.

```
time,event,session,name,previous,set,collector_number,set_confidence,...,usd_min,usd_max,...,ts,detail
2026-12-09T20:56:13.481Z,card,1,Strix Serenade,,mh3,71,unknown,,https://scryfall.com/card/mh3/71/strix-serenade,image,...
```

- **html**: output streams, so the page is written in three parts: the header (head, style, table
  head) as soon as mtgcat starts, one `<tr>` per event as it happens (the card name links to its Scryfall
  page when there is a link; the price is in the card's row), and the closing tags when the run ends cleanly:
  end of `--input`, `--once`, `--timeout`, Ctrl-C or `kill` (SIGINT/SIGTERM). After SIGKILL or a crash
  the page is left open, which browsers still display. `-o page.html` rewrites the file each run (an
  appended second page would not be valid HTML), and the file gets the same page as stdout.

```
$ mtgcat --format html -o cards.html      # Ctrl-C closes the page
<tr class="card"><td>2026-12-09T20:56:13.673Z</td><td>card</td><td><a href="https://scryfall.com/card/mh3/71/strix-serenade">Strix Serenade</a></td><td>mh3?</td><td>71</td><td></td><td>image</td><td>0.835</td></tr>
```

Camera pixel format: `--pixel-format auto|mjpg|yuyv`. Before v0.0.5 `--format` was this option;
`--format mjpg|yuyv|auto` still works (with a note on stderr) so old command lines do not break.

## Unique cards (`--unique`, off by default)

`--unique` prints each card only the first time it is seen. Holding the same card up again, or swapping
back to a card shown earlier, prints nothing:

```
$ mtgcat --unique            # recorded sequence: Counterspell, Llanowar Elves, Shivan Dragon, Counterspell
Counterspell
Llanowar Elves
Shivan Dragon
```

- **What counts as the same card.** Without `--set`, the card name. With `--set`, the printing
  (name, set code, collector number) when the picture match knows it exactly (`set_confidence` `exact`),
  so two different printings of one card both print. When the set is ambiguous or unknown, or the name
  came from a title read (which has no set), the name alone is used. A name-only sighting covers every
  printing of that card: it is a repeat if the name was seen under any printing, and once it is recorded
  every later sighting of that name is a repeat.
- **Corrections.** If the name printed for a card is later corrected, the correction is printed even when
  the corrected-to card was already seen, so the record of what is on the table stays right. The
  corrected-to card counts as seen. The wrong name is forgotten when only that one card session printed
  it in this run (not when it came from the `-o` file), so it prints if it really shows up later. If the
  session's first name was itself a suppressed repeat, a correction is printed only when the corrected-to
  card is new.
- **Prices.** A suppressed repeat gets no price lookup and no price line (this saves Scryfall requests).
- **Across runs.** With `-o FILE` in txt, json, jsonl, yaml or csv, the cards already in the file are
  loaded at start, so a list built over several runs stays unique. json files can be the array of v0.0.7
  or JSON lines from older versions (also a cut-off array is read item by item); yaml files a list or the
  older `---` documents. Lines that cannot be parsed are skipped with a
  warning on stderr. Every card line in the file counts, also a name that a later correction replaced.
  An html `-o` file is rewritten each run, so it is not loaded. `--unique-reset` does not load the file;
  otherwise start fresh with a new file.
- `-v` notes each suppressed repeat on stderr: `mtgcat: --unique: Counterspell already seen (session 4), not printed`.
  With `--once`, a suppressed repeat does not end the run.
- `mtgcat mpv` and `mtgcat vlc` pass `--unique` and `--unique-reset` to their reader.
- With `--max-card-count` 2 or more each card in view has its own session, so a correction on one card never
  affects another.

## Several cards at once (`--max-card-count K`)

By default (`--max-card-count 1`) mtgcat follows the one most card-like outline in the frame. `--max-card-count K`
with K >= 2 finds up to K cards in view (two side by side, a row, a 3x3 binder page) and follows each one on its own:

```
$ mtgcat --max-card-count 9 --method both --format jsonl
mtgcat: card #1 in view (session 1)
mtgcat: card #2 in view (session 2)
{"event":"card","name":"Counterspell",...,"session":1,"track":1,"bbox":[423,207,933,912],...}
{"event":"card","name":"Shivan Dragon",...,"session":2,"track":2,"bbox":[1026,232,1472,864],...}
mtgcat: card #2 swapped for a new one (session 3)
{"event":"card","name":"Wrath of God",...,"session":3,"track":2,"bbox":[1008,222,1473,867],...}
```

- **Finding the cards.** A full search of the frame for card outlines (0.4-0.7 s at 1080p) runs when
  no card is being followed, then once a second and soon after a card is lost; in between, the cards
  already found are followed (about 50 ms a frame). Overlapping outlines are reduced to one card (an art
  box or a pocket inside a card is not a second card), and an outline holding two or more cards (a 2x2
  block has a card's shape too) is not a card. Cards may be as small as 1.5% of the frame (a 3x3 page
  fills about 8% per card). At most K cards are kept per frame, best-scoring first.
- **Each card on its own.** Every card has a number while it stays in view (`#1`, `#2`, ... on the
  preview, `track` in json/yaml/csv), its own session, votes, corrections and swap detection, exactly as
  a single card. A card that is not found for `--absent` seconds is gone; one swapped for another in the
  same place gets a new session. Events carry `track` and `bbox` (x0, y0, x1, y1 in frame pixels);
  txt prints only the names.
- **Reading.** Title reads are the slow part, so one card is read per frame: cards without a name first,
  the one read longest ago first; a card that has a name is read again every 2 seconds for corrections.
  Each card therefore takes longer than when it is alone. `--method both` is much better here: the
  picture match does not need the title to be large (on a 3x3 page titles are about 15 px high).
  Vision-model answers go to the card they were asked for.
- **Preview.** Each card gets its outline in its state's colour and a label above it: its number and
  name (green), or its leading guess with votes; with `--include-price-preview` its price on a second
  line. The status panel in the bottom-left corner says how many cards are in view and how many have a name.
- **Still images** (`--input` without `--sequence`): every card in each image is read; with
  `--sequence` the files are frames as above.
- `--unique`, `--price`, `--set`, `--link`, `--once` (stops after the first printed card) and
  `mtgcat mpv|vlc` (pass the flags through) work as with one card.

Measured on synthetic scenes (`scripts/multicard.py`: 2 cards in pockets, one white-bordered; 2 cards
with one cut off by the frame edge; 3 and 4 scattered cards; a 3x3 binder page; an empty page and an
empty desk): every card is found and nothing in the empty scenes. Named with `--method both`: 21 of 22
(not the card a quarter off the frame edge); with title reads only: 15 of 22 (not the small titles on
the 3x3 page), none wrong.

## How models are used

mtgcat uses no cloud AI service. The only network services it talks to are Scryfall's, for data:
the bulk card list (`mtgcat data update`), the card images (the fetch scripts) and prices (`--price`).

| Part | What it is | When it runs |
|---|---|---|
| **tesseract** (OCR) | The `tesseract` command line program with the English data, run on the title-strip crops | Every title read (`--method text`, and `both` when the picture is not conclusive or for the cross-check). The main reader |
| **Vision model** (optional) | A local vision-language model, `qwen2.5-vl-3b-instruct`, served by `models serve` on an OpenAI-compatible endpoint (default `http://127.0.0.1:8081/v1`) | A fallback for titles tesseract does not read exactly; also `--reader vlm` to use only it |
| **Picture matching** (`--method image`) | No neural model: perceptual and difference hashes, a colour histogram and a small thumbnail for a shortlist, then FAST/BRIEF keypoints with RANSAC against the stored keypoints of Scryfall images | `--method image`, and first in `--method both` |

**The vision model as a fallback.** With `--reader auto` (default) mtgcat checks at start whether
`--endpoint` answers (`GET /models`). If it does, stderr says `vision model on (...)` and a small warm-up
request is sent (live camera only). After each tesseract pass, unless tesseract already had a *strong* read
(an exact card name with a clear lead), the title strip of the orientation tesseract liked best is sent to
the model in the background: a taller strip covering the top of the card (the top 20%, most of the width),
shrunk to `--vlm-width` (448 px) and sent as a JPEG with the prompt "reply with the card name printed in
its title bar ... If no title bar with a name is clearly visible, reply NONE". One request at a time, back
to back until a name is printed for the card, then at most every `--vlm-interval` (2 s), where it can still
help with corrections. Its answer goes through the same name matcher (strictly: no OCR-style leniency) and
the same confidence rule and voting as tesseract's. `--reader tesseract` never uses it; `--method image`
never uses it.

**If the model server is down:** with `--reader auto`, mtgcat carries on with tesseract only (with `-v`:
`vision fallback off (... not reachable)`). With `--reader vlm` it stops with an error telling you to start
the server. If a request fails while running, stderr says `vision model failed: ...` and that read is dropped.

```sh
D=/run/media/ryanw/data/models/qwen2.5-vl-3b-instruct
models serve qwen2.5-vl-3b-instruct --port 8081 \
  --args "-m $D/Qwen2.5-VL-3B-Instruct-Q4_K_M.gguf --mmproj $D/mmproj-Qwen2.5-VL-3B-Instruct-Q8_0.gguf -c 4096 -ngl 99"
mtgcat                     # "vision model on" appears on stderr
models stop qwen2.5-vl-3b-instruct
```

`-ngl 99` puts all layers on the Radeon 780M (Vulkan build): about 1 s per title read, against 3 to 4 s
with the `-ngl 2` that `models` picked when another model held the GPU. (`models serve qwen2.5-vl-3b-instruct`
alone picks the `-combined.gguf` file, which this llama.cpp build can't load, hence `-m`.)

Options: `--endpoint URL`, `--model NAME`, `--vlm-width PX`, `--vlm-interval SECS`, `--vlm-min-sharpness`.

## Saved scan images

mtgcat saves a JPEG of each printed card, so scans can be revisited later. This is on by default;
`--no-save-scans` turns it off, `--save-scans DIR` picks the folder.

- **Folder.** By default one folder per run: `$XDG_DATA_HOME/mtgcat/scans/<run start>/`, normally
  `~/.local/share/mtgcat/scans/YYYY-MM-DD_HHMMSS/` (local time). It is created with the first saved image.
  With `--save-scans DIR` the images go into DIR; a later run using the same DIR continues the numbering
  after the highest number there, so earlier images are not overwritten.
- **Image.** The perspective-corrected card, upright, as a JPEG (quality 90), at the size the card has in
  the frame (never upscaled past the 630x880 working image). It comes from the frame the naming read used
  (the frame sent to the vision model when its late answer named the card), else the sharpest frame of the
  card's session. A card named by OCR only still gets the best image of its outline. With `--input`, the
  input frames are the source.
- **File names:** `<seq>-<track or session>-<name>[-<set>-<collector number>].jpg`, e.g.
  `001-1-lightning-bolt-msc-806.jpg`. `seq` counts the saved images of the run from 1 (3 digits); the
  middle number is the card's `track` with `--max-card-count` 2 or more, its `session` otherwise; the set
  and collector number are added when the event has them (`--set`).
- **Corrections.** A correction is saved as its own new file under the corrected name; earlier files stay,
  so the `image` path of an earlier event stays valid.
- **`--unique`:** only cards actually printed are saved.
- **Output.** Each card or corrected event gets an `image` field with the absolute path of its file: in
  json, jsonl and yaml, as an `image` column in csv (before `ts`), and in html as a small thumbnail linked
  to the file. txt prints nothing about it by default; with `-v` a tab-indented line `image: PATH` follows
  the name. The field is left out when no image was saved.
- **Speed.** The recognition loop only keeps a reference to the frame; perspective correction, JPEG
  encoding and writing run on a background thread (queue of 16). If the queue is full, the image is
  dropped with a warning and the event has no `image`. On exit the queued images are written first.
  `mtgcat mpv` and `mtgcat vlc` pass the flags to the reader.

```yaml
- event: card
  name: Lightning Bolt
  ...
  set: msc
  collector_number: "806"
  image: "/home/ryanw/.local/share/mtgcat/scans/2026-12-09_214018/001-1-lightning-bolt-msc-806.jpg"
  ts: 1796866265.908
```

## Data files

Nothing from Scryfall is shipped in the repo or the package; everything is downloaded or built on the machine.

| Path | What | Made by |
|---|---|---|
| `~/.local/share/mtgcat/names-v1.jsonl`, `meta.json` | Card names (and, since v0.0.3, each card's Scryfall page) for title reads and `--link` | `mtgcat data update` |
| `~/.local/share/mtgcat/images/<bulk>/small/` | Scryfall small images (146x204), `<bulk>` = `unique_artwork` or `default_cards` | `scripts/fetch-scryfall-images*.sh` |
| `~/.local/share/mtgcat/images/<bulk>/large/` | Large images (672x936) | `scripts/fetch-scryfall-images-large.sh` |
| `~/.local/share/mtgcat/images/<bulk>-small.tsv`, `<bulk>.jsonl` | Image manifest and the bulk card list saved by the fetch script | fetch scripts |
| `~/.local/share/mtgcat/art/art-v1.*` | Picture index (hashes, thumbnails, keypoints, card list) | `mtgcat index build` |
| `~/.cache/mtgcat/prices/` | `--price` answers, kept 24 h | `--price`, `mtgcat price` |
| `~/.local/share/mtgcat/prices/YYYY-MM-DD/prices.jsonl`, `meta.json` | Price snapshot: every printing's prices (Scryfall bulk `default_cards`), one folder per download day; mtgcat uses the newest | `scripts/fetch-scryfall-prices.sh` |
| `~/.local/state/mtgcat/focus.tsv` | Remembered focus per camera | `--focus sweep` |

`XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME` are honoured. `mtgcat data update` reads Scryfall's
bulk-data listing (with a User-Agent and Accept header) and streams the `oracle_cards` JSONL into
`names-v1.jsonl`: English cards, without tokens, art cards and emblems. It refetches at most once a day
unless you pass `--force`.

### Image download scripts

```sh
scripts/fetch-scryfall-images.sh                 # small images, one per artwork (unique_artwork)
scripts/fetch-scryfall-images-large.sh           # same, large size (672x936)
scripts/fetch-scryfall-images-all-prints.sh      # small images for every English printing (default_cards)
```

All three are the same script with different defaults (`-b` bulk type, `-s` size). Options: `-b BULK`
(`unique_artwork`, `default_cards`, `all_cards`), `-s SIZE` (`small`, `normal`, `large`, `art_crop`, `png`),
`-o DIR`, `-j N` parallel downloads (default 8), `-n N` (first N images, for a test). They use Scryfall's
bulk data instead of per-card API calls; images come from `cards.scryfall.io`. Safe to stop and re-run:
files already on disk are skipped. They need `curl`, `jq`, `xargs` and `gzip`.

Other scripts: `scripts/mp4-to-gif.sh INPUT.mp4 [OUTPUT.gif]` turns a screen recording into a gif
for the README demo (two ffmpeg passes with a palette from the video; `-w` width, `-f` fps, `-s`/`-t`
start and duration, `-S` speed; `-h` for all options; needs `ffmpeg`).

## Build / install / package

| Target | What it does |
|---|---|
| `make deps` | Install build and runtime dependencies (sudo apt-get; rustup and cargo-deb only if missing) |
| `make build` / `make build-release` | Debug / optimized build (`target/release/mtgcat`) |
| `make test` | `cargo test` |
| `make install` | Build the Debian package and install it (`sudo apt install -y ./target/debian/mtgcat_<version>-1_amd64.deb`) |
| `make uninstall-deb` | Remove the Debian package (`sudo apt remove mtgcat`) |
| `make install-local` / `make uninstall` | Install to `~/.local` (`PREFIX=`, `DESTDIR=` for staging), no sudo / remove it |
| `make deb` | Debian package `target/debian/mtgcat_<version>-1_amd64.deb` |
| `make release` | Publish a GitHub release `v<version>` with the .deb: checks a clean tree and that the tag is not on origin, runs the tests, builds the .deb, creates the annotated tag, pushes it, and runs `gh release create` with this version's CHANGELOG section (or `--generate-notes`). `DRY_RUN=1` prints the steps only |
| `make publish` | GitHub release for the latest local tag (`git describe --tags`; `TAG=vX.Y.Z` picks one): builds the .deb and the stripped release binary as `mtgcat-linux-<arch>` into `target/release-assets/<TAG>/`, writes `SHA256SUMS` (and `SHA256SUMS.asc` if a GPG secret key is available; `SIGN=0` skips), then `gh release upload <TAG> ... --clobber` if the release exists, else `gh release create <TAG> ... --title <TAG> --notes-file <CHANGELOG section>` (or `--generate-notes`). Never creates or pushes a tag: the tag must be on origin already (`git push origin <TAG>`). Stops if the tag's version differs from `Cargo.toml`, HEAD is not the tag's commit, tracked files are changed, or the tag on origin points elsewhere (`FORCE=1` goes on anyway). `DRY_RUN=1` builds the assets and prints the gh commands only |
| `make clean` | Remove build output |

Neither the package nor the repo contains Scryfall data, images or the picture index.

## Exit codes

0 ok, 1 error, 2 usage, 3 no card data (or no picture index for `--method image|both`), 4 camera
unavailable, 5 `--timeout` reached.

## License

mtgcat is free software licensed under the **GNU Affero General Public License, version 3 only**
(`AGPL-3.0-only`). The full license text is in [LICENSE](../LICENSE).

[NOTICE](../NOTICE) has the copyright notice (Copyright (C) 2026 Ryan Warren) and an additional term
under AGPLv3 section 7(b). It requires all copies and derivative works to keep NOTICE and the
author attribution "Ryan Warren" in the source code and in any "About", credits or legal notices the
program shows. Modified versions must be marked as changed and must not claim to be the original
work by Ryan Warren. NOTICE also notes that if you modify the program and let users interact with it
over a network, section 13 requires you to offer those users the corresponding source.
