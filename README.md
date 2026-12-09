# mtgcat

Hold a Magic: The Gathering card in front of a USB camera and `mtgcat` prints its name.
v0.0.1 prints names only; set detection is planned for v0.0.2.

## Quick start

```sh
make release                       # target/release/mtgcat
./target/release/mtgcat data update   # one-time: Scryfall card names -> ~/.local/share/mtgcat
./target/release/mtgcat            # watch the camera, print each card as it is recognized
```

Stdout gets one line per card and is flushed per line. Status messages go to stderr.

```sh
mtgcat --once --timeout 30                 # print the first card, then exit (exit 5 on timeout)
mtgcat | tee -a cards.txt                  # stream: show cards one after another
mtgcat --json -o cards.jsonl               # NDJSON on stdout, also appended to a file
mtgcat --confirm                           # ask before each card: Enter accepts, r re-reads
mtgcat --input photos/                     # recognize saved images (each file = one card)
mtgcat --input frames/ --sequence          # treat files as consecutive camera frames
mtgcat match "Lightnmg Bo1t"               # debug the name matcher
mtgcat devices                             # list cameras
```

## How it decides

1. Find the card in the frame. Two methods run: closed contours, and Hough lines that form a card-shaped
   (63x88) rectangle. A rectangle with one hidden side can be completed from the card aspect ratio.
   Each candidate is scored by edge support. A card edge stops at its corners; a background line
   keeps going. The quad is then flattened to 630x880.
2. Quality gate on the title strip: sharpness (variance of the Laplacian), glare, brightness and contrast.
   Frames that fail are never sent to tesseract (`--min-sharpness`, `--max-glare`).
3. Read the title with `tesseract`. Three crops run in parallel for the upright and upside-down card:
   - the title line for a quad on the outer border
   - the title line for a quad on the inner frame
   - the top band in block mode
   With `--flip auto`, mirrored versions are tried only when nothing was confident.
4. Match each line against the card names, ignoring accents and punctuation and tolerating OCR typos.
   A read is **confident** only when all three hold: OCR confidence >= `--min-ocr-conf`, match score
   >= `--min-score`, and a lead of at least `--min-margin` over the best *different* card.
5. Optional vision fallback: if `--endpoint` (default `http://127.0.0.1:8081/v1`) answers, a frame with
   no confident tesseract read goes to the vision model, rate limited by `--vlm-interval`. Its answer
   must pass the same rule, matched strictly. The fallback reads softer images than tesseract
   (`--vlm-min-sharpness`).
6. Voting per physical card: a name is printed after `--votes` confident reads. If a different name
   later leads by `--correction-margin` votes, a correction is printed: `New (corrected, was: Old)`,
   or `"event":"corrected"` in JSON.
7. A new card starts a new vote. That happens when the card leaves the frame for `--absent` seconds,
   or when the art's perceptual hash changes by more than `--swap-bits` for 3 frames that agree with
   each other. Agreement is required so one glitchy frame doesn't count. This catches quick swaps with
   no empty frame in between. A swap is never reported as a correction.

## Vision fallback (optional)

```sh
D=/run/media/ryanw/data/models/qwen2.5-vl-3b-instruct
models serve qwen2.5-vl-3b-instruct --port 8081 \
  --args "-m $D/Qwen2.5-VL-3B-Instruct-Q4_K_M.gguf --mmproj $D/mmproj-Qwen2.5-VL-3B-Instruct-Q8_0.gguf -c 4096"
mtgcat                     # "vision fallback on" appears on stderr
models stop qwen2.5-vl-3b-instruct
```

(`models serve qwen2.5-vl-3b-instruct` alone picks the `-combined.gguf` file, which this llama.cpp build
can't load.)

## Card data

`mtgcat data update` reads the Scryfall bulk-data listing, which needs a User-Agent and Accept header.
It then streams the `oracle_cards` JSONL into `~/.local/share/mtgcat/names-v1.jsonl`, using English
cards and skipping tokens, art cards and emblems. It refetches at most once a day unless you pass
`--force`. The data is not shipped in the package.

## Build / install / package

`make build | test | release | install | uninstall | deb | clean`. `make install` installs to `~/.local`
by default. `make deb` writes `target/debian/mtgcat_0.0.1-1_amd64.deb`, which depends on
`tesseract-ocr` and `tesseract-ocr-eng`.
The Makefile never runs sudo or changes the system.

## Exit codes

0 ok, 1 error, 2 usage, 3 no card data, 4 camera unavailable, 5 `--timeout` reached.
