#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.
#
# One-time setup so an iPhone/Android running the DroidCam app can be mtgcat's camera.
# Installs the DroidCam Linux client and v4l2loopback, and makes /dev/video10 ("DroidCam")
# a virtual camera on every boot. Needs sudo. Already done on buzz (2026-12-11).
#   Usage: scripts/droidcam-setup.sh
set -euo pipefail
DEB=/tmp/droidcam_client_amd64.deb
wget -q -O "$DEB" https://droidcam.app/go/droidCam.client.setup.deb
sudo apt install -y v4l2loopback-dkms "$DEB"
echo 'options v4l2loopback exclusive_caps=1 card_label="DroidCam" devices=1 video_nr=10' | sudo tee /etc/modprobe.d/v4l2loopback.conf
echo v4l2loopback | sudo tee /etc/modules-load.d/v4l2loopback.conf
sudo modprobe -r v4l2loopback 2>/dev/null || true
sudo modprobe v4l2loopback
ls -l /dev/video10
echo "Done. Start the feed with scripts/droidcam-feed.sh, then: mtgcat -d /dev/video10 --focus auto ..."
