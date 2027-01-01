#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Build compact catalog/price assets for the Android APK from Scryfall bulk data.

Downloads default_cards (JSONL gzip) unless --input is given, keeps only the
fields the scanner needs, and writes gzipped TSV plus meta.json.

Usage:
  android/scripts/build-catalog-assets.py [--input FILE] [--out DIR]
"""
from __future__ import annotations

import argparse
import gzip
import json
import os
import sys
import urllib.request
from datetime import date, datetime, timezone

UA = "mtgcat-android/0.1.0 (personal card scanner; ryanw@buzz)"
SKIP_LAYOUTS = {"art_series", "emblem", "vanguard", "planar", "scheme", "double_faced_token"}
TOKEN_LAYOUTS = {"token", "double_faced_token"}
BULK_URL = "https://api.scryfall.com/bulk-data"


def keep(card: dict) -> bool:
    lang = card.get("lang") or "en"
    if lang and lang != "en":
        return False
    layout = card.get("layout") or ""
    if layout in TOKEN_LAYOUTS:
        return False
    return layout not in SKIP_LAYOUTS


def tsv_escape(s: str) -> str:
    return s.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n").replace("\r", "")


def money(prices: dict | None, key: str) -> str:
    if not prices:
        return ""
    v = prices.get(key)
    if v is None or v == "":
        return ""
    return str(v)


def fetch_bulk_meta() -> tuple[str, str]:
    req = urllib.request.Request(BULK_URL, headers={"User-Agent": UA, "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        data = json.load(r)
    for item in data.get("data", []):
        if item.get("type") == "default_cards":
            url = item.get("jsonl_download_uri") or item.get("download_uri")
            if not url:
                raise SystemExit("Scryfall bulk listing has no default_cards download")
            return url, item.get("updated_at") or ""
    raise SystemExit("no default_cards in Scryfall bulk listing")


def open_jsonl(path: str):
    if path.endswith(".gz"):
        return gzip.open(path, "rt", encoding="utf-8")
    return open(path, "rt", encoding="utf-8")


def shorten_uri(uri: str) -> str:
    if not uri:
        return ""
    uri = uri.split("#", 1)[0]
    if "?" in uri:
        base, q = uri.split("?", 1)
        keep_q = [p for p in q.split("&") if p and not p.lower().startswith("utm_")]
        uri = base if not keep_q else base + "?" + "&".join(keep_q)
    prefix = "https://scryfall.com/"
    return uri[len(prefix) :] if uri.startswith(prefix) else uri


def build(src: str, out_dir: str, updated_at: str) -> None:
    os.makedirs(out_dir, exist_ok=True)
    names: dict[str, tuple[str, str, str]] = {}
    prints_path = os.path.join(out_dir, "prints.tsz")
    names_path = os.path.join(out_dir, "names.tsz")
    n_prints = 0
    with open_jsonl(src) as fh, gzip.open(prints_path, "wt", encoding="utf-8", compresslevel=9) as out:
        for line in fh:
            line = line.strip().rstrip(",")
            if not line or line in ("[", "]"):
                continue
            card = json.loads(line)
            if not keep(card):
                continue
            name = card.get("name") or ""
            cid = card.get("id") or ""
            if not name or not cid:
                continue
            prices = card.get("prices") or {}
            finishes = ",".join(card.get("finishes") or [])
            row = [
                cid,
                name,
                card.get("set") or "",
                card.get("collector_number") or "",
                card.get("oracle_id") or "",
                finishes,
                money(prices, "usd"),
                money(prices, "usd_foil"),
                money(prices, "usd_etched"),
                money(prices, "eur"),
                money(prices, "eur_foil"),
                money(prices, "tix"),
            ]
            out.write("\t".join(tsv_escape(x) for x in row) + "\n")
            n_prints += 1
            if name not in names:
                faces = []
                cf = card.get("card_faces") or []
                if len(cf) > 1:
                    faces = [f.get("name") or "" for f in cf if f.get("name")]
                names[name] = (
                    card.get("oracle_id") or "",
                    "|".join(faces),
                    shorten_uri(card.get("scryfall_uri") or ""),
                )
    with gzip.open(names_path, "wt", encoding="utf-8", compresslevel=9) as out:
        for name in sorted(names):
            oid, faces, uri = names[name]
            out.write("\t".join(tsv_escape(x) for x in (name, oid, faces, uri)) + "\n")
    meta = {
        "schema": 1,
        "source": "scryfall-default_cards",
        "source_updated_at": updated_at,
        "built_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "snapshot_date": date.today().isoformat(),
        "count": len(names),
        "print_count": n_prints,
        "names_asset": "catalog/names.tsz",
        "prints_asset": "catalog/prints.tsz",
    }
    with open(os.path.join(out_dir, "meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=2)
        f.write("\n")
    print(f"wrote {len(names)} names, {n_prints} printings -> {out_dir}")


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--input", help="local default_cards JSONL or .jsonl.gz")
    p.add_argument(
        "--out",
        default=os.path.join(os.path.dirname(__file__), "..", "app", "src", "main", "assets", "catalog"),
    )
    args = p.parse_args()
    updated = ""
    src = args.input
    tmp = None
    if not src:
        url, updated = fetch_bulk_meta()
        tmp = os.path.join("/tmp", "mtgcat-default-cards.jsonl.gz")
        print(f"downloading {url}", file=sys.stderr)
        req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "application/json"})
        with urllib.request.urlopen(req, timeout=300) as r, open(tmp, "wb") as f:
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                f.write(chunk)
        src = tmp
    build(src, os.path.abspath(args.out), updated)


if __name__ == "__main__":
    main()
