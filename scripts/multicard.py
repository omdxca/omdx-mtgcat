#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Synthetic multi-card scenes for multi-card tests (--max-card-count K>=2).

Composes the Scryfall card images in samples/scryfall/ (see expected.tsv there) onto
1920x1080 backgrounds and writes samples/multi/:

  <scene>.jpg            one frame
  <scene>/NNN.jpg        a frame sequence (--input DIR --sequence)
  expected.tsv           scene, card names left to right / top to bottom, card corners

Scenes: two cards side by side in binder pockets (one with a white border), the left card
cut off by the frame edge (as in a real binder shot), 3 and 4 scattered cards, a 3x3 binder
page, an empty binder page and an empty desk (no cards), and sequences: two cards held still
with jitter, then the right card swapped for another and back.
Deterministic (fixed seed). Needs Pillow and numpy.
"""

import math, os, random, sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "samples", "scryfall")
OUT = os.path.join(ROOT, "samples", "multi")
W, H = 1920, 1080


def names():
    m = {}
    for line in open(os.path.join(SRC, "expected.tsv")):
        f = line.rstrip("\n").split("\t")
        if len(f) >= 2 and f[0].endswith(".jpg"):
            m[f[0]] = f[1]
    return m


def card(file, white=False):
    im = Image.open(os.path.join(SRC, file)).convert("RGB")
    if white:
        # white-bordered printing: the picture inside a white frame, same 63:88 outline
        w, h = im.size
        b = int(w * 0.045)
        inner = im.resize((w - 2 * b, h - 2 * b), Image.LANCZOS)
        im = Image.new("RGB", (w, h), (236, 236, 230))
        im.paste(inner, (b, b))
    return im


def background(kind, rng):
    if kind == "binder":
        bg = Image.new("RGB", (W, H), (28, 30, 44))
    elif kind == "wood":
        a = np.zeros((H, W, 3), np.float32)
        x = np.linspace(0, 40 * math.pi, W)
        grain = (np.sin(x[None, :] + np.linspace(0, 6, H)[:, None] * np.sin(x[None, :] / 7)) + 1) / 2
        a[..., 0] = 120 + 40 * grain
        a[..., 1] = 80 + 25 * grain
        a[..., 2] = 45 + 15 * grain
        bg = Image.fromarray(a.clip(0, 255).astype(np.uint8))
    else:
        bg = Image.new("RGB", (W, H), (150, 150, 140))
    # light from above: brighter at the top
    g = np.linspace(1.15, 0.8, H)[:, None, None]
    a = np.asarray(bg).astype(np.float32) * g
    a += np.random.default_rng(rng.randint(0, 1 << 30)).normal(0, 3, a.shape)
    return Image.fromarray(a.clip(0, 255).astype(np.uint8))


def pockets(img, boxes):
    """Binder pocket outlines (thin light lines) around the given boxes."""
    d = ImageDraw.Draw(img)
    for (x0, y0, x1, y1) in boxes:
        d.rectangle([x0, y0, x1, y1], outline=(70, 74, 92), width=3)


def place(img, cardimg, cx, cy, h, angle):
    """Paste the card centred at (cx, cy), h pixels tall, rotated by angle degrees.
    Returns its 4 corners (TL, TR, BR, BL of the card) in frame pixels."""
    w = h * 63 / 88
    c = cardimg.resize((int(round(w)), int(round(h))), Image.LANCZOS)
    mask = Image.new("L", c.size, 255)
    # rounded corners
    r = int(w * 0.045)
    md = ImageDraw.Draw(mask)
    md.rectangle([0, 0, c.size[0], c.size[1]], fill=0)
    md.rounded_rectangle([0, 0, c.size[0] - 1, c.size[1] - 1], radius=r, fill=255)
    rc = c.rotate(angle, resample=Image.BICUBIC, expand=True)
    rm = mask.rotate(angle, resample=Image.BICUBIC, expand=True)
    img.paste(rc, (int(round(cx - rc.size[0] / 2)), int(round(cy - rc.size[1] / 2))), rm)
    t = math.radians(-angle)
    pts = []
    for (dx, dy) in [(-w / 2, -h / 2), (w / 2, -h / 2), (w / 2, h / 2), (-w / 2, h / 2)]:
        pts.append((cx + dx * math.cos(t) - dy * math.sin(t), cy + dx * math.sin(t) + dy * math.cos(t)))
    return pts


def sheen(img, rng):
    """Pocket plastic: a soft diagonal highlight and slight blur."""
    a = np.asarray(img).astype(np.float32)
    yy, xx = np.mgrid[0:H, 0:W]
    band = np.exp(-(((xx * 0.5 + yy) - rng.uniform(600, 1100)) / 180.0) ** 2) * 22
    a += band[..., None]
    return Image.fromarray(a.clip(0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(0.8))


def main():
    rng = random.Random(7)
    nm = names()
    files = sorted(nm)
    os.makedirs(OUT, exist_ok=True)
    rows = []

    def save(name, img, cards):
        p = os.path.join(OUT, name)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        img.save(p, quality=90)
        rows.append((name, cards))

    # 1. two cards side by side in pockets, one white-bordered
    def side(files2, jitter=(0, 0), angle=(0.6, -0.8), white_left=True):
        img = background("binder", rng)
        hh = 700
        ww = hh * 63 / 88
        boxes = []
        cards = []
        for i, f in enumerate(files2):
            cx = W / 2 + (i - 0.5) * (ww + 60) + jitter[0]
            cy = H / 2 + 20 + jitter[1]
            boxes.append((cx - ww / 2 - 18, cy - hh / 2 - 18, cx + ww / 2 + 18, cy + hh / 2 + 18))
        pockets(img, boxes)
        for i, f in enumerate(files2):
            b = boxes[i]
            cx, cy = (b[0] + b[2]) / 2, (b[1] + b[3]) / 2
            pts = place(img, card(f, white=(white_left and i == 0)), cx, cy, hh, angle[i])
            cards.append((nm[f], pts))
        return sheen(img, rng), cards

    img, cards = side(["03-counterspell.jpg", "06-shivan-dragon.jpg"])
    save("side2.jpg", img, cards)

    # 2. left card cut off by the frame edge (like the binder photo): about a quarter off-frame
    img = background("binder", rng)
    hh = 760
    ww = hh * 63 / 88
    cards = []
    lcx = ww / 2 - ww * 0.22
    rcx = lcx + ww + 70
    pockets(img, [(lcx - ww / 2 - 18, 140, lcx + ww / 2 + 18, 140 + hh + 36), (rcx - ww / 2 - 18, 140, rcx + ww / 2 + 18, 140 + hh + 36)])
    cards.append((nm["04-llanowar-elves.jpg"], place(img, card("04-llanowar-elves.jpg", white=True), lcx, 140 + 18 + hh / 2, hh, 0.4)))
    cards.append((nm["02-lightning-bolt.jpg"], place(img, card("02-lightning-bolt.jpg"), rcx, 140 + 18 + hh / 2, hh, -0.5)))
    save("edge2.jpg", sheen(img, rng), cards)

    # 3. three and four scattered cards on wood
    for n, scene in [(3, "scatter3.jpg"), (4, "scatter4.jpg")]:
        img = background("wood", rng)
        pick = rng.sample(files, n)
        cards = []
        hh = 520 if n == 3 else 470
        for i, f in enumerate(pick):
            cx = W * (i + 0.5) / n + rng.uniform(-25, 25)
            cy = H / 2 + rng.uniform(-80, 80)
            cards.append((nm[f], place(img, card(f), cx, cy, hh, rng.uniform(-8, 8))))
        save(scene, img, cards)

    # 4. 3x3 binder page
    img = background("binder", rng)
    pick = rng.sample(files, 9)
    hh = 330
    ww = hh * 63 / 88
    gap = 26
    x0 = W / 2 - (3 * ww + 2 * gap) / 2
    y0 = H / 2 - (3 * hh + 2 * gap) / 2
    boxes = [(x0 + c * (ww + gap) - 8, y0 + r * (hh + gap) - 8, x0 + c * (ww + gap) + ww + 8, y0 + r * (hh + gap) + hh + 8) for r in range(3) for c in range(3)]
    pockets(img, boxes)
    cards = []
    for i, f in enumerate(pick):
        b = boxes[i]
        cards.append((nm[f], place(img, card(f, white=(i == 4)), (b[0] + b[2]) / 2, (b[1] + b[3]) / 2, hh, rng.uniform(-1.5, 1.5))))
    save("grid9.jpg", sheen(img, rng), cards)

    # 5. no cards: an empty binder page (card-shaped pockets!) and an empty desk
    img = background("binder", rng)
    pockets(img, boxes)
    save("empty-binder.jpg", sheen(img, rng), [])
    save("empty-wood.jpg", background("wood", rng), [])

    # 6. sequences: two cards still (with 2 px jitter), right card swapped for another, then back
    seq = []
    for k in range(8):
        seq.append(["03-counterspell.jpg", "06-shivan-dragon.jpg"])
    for k in range(8):
        seq.append(["03-counterspell.jpg", "18-wrath-of-god.jpg"])
    for k in range(8):
        seq.append(["03-counterspell.jpg", "06-shivan-dragon.jpg"])
    for k, pair in enumerate(seq):
        img, cards = side(pair, jitter=(rng.uniform(-2, 2), rng.uniform(-2, 2)))
        save(f"seq-swap/{k:03d}.jpg", img, cards)

    with open(os.path.join(OUT, "expected.tsv"), "w") as f:
        f.write("# scene\tnames (left to right, top to bottom; | separated)\tcorners (x,y TL TR BR BL per card; | separated)\n")
        for name, cards in rows:
            f.write(name + "\t" + "|".join(c[0] for c in cards) + "\t" + "|".join(" ".join(f"{x:.0f},{y:.0f}" for x, y in c[1]) for c in cards) + "\n")
    print(f"wrote {len(rows)} frames to {OUT}")


if __name__ == "__main__":
    sys.exit(main())
