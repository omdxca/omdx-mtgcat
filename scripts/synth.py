#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Make synthetic camera-like test frames from Scryfall card scans.

For each card: paste it with perspective + rotation onto a 1280x720 cluttered
background, then derive degraded variants. Writes <out>/<variant>/NN-name.jpg and
<out>/<variant>/expected.tsv. Not part of `make`; test data only.
"""
import os, random, sys, math
import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageOps

src, out = sys.argv[1], sys.argv[2]
random.seed(7)
exp = {l.split('\t')[0]: l.split('\t')[1] for l in open(os.path.join(src, 'expected.tsv'))}

def coeffs(dst, srcpts):
    # perspective coefficients mapping output (dst) -> input (src) for PIL
    A, B = [], []
    for (x, y), (u, v) in zip(dst, srcpts):
        A.append([x, y, 1, 0, 0, 0, -u * x, -u * y]); B.append(u)
        A.append([0, 0, 0, x, y, 1, -v * x, -v * y]); B.append(v)
    return np.linalg.solve(np.array(A, float), np.array(B, float)).tolist()

def background(w, h):
    bg = Image.new('RGB', (w, h), tuple(random.randint(90, 200) for _ in range(3)))
    d = ImageDraw.Draw(bg)
    for _ in range(25):
        x, y = random.randint(0, w), random.randint(0, h)
        d.rectangle([x, y, x + random.randint(20, 300), y + random.randint(20, 200)], fill=tuple(random.randint(0, 255) for _ in range(3)))
    return bg.filter(ImageFilter.GaussianBlur(3))

def place(card, w=1280, h=720, upside_down=False):
    bg = background(w, h)
    if upside_down:
        card = card.rotate(180)
    cw, ch = card.size
    H = random.uniform(0.62, 0.8) * h
    W = H * 63 / 88
    cx, cy = random.uniform(W, w - W), h / 2 + random.uniform(-20, 20)
    ang = math.radians(random.uniform(-8, 8))
    pts = []
    for dx, dy in [(-W / 2, -H / 2), (W / 2, -H / 2), (W / 2, H / 2), (-W / 2, H / 2)]:
        jx, jy = random.uniform(-0.04, 0.04) * W, random.uniform(-0.03, 0.03) * H
        x = cx + (dx + jx) * math.cos(ang) - (dy + jy) * math.sin(ang)
        y = cy + (dx + jx) * math.sin(ang) + (dy + jy) * math.cos(ang)
        pts.append((x, y))
    c = coeffs(pts, [(0, 0), (cw, 0), (cw, ch), (0, ch)])
    warped = card.convert('RGBA').transform((w, h), Image.PERSPECTIVE, c, Image.BICUBIC)
    bg.paste(warped, (0, 0), warped)
    return bg, pts

def glare(img, pts):
    # bright blown-out ellipse over the title bar
    (x0, y0), (x1, y1) = pts[0], pts[1]
    g = Image.new('L', img.size, 0)
    d = ImageDraw.Draw(g)
    mx, my = (x0 + x1) / 2, (y0 + y1) / 2 + 25
    d.ellipse([mx - 160, my - 40, mx + 160, my + 40], fill=255)
    g = g.filter(ImageFilter.GaussianBlur(8))
    white = Image.new('RGB', img.size, (255, 255, 255))
    return Image.composite(white, img, g)

variants = {
    'photo': lambda c: place(c)[0],
    'blur1': lambda c: place(c)[0].filter(ImageFilter.GaussianBlur(1.0)),
    'blur2': lambda c: place(c)[0].filter(ImageFilter.GaussianBlur(2.0)),
    'blur4': lambda c: place(c)[0].filter(ImageFilter.GaussianBlur(4.0)),
    'upside': lambda c: place(c, upside_down=True)[0],
    'mirror': lambda c: ImageOps.mirror(place(c)[0]),
    'glare': lambda c: glare(*place(c)),
    'dark': lambda c: Image.eval(place(c)[0], lambda v: int(v * 0.35)),
}
for name, fn in variants.items():
    d = os.path.join(out, name)
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, 'expected.tsv'), 'w') as f:
        for fn_card, cname in sorted(exp.items()):
            img = fn(Image.open(os.path.join(src, fn_card)).convert('RGB'))
            img.save(os.path.join(d, fn_card), quality=90)
            f.write(f'{fn_card}\t{cname}\n')
print('ok')
