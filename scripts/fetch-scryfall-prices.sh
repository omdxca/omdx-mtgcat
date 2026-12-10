#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Download all Scryfall prices (bulk "default_cards": every printing) and save a
# compact, date-stamped price snapshot that mtgcat reads for --price,
# --include-price-preview and `mtgcat price`.
#
# Uses Scryfall's bulk data (one file listing every card) instead of per-card
# API calls. The ~80 MB download is unpacked and reduced on the fly; the raw
# file is not kept unless --keep-raw.
#
# Output: ${XDG_DATA_HOME:-~/.local/share}/mtgcat/prices/YYYY-MM-DD/ (local date)
#   prices.jsonl  one printing per line:
#                 id, oracle_id, name, set, collector_number,
#                 usd, usd_foil, usd_etched, eur, eur_foil, tix (null = no price)
#   meta.json     bulk updated_at, download time, count, ...
#   default-cards.jsonl.gz   only with --keep-raw
# Running it again on the same day replaces that day's folder (written to a
# temporary folder first, then renamed). mtgcat uses the newest dated folder.
#
# Usage: scripts/fetch-scryfall-prices.sh [options]
#   -o DIR       prices dir (default: ${XDG_DATA_HOME:-~/.local/share}/mtgcat/prices)
#   -k, --keep-raw   also keep the downloaded bulk file in the day's folder
#   -h, --help   help
set -euo pipefail

OUT="${XDG_DATA_HOME:-$HOME/.local/share}/mtgcat/prices"
KEEP_RAW=0
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$(dirname "$(readlink -f "$0")")/../Cargo.toml" 2>/dev/null | head -n1)
UA="mtgcat/${VERSION:-dev} (ryanw; price fetch script)"

usage() { sed -n '6,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit "${1:-0}"; }
while [ $# -gt 0 ]; do
  case "$1" in
    -o) OUT=$2; shift 2 ;;
    -o*) OUT=${1#-o}; shift ;;
    -k|--keep-raw) KEEP_RAW=1; shift ;;
    -h|--help) usage 0 ;;
    *) echo "error: unknown option $1" >&2; usage 1 ;;
  esac
done
for t in curl jq gzip; do command -v "$t" >/dev/null || { echo "error: $t not found" >&2; exit 1; }; done

DAY=$(date +%F)
DEST="$OUT/$DAY"
mkdir -p "$OUT"
TMP=$(mktemp -d "$OUT/.tmp-$DAY.XXXXXX")
trap 'rm -rf "$TMP"' EXIT

# 1. Bulk metadata: the default_cards file.
echo "Checking Scryfall bulk data (default_cards)..."
meta=$(curl -fsS -A "$UA" -H 'Accept: application/json' "https://api.scryfall.com/bulk-data")
entry=$(jq -c '.data[] | select(.type == "default_cards")' <<<"$meta")
[ -n "$entry" ] || { echo "error: no default_cards in the bulk-data list" >&2; exit 1; }
# Scryfall now offers gzipped JSONL (jsonl_download_uri); older metadata had a JSON array (download_uri).
url=$(jq -r '.jsonl_download_uri // .download_uri // empty' <<<"$entry")
[ -n "$url" ] || { echo "error: no download link in bulk metadata" >&2; exit 1; }
updated=$(jq -r '.updated_at // empty' <<<"$entry")
echo "Downloading $(jq -r '((.compressed_size // .size // 0)/1048576)|floor' <<<"$entry") MB (updated $updated)..."

# 2. Download; reduce to one compact line per printing.
t0=$(date +%s)
RAW="$TMP/default-cards.dl"
curl -fL -sS --retry 3 --retry-delay 2 -A "$UA" -o "$RAW" "$url"
dl_bytes=$(stat -c %s "$RAW")
JQ='{id, oracle_id, name, set, collector_number, usd: .prices.usd, usd_foil: .prices.usd_foil, usd_etched: .prices.usd_etched, eur: .prices.eur, eur_foil: .prices.eur_foil, tix: .prices.tix}'
case "$url" in
  *.jsonl.gz) gzip -dc "$RAW" | jq -c "$JQ" > "$TMP/prices.jsonl" ;;
  *.jsonl)    jq -c "$JQ" "$RAW" > "$TMP/prices.jsonl" ;;
  *.gz)       gzip -dc "$RAW" | jq -c --stream 'fromstream(1|truncate_stream(inputs))' | jq -c "$JQ" > "$TMP/prices.jsonl" ;;
  *)          jq -c '.[]' "$RAW" | jq -c "$JQ" > "$TMP/prices.jsonl" ;;
esac
count=$(wc -l < "$TMP/prices.jsonl")
[ "$count" -gt 0 ] || { echo "error: no printings extracted" >&2; exit 1; }
if [ "$KEEP_RAW" = 1 ]; then
  case "$url" in *.gz) mv "$RAW" "$TMP/default-cards.jsonl.gz" ;; *) mv "$RAW" "$TMP/default-cards.json" ;; esac
else
  rm -f "$RAW"
fi
chmod 755 "$TMP"

# 3. meta.json. The folder is named by the local date; Scryfall's updated_at is UTC.
downloaded=$(date -Iseconds)
bulk_day=$(TZ=UTC date -d "$updated" +%F 2>/dev/null || echo "")
note=""
if [ -n "$bulk_day" ] && [ "$bulk_day" != "$DAY" ]; then
  note="Scryfall's bulk updated_at is on $bulk_day (UTC); this folder is named by the local date $DAY."
fi
jq -n --arg bulk default_cards --arg updated "$updated" --arg downloaded "$downloaded" --arg day "$DAY" \
  --argjson count "$count" --arg url "$url" --argjson bytes "$dl_bytes" --arg note "$note" '
  {bulk: $bulk, bulk_updated_at: $updated, downloaded_at: $downloaded, folder_date: $day, count: $count,
   download_url: $url, download_bytes: $bytes}
  + (if $note == "" then {} else {note: $note} end)' > "$TMP/meta.json"

# 4. Put the new folder in place (the old one of the same day is swapped out, then removed).
if [ -e "$DEST" ]; then
  OLD="$OUT/.old-$DAY.$$"
  mv "$DEST" "$OLD"
  mv "$TMP" "$DEST"
  rm -rf "$OLD"
else
  mv "$TMP" "$DEST"
fi
trap - EXIT
echo "Saved $count printings to $DEST ($(du -sh "$DEST" | cut -f1), $(( $(date +%s) - t0 )) s)"
[ -n "$note" ] && echo "Note: $note"
exit 0
