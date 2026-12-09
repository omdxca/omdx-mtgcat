# Changelog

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
