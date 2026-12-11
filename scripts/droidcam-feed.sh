#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.
#
# Feed the phone's DroidCam video (1080p MJPEG over Wi-Fi) into /dev/video10 so mtgcat can use it,
# reconnecting by itself whenever the DroidCam app comes back on screen. No GUI client needed.
#   Usage: scripts/droidcam-feed.sh [PHONE_IP] [WxH]      (defaults: 192.168.8.201 1920x1080)
#   Then:  mtgcat -d /dev/video10 --focus auto ...         (phone does its own autofocus)
#   Stop:  pkill -f droidcam-feed.sh
# Free DroidCam streams 1280x720; Pro gives 1920x1080 (4K requests fall back to 720p).
IP=${1:-192.168.8.201}
RES=${2:-1920x1080}
DEV=/dev/video10
[ -e "$DEV" ] || { echo "$DEV missing: run scripts/droidcam-setup.sh first" >&2; exit 1; }
echo "feeding http://$IP:4747/video?$RES -> $DEV (Ctrl-C or pkill -f droidcam-feed.sh to stop)"
while true; do
  ffmpeg -hide_banner -loglevel error -f mjpeg -i "http://$IP:4747/video?$RES" \
    -vf format=yuyv422 -f v4l2 "$DEV" || true
  sleep 2   # phone app closed or in background: retry
done
