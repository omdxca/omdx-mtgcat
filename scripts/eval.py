#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

"""Score mtgcat --json output against an expected.tsv (file<TAB>name)."""
import json, sys
exp_path, out_path = sys.argv[1], sys.argv[2]
exp = {}
for l in open(exp_path):
    p = l.rstrip('\n').split('\t')
    exp[p[0]] = p[1]
got = {}
for l in open(out_path):
    j = json.loads(l)
    if j.get('event') in ('card', 'corrected'):
        got[j['source']] = j['name']
ok = sum(1 for f, n in exp.items() if got.get(f) == n)
wrong = [(f, got[f]) for f in exp if f in got and got[f] != exp[f]]
missing = [f for f in exp if f not in got]
print(f"correct {ok}/{len(exp)}  wrong {len(wrong)} {wrong}  no-answer {len(missing)} {missing}")
