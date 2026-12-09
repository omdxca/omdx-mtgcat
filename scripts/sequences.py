#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Build --sequence test folders (frames 0.25 s apart) from synthetic/scan images."""
import os, shutil, sys
from PIL import Image, ImageDraw, ImageFont
S, out = sys.argv[1], sys.argv[2]   # S = samples dir
def seq(name, frames):
    d = os.path.join(out, name); shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
    for i, f in enumerate(frames):
        shutil.copy(f, os.path.join(d, '%03d.jpg' % i))
syn = os.path.join(S, 'synthetic')
# 1. blurry frames first, then clear: nothing until clear frames, then one print
seq('blur-then-clear', [f'{syn}/blur4/05-serra-angel.jpg'] * 6 + [f'{syn}/photo/05-serra-angel.jpg'] * 4)
# 2. back-to-back swaps, no empty frame between cards
seq('swaps', [f'{syn}/photo/03-counterspell.jpg'] * 5 + [f'{syn}/photo/04-llanowar-elves.jpg'] * 5 +
    [f'{syn}/photo/06-shivan-dragon.jpg'] * 5 + [f'{syn}/photo/03-counterspell.jpg'] * 5)
# 3. correction: a doctored title reads as a different real card on the same art
src = Image.open(os.path.join(S, 'scryfall/02-lightning-bolt.jpg')).convert('RGB')
w, h = src.size
fake = src.copy(); d = ImageDraw.Draw(fake)
bar = src.getpixel((int(w * 0.5), int(h * 0.075)))
d.rectangle([int(w * 0.07), int(h * 0.045), int(w * 0.85), int(h * 0.093)], fill=bar)
font = ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf', int(h * 0.036))
d.text((int(w * 0.085), int(h * 0.05)), 'Lightning Helix', fill=(10, 10, 10), font=font)
fp = os.path.join(out, 'fake-helix.jpg'); fake.save(fp, quality=92)
seq('correction', [fp] * 3 + [os.path.join(S, 'scryfall/02-lightning-bolt.jpg')] * 6)
print('ok')
