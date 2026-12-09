#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Download Scryfall card images at "large" size (672x936) for mtgcat.
#
# Same as fetch-scryfall-images.sh, with -s large as the default. Images go to
# ${XDG_DATA_HOME:-~/.local/share}/mtgcat/images/<bulk>/large, separate from
# the small set, and the card list is shared. Any option the main script takes
# works here too (-b, -o, -j, -n, or -s to override the size). Safe to re-run.
exec "$(dirname "$(readlink -f "$0")")/fetch-scryfall-images.sh" -s large "$@"
