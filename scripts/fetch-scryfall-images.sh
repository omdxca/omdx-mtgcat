#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Download Scryfall card images for mtgcat's picture matching.
#
# Uses Scryfall's bulk data (one file listing every card) instead of
# per-card API calls. Image files come from cards.scryfall.io.
# Safe to stop and re-run: files already on disk are skipped.
#
# Usage: scripts/fetch-scryfall-images.sh [options]
#   -b BULK    bulk type: unique_artwork (default, one per artwork),
#              default_cards (every English printing), all_cards
#   -s SIZE    image size: small (default, ~146x204), normal, large, art_crop, png
#   -o DIR     output dir (default: ${XDG_DATA_HOME:-~/.local/share}/mtgcat/images)
#   -j N       parallel downloads (default 8)
#   -n N       only the first N images (for a quick test)
#   -h         help
set -euo pipefail

BULK=unique_artwork
SIZE=small
OUT="${XDG_DATA_HOME:-$HOME/.local/share}/mtgcat/images"
JOBS=8
LIMIT=0
UA="mtgcat/0.0.1 (ryanw; image fetch script)"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit "${1:-0}"; }
while getopts "b:s:o:j:n:h" opt; do
  case "$opt" in
    b) BULK=$OPTARG ;; s) SIZE=$OPTARG ;; o) OUT=$OPTARG ;;
    j) JOBS=$OPTARG ;; n) LIMIT=$OPTARG ;; h) usage 0 ;; *) usage 1 ;;
  esac
done
for t in curl jq xargs gzip; do command -v "$t" >/dev/null || { echo "error: $t not found" >&2; exit 1; }; done

IMGDIR="$OUT/$BULK/$SIZE"
mkdir -p "$IMGDIR"
BULKJSON="$OUT/$BULK.jsonl"   # one card per line
MANIFEST="$OUT/$BULK-$SIZE.tsv"
ext=jpg; [ "$SIZE" = png ] && ext=png

# 1. Bulk file: re-download only when Scryfall has a newer one.
echo "Checking Scryfall bulk data ($BULK)..."
meta=$(curl -fsS -A "$UA" -H 'Accept: application/json' "https://api.scryfall.com/bulk-data/$BULK")
# Scryfall now offers gzipped JSONL (jsonl_download_uri); older metadata had a JSON array (download_uri).
url=$(jq -r '.jsonl_download_uri // .download_uri // empty' <<<"$meta")
[ -n "$url" ] || { echo "error: no download link in bulk metadata" >&2; exit 1; }
updated=$(jq -r .updated_at <<<"$meta")
if [ ! -s "$BULKJSON" ] || [ "$(cat "$BULKJSON.updated" 2>/dev/null)" != "$updated" ]; then
  echo "Downloading bulk file ($(jq -r '((.compressed_size // .size // 0)/1048576)|floor' <<<"$meta") MB, updated $updated)..."
  curl -fL -A "$UA" -o "$BULKJSON.dl" "$url"
  case "$url" in
    *.jsonl.gz) gzip -dc "$BULKJSON.dl" > "$BULKJSON.tmp" ;;
    *.jsonl)    mv "$BULKJSON.dl" "$BULKJSON.tmp" ;;
    *.gz)       gzip -dc "$BULKJSON.dl" | jq -c '.[]' > "$BULKJSON.tmp" ;;
    *)          jq -c '.[]' "$BULKJSON.dl" > "$BULKJSON.tmp" ;;
  esac
  rm -f "$BULKJSON.dl"; mv "$BULKJSON.tmp" "$BULKJSON"; echo "$updated" > "$BULKJSON.updated"
else
  echo "Bulk file is up to date ($updated)."
fi

# 2. Manifest: one row per image (double-faced cards get one row per face).
#    Columns: file  url  id  face  name  set  collector_number
jq -r --arg s "$SIZE" --arg e "$ext" '
  select(.image_status != "missing") |
  . as $c |
  if .image_uris then
    [($c.id + "." + $e), .image_uris[$s], $c.id, "0", $c.name, $c.set, $c.collector_number]
  elif .card_faces then
    (.card_faces | to_entries[] | select(.value.image_uris) |
      [($c.id + "-" + (.key|tostring) + "." + $e), .value.image_uris[$s], $c.id,
       (.key|tostring), .value.name, $c.set, $c.collector_number])
  else empty end
  | select(.[1] != null) | @tsv' "$BULKJSON" > "$MANIFEST"
[ "$LIMIT" -gt 0 ] && { head -n "$LIMIT" "$MANIFEST" > "$MANIFEST.tmp"; mv "$MANIFEST.tmp" "$MANIFEST"; }

total=$(wc -l < "$MANIFEST")
have=$(find "$IMGDIR" -maxdepth 1 -name "*.$ext" | wc -l)
echo "$total images listed, $have already on disk, saving to $IMGDIR"

# 3. Download what's missing, in parallel. Partial files never keep the final name.
export IMGDIR UA
cut -f1,2 "$MANIFEST" | awk -F'\t' -v d="$IMGDIR" '{ if (system("test -s \"" d "/" $1 "\"") != 0) print $1 "\t" $2 }' |
  xargs -d '\n' -P "$JOBS" -I{} bash -c '
    f=${1%%$'"'"'\t'"'"'*}; u=${1#*$'"'"'\t'"'"'}
    if curl -fsS --retry 3 --retry-delay 2 -A "$UA" -o "$IMGDIR/$f.part" "$u"; then
      mv "$IMGDIR/$f.part" "$IMGDIR/$f"
    else
      rm -f "$IMGDIR/$f.part"; echo "failed: $f" >&2
    fi' _ {} &
dl=$!

# Progress every 10 s until done.
while kill -0 "$dl" 2>/dev/null; do
  sleep 10
  n=$(find "$IMGDIR" -maxdepth 1 -name "*.$ext" | wc -l)
  printf '%s  %d / %d images (%s)\n' "$(date +%H:%M:%S)" "$n" "$total" "$(du -sh "$IMGDIR" | cut -f1)"
done
wait "$dl" || true

n=$(find "$IMGDIR" -maxdepth 1 -name "*.$ext" | wc -l)
echo "Done: $n / $total images in $IMGDIR ($(du -sh "$IMGDIR" | cut -f1)). Manifest: $MANIFEST"
[ "$n" -lt "$total" ] && echo "Some downloads failed; run the script again to retry them."
exit 0
