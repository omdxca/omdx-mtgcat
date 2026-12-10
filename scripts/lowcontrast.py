#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Synthetic low-contrast scenes for the card detector.

Cards whose border blends into the background: black-bordered dark cards on a dark mat with
lamp glare across their tops, and white-bordered or white-framed cards in front of a sheet of
white paper (the paper ends at a dark mat, as on Ryan's desk). Cards either lie flat facing
the camera or stand in a row leaning back (foreshortened and keystoned, as the camera sees
them from above).

  scripts/lowcontrast.py            scenes from the Scryfall images in ~/.local/share/mtgcat
                                    -> samples/lowcontrast/ (not in git) + expected.tsv
  scripts/lowcontrast.py --mock     the same kinds of scenes with drawn mock cards (no Scryfall
                                    images), small, -> tests/fixtures/lowcontrast/ (in git)

expected.tsv: scene, card names, corners (TL TR BR BL per card), category per card
(dark, white-border, white-frame, normal). Deterministic (fixed seed). Needs Pillow and numpy.
"""

import math, os, random, sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATA = os.path.expanduser("~/.local/share/mtgcat/images")
W, H = 1920, 1080

# (name, set, kind): kind = dark (black border, black frame), wb (white border),
# wf (black border, white frame), col (black border, coloured frame)
CARDS = {
    "font": ("Font of Agonies", "rna", "dark"), "duress": ("Duress", "xln", "dark"),
    "nauseam": ("Ad Nauseam", "ala", "dark"), "kagemaro": ("Kagemaro, First to Suffer", "sok", "dark"),
    "doomblade": ("Doom Blade", "m10", "dark"), "murder": ("Murder", "m20", "dark"),
    "grim": ("Grim Bounty", "afr", "dark"), "ritual": ("Dark Ritual", "mmq", "dark"),
    "resurrection": ("Resurrection", "3ed", "wb"), "fear": ("Fear", "5ed", "wb"),
    "wrath": ("Wrath of God", "7ed", "wb"), "duress7": ("Duress", "7ed", "wb"),
    "serra": ("Serra Angel", "4ed", "wb"), "swords": ("Swords to Plowshares", "4ed", "wb"),
    "anthem": ("Glorious Anthem", "8ed", "wb"), "elves": ("Llanowar Elves", "5ed", "wb"),
    "vengeance": ("Take Vengeance", "m19", "wf"), "crowd": ("Crowd of True Believers", "msh", "wf"),
    "disenchant": ("Disenchant", "m20", "wf"), "seal": ("Seal of Cleansing", "ema", "wf"),
    "pacifism": ("Pacifism", "m20", "wf"),
    "geyser": ("Mana Geyser", "5dn", "col"), "ballista": ("Walking Ballista", "aer", "col"),
    "ooze": ("Bloodhall Ooze", "con", "col"), "filter": ("Essence Filter", "ice", "col"),
    "shock": ("Shock", "m20", "col"), "opt": ("Opt", "xln", "col"),
}

MOCK = False


def lookup():
    want = {(n, s): k for k, (n, s, _) in CARDS.items()}
    files = {}
    for line in open(os.path.join(DATA, "default_cards-small.tsv")):
        f = line.rstrip("\n").split("\t")
        if len(f) >= 6 and (f[4], f[5]) in want and want[(f[4], f[5])] not in files:
            files[want[(f[4], f[5])]] = os.path.join(DATA, "default_cards", "small", f[0])
    return files


def mock_card(kind, rng):
    """A drawn card: border, frame, art box, title bar, type line, text box (no real art)."""
    w, h = 315, 440
    border = {"dark": (14, 13, 15), "wb": (234, 232, 224), "wf": (16, 15, 17), "col": (18, 17, 19)}[kind]
    frame = {"dark": (38, 34, 36), "wb": (200, 196, 190), "wf": (222, 222, 214), "col": rng.choice([(170, 60, 40), (50, 90, 160), (60, 120, 70)])}[kind]
    im = Image.new("RGB", (w, h), border)
    d = ImageDraw.Draw(im)
    b = int(w * 0.045)
    d.rectangle([b, b, w - b, h - b], fill=frame)
    # title bar, art, type line, text box (modern proportions)
    tb = (226, 224, 216) if kind in ("wf", "wb") else (60, 56, 58) if kind == "dark" else (220, 214, 200)
    d.rectangle([int(w * .07), int(h * .045), int(w * .93), int(h * .1)], fill=tb)
    art = np.asarray(Image.effect_noise((int(w * .84), int(h * .45)), 60).convert("L")).astype(np.float32)
    base = np.array({"dark": (40, 30, 40), "wb": (150, 140, 120), "wf": (110, 90, 80), "col": (100, 90, 70)}[kind], np.float32)
    a = (base[None, None, :] * (0.5 + art[..., None] / 200)).clip(0, 255).astype(np.uint8)
    im.paste(Image.fromarray(a).filter(ImageFilter.GaussianBlur(3)), (int(w * .08), int(h * .11)))
    d.rectangle([int(w * .07), int(h * .565), int(w * .93), int(h * .615)], fill=tb)
    txt = (232, 230, 222) if kind != "dark" else (205, 200, 196)
    d.rectangle([int(w * .08), int(h * .625), int(w * .92), int(h * .925)], fill=txt)
    for i in range(5):
        y = int(h * (.65 + i * .05))
        d.line([int(w * .12), y, int(w * rng.uniform(.6, .88)), y], fill=(40, 40, 40), width=3)
    return im


def card_img(key, files, rng):
    if MOCK:
        return mock_card(CARDS[key][2], rng)
    return Image.open(files[key]).convert("RGB")


def bg_mat(rng):
    a = np.full((H, W, 3), 50, np.float32) + np.array([0, 0, 2], np.float32)
    low = np.asarray(Image.effect_noise((W // 16, H // 16), 40).convert("L").resize((W, H), Image.BICUBIC)).astype(np.float32)
    a += (low[..., None] - 128) * 0.08
    a += np.random.default_rng(rng.randint(0, 1 << 30)).normal(0, 4, a.shape)
    return a


def bg_paper(rng, mat_from=None):
    """White paper (soft gradient, a few pencil marks); dark mat below `mat_from` if given."""
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    v = 238 - 22 * (np.abs(xx - W * rng.uniform(0.4, 0.6)) / W) - 10 * (yy / H)
    a = np.stack([v, v, v - 4], -1)
    img = Image.fromarray(a.clip(0, 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    for _ in range(14):
        x, y = rng.uniform(100, W - 100), rng.uniform(80, H - 200)
        pts = [(x + i * 6, y + rng.uniform(-6, 6)) for i in range(rng.randint(3, 10))]
        d.line(pts, fill=(205, 205, 200), width=2)
    a = np.asarray(img).astype(np.float32)
    if mat_from is not None:
        m = bg_mat(rng)
        edge = mat_from + 6 * np.sin(xx / 240.0)
        a = np.where((yy > edge)[..., None], m, a)
    a += np.random.default_rng(rng.randint(0, 1 << 30)).normal(0, 3, a.shape)
    return a


def persp_coeffs(dst, src):
    """PIL PERSPECTIVE coefficients mapping output (dst) points to input (src) points."""
    A, B = [], []
    for (x, y), (u, v) in zip(dst, src):
        A.append([x, y, 1, 0, 0, 0, -u * x, -u * y]); B.append(u)
        A.append([0, 0, 0, x, y, 1, -v * x, -v * y]); B.append(v)
    return np.linalg.solve(np.array(A, np.float64), np.array(B, np.float64)).tolist()


def card_quad(cx, bottom, w, squash, keystone, angle):
    """Corners (TL TR BR BL) of a card standing on `bottom` around x = cx: bottom width w,
    height w*88/63*squash, top width w*keystone, rotated by angle degrees about the bottom centre."""
    h = w * 88 / 63 * squash
    pts = [(-w * keystone / 2, -h), (w * keystone / 2, -h), (w / 2, 0), (-w / 2, 0)]
    t = math.radians(angle)
    return [(cx + x * math.cos(t) - y * math.sin(t), bottom + x * math.sin(t) + y * math.cos(t)) for x, y in pts]


def paste(a, cimg, quad, shadow, rng):
    """Warp the card onto float image a at quad (rounded corners); optional soft shadow."""
    cw, ch = cimg.size
    r = int(cw * 0.045)
    mask = Image.new("L", (cw, ch), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, cw - 1, ch - 1], radius=r, fill=255)
    co = persp_coeffs(quad, [(0, 0), (cw, 0), (cw, ch), (0, ch)])
    warped = np.asarray(cimg.transform((W, H), Image.PERSPECTIVE, co, Image.BICUBIC)).astype(np.float32)
    m = np.asarray(mask.transform((W, H), Image.PERSPECTIVE, co, Image.BILINEAR)).astype(np.float32) / 255
    if shadow > 0:
        sm = Image.fromarray((m * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(10))
        s = np.roll(np.asarray(sm).astype(np.float32) / 255, (6, 8), (0, 1))
        a *= (1 - shadow * s * (1 - m))[..., None]
    a[:] = a * (1 - m[..., None]) + warped * m[..., None]


def glare(a, y, rng, amp=None):
    """Lamp glare: a bright, colourless band around row y (clips to white)."""
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    amp = amp if amp is not None else rng.uniform(50, 90)
    g = amp * np.exp(-((yy - y) / rng.uniform(50, 90)) ** 2) * (0.6 + 0.4 * np.exp(-((xx - rng.uniform(0.3, 0.7) * W) / (W * 0.4)) ** 2))
    a += g[..., None]


def finish(a, rng):
    img = Image.fromarray(a.clip(0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(1.0))
    a = np.asarray(img).astype(np.float32) + np.random.default_rng(rng.randint(0, 1 << 30)).normal(0, 2.5, (H, W, 3))
    return Image.fromarray(a.clip(0, 255).astype(np.uint8))


def category(kind, bg):
    if kind == "dark" and bg == "mat":
        return "dark"
    if kind == "wb" and bg.startswith("paper"):
        return "white-border"
    if kind == "wf" and bg.startswith("paper"):
        return "white-frame"
    return "normal"


def main():
    global MOCK
    MOCK = "--mock" in sys.argv
    out = os.path.join(ROOT, "tests", "fixtures", "lowcontrast") if MOCK else os.path.join(ROOT, "samples", "lowcontrast")
    os.makedirs(out, exist_ok=True)
    files = {} if MOCK else lookup()
    rng = random.Random(11)
    rows = []

    def scene(name, bg, keys, pose, glare_y=None):
        nonlocal rows
        if bg == "mat":
            a = bg_mat(rng)
        elif bg == "paper":
            a = bg_paper(rng, mat_from=H * 0.74)
        else:
            a = bg_paper(rng)
        cards = []
        n = len(keys)
        if pose == "row":
            w = min(380, (W - 160) / max(n, 1) - 50)
            gap = (W - n * w) / (n + 1)
            for i, k in enumerate(keys):
                cx = gap + w / 2 + i * (w + gap) + rng.uniform(-10, 10)
                q = card_quad(cx, H * 0.75 + rng.uniform(-8, 8), w, rng.uniform(0.80, 0.92), rng.uniform(0.84, 0.98), rng.uniform(-4, 4))
                cards.append((k, q))
        elif pose == "flat":
            w = 330 if n <= 3 else 300
            for i, k in enumerate(keys):
                cx = W * (i + 0.5) / n + rng.uniform(-20, 20)
                q = card_quad(cx, H / 2 + w * 88 / 63 / 2 + rng.uniform(-40, 40), w, 1.0, 1.0, rng.uniform(-6, 6))
                cards.append((k, q))
        for k, q in cards:
            shadow = rng.choice([0.0, 0.0, 0.08, 0.15]) if bg != "mat" else 0.0
            paste(a, card_img(k, files, rng), q, shadow, rng)
        if glare_y is not None:
            glare(a, glare_y, rng)
        img = finish(a, rng)
        if MOCK:
            # fixtures stay small: 640x360 (the detector works at 640 wide anyway)
            img = img.resize((640, 360), Image.LANCZOS)
            sc = 640 / W
            cards = [(k, [(x * sc, y * sc) for x, y in q]) for k, q in cards]
        img.save(os.path.join(out, name), quality=85 if MOCK else 90)
        rows.append((name, [(CARDS[k][0], q, category(CARDS[k][2], bg)) for k, q in cards]))

    if MOCK:
        scene("dark-row-mat.jpg", "mat", ["font", "duress", "geyser", "nauseam"], "row", glare_y=H * 0.40)
        scene("white-row-paper.jpg", "paper", ["resurrection", "crowd", "vengeance", "fear"], "row", glare_y=H * 0.35)
        scene("white-flat-paper.jpg", "paperfull", ["wrath", "seal", "serra"], "flat")
        scene("empty-paper.jpg", "paper", [], "row", glare_y=H * 0.4)
        scene("empty-mat.jpg", "mat", [], "row", glare_y=H * 0.4)
    else:
        rows_mat = [["font", "duress", "geyser", "nauseam"], ["kagemaro", "doomblade", "ballista", "murder"], ["grim", "ritual", "font", "ooze"]]
        rows_paper = [["resurrection", "crowd", "vengeance", "ballista"], ["fear", "wrath", "disenchant", "seal"], ["serra", "swords", "pacifism", "anthem"]]
        for i, keys in enumerate(rows_mat):
            scene(f"dark-row-mat-{i}.jpg", "mat", keys, "row", glare_y=H * rng.uniform(0.33, 0.45))
            scene(f"dark-flat-mat-{i}.jpg", "mat", keys[:3], "flat", glare_y=H * rng.uniform(0.25, 0.4))
        for i, keys in enumerate(rows_paper):
            scene(f"white-row-paper-{i}.jpg", "paper", keys, "row", glare_y=H * rng.uniform(0.3, 0.4))
            scene(f"white-flat-paper-{i}.jpg", "paperfull", keys[:3], "flat")
        scene("normal-row-paper.jpg", "paper", ["geyser", "ooze", "shock", "opt"], "row")
        scene("normal-flat-mat.jpg", "mat", ["anthem", "elves", "filter"], "flat")
        for i in range(2):
            scene(f"empty-mat-{i}.jpg", "mat", [], "row", glare_y=H * 0.4)
            scene(f"empty-paper-{i}.jpg", "paper", [], "row", glare_y=H * 0.35)
            scene(f"empty-paperfull-{i}.jpg", "paperfull", [], "row")
    with open(os.path.join(out, "expected.tsv"), "w") as f:
        f.write("# scene\tnames\tcorners (x,y TL TR BR BL per card; | separated)\tcategory per card (| separated)\n")
        for name, cards in rows:
            f.write(name + "\t" + "|".join(c[0] for c in cards) + "\t" + "|".join(" ".join(f"{x:.0f},{y:.0f}" for x, y in c[1]) for c in cards) + "\t" + "|".join(c[2] for c in cards) + "\n")
    print(f"wrote {len(rows)} scenes to {out}")


if __name__ == "__main__":
    sys.exit(main())
