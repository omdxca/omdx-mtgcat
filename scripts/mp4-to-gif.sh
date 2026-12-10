#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Convert a video (mp4 or anything ffmpeg reads) into a gif, e.g. for the README demo.
#
# Two ffmpeg passes: the first builds a 256-colour palette from the video itself,
# the second maps the frames onto it (much cleaner than ffmpeg's default palette).
#
# Usage: scripts/mp4-to-gif.sh [options] INPUT.mp4 [OUTPUT.gif]
#   -w, --width PX       output width, height keeps the aspect ratio (default 960)
#   -f, --fps N          frames per second (default 12)
#   -s, --start TIME     start at TIME (seconds or hh:mm:ss, default 0)
#   -t, --duration SECS  only this many seconds (default: whole video)
#   -S, --speed X        play X times faster (default 1; 2 = half as long)
#   -d, --dither D       ffmpeg paletteuse dither: sierra2_4a (default), bayer, none
#   -l, --loop N         0 = loop forever (default), -1 = play once
#   -h, --help
# OUTPUT defaults to INPUT with .gif. GitHub shows gifs up to about 10 MB reliably:
# lower --width, --fps or --duration if it comes out bigger.

set -euo pipefail

usage() { sed -n '/^# Usage:/,/^# lower/p' "$0" | sed 's/^# \{0,1\}//'; }

width=960 fps=12 start=0 duration="" speed=1 dither=sierra2_4a loop=0
args=()
while (($#)); do
  case "$1" in
    -w|--width) width=$2; shift 2 ;;
    -f|--fps) fps=$2; shift 2 ;;
    -s|--start) start=$2; shift 2 ;;
    -t|--duration) duration=$2; shift 2 ;;
    -S|--speed) speed=$2; shift 2 ;;
    -d|--dither) dither=$2; shift 2 ;;
    -l|--loop) loop=$2; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    --) shift; args+=("$@"); break ;;
    -*) echo "mp4-to-gif: unknown option $1" >&2; usage >&2; exit 2 ;;
    *) args+=("$1"); shift ;;
  esac
done
((${#args[@]} >= 1 && ${#args[@]} <= 2)) || { usage >&2; exit 2; }
in=${args[0]}
out=${args[1]:-${in%.*}.gif}
[[ -f $in ]] || { echo "mp4-to-gif: no such file: $in" >&2; exit 1; }
command -v ffmpeg >/dev/null || { echo "mp4-to-gif: ffmpeg is not installed (sudo apt install ffmpeg)" >&2; exit 1; }
[[ $dither == bayer ]] && dither="bayer:bayer_scale=5"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
range=(-ss "$start")
[[ -n $duration ]] && range+=(-t "$duration")
filters="setpts=PTS/${speed},fps=${fps},scale=${width}:-2:flags=lanczos"

ffmpeg -v error -y "${range[@]}" -i "$in" -vf "${filters},palettegen=stats_mode=diff" "$tmp/palette.png"
ffmpeg -v error -y "${range[@]}" -i "$in" -i "$tmp/palette.png" \
  -lavfi "${filters}[x];[x][1:v]paletteuse=dither=${dither}:diff_mode=rectangle" -loop "$loop" "$tmp/out.gif"
mv "$tmp/out.gif" "$out"
echo "$out: $(du -h "$out" | cut -f1)"
