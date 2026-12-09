#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Download Scryfall images for every English printing (bulk "default_cards",
# ~110k prints across all sets) instead of one image per artwork.
#
# Same as fetch-scryfall-images.sh, with -b default_cards as the default.
# Images go to ${XDG_DATA_HOME:-~/.local/share}/mtgcat/images/default_cards/<size>
# with the manifest default_cards-<size>.tsv. Any option the main script takes
# works here too (-s large, -o, -j, -n, or -b to override). Safe to re-run.
exec "$(dirname "$(readlink -f "$0")")/fetch-scryfall-images.sh" -b default_cards "$@"
