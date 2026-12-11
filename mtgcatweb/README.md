<!--
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Ryan Warren
See LICENSE and NOTICE for details.
-->
# mtgcatweb

An HTTPS web camera for mtgcat. The phone's browser (Chrome or Safari on
iPhone) opens the rear camera and sends JPEG frames over a WebSocket.
mtgcatweb writes them into the v4l2loopback device `/dev/video10` through
`ffmpeg ... -f v4l2`, and the unchanged mtgcat reads it:

```sh
mtgcat -d /dev/video10 --focus auto
```

## One-time setup on buzz (no root)

The certificates come from omdx-ca's offline, name-constrained local CA
(omdx-ca v0.3.0 or later):

```sh
cd ~/omdxca/omdx-ca && make binary
bin/omdx-cactl local-ca init
bin/omdx-cactl local-ca issue buzz.local --san buzz --san 192.168.8.232 \
  --cert-out ~/.config/mtgcatweb/server.crt --key-out ~/.config/mtgcatweb/server.key
bin/omdx-cactl local-ca export --format der --out ~/.config/mtgcatweb/ca.crt
```

## Run

```sh
make web                                     # from the repo root: mtgcatweb/target/release/mtgcatweb
pkill -f droidcam-feed.sh; pkill -f "4747/video"   # only ONE producer can feed /dev/video10
mtgcatweb/target/release/mtgcatweb           # Ctrl-C stops it and releases /dev/video10
```

- Install the CA on the iPhone once. Open `http://192.168.8.232:8080/` in
  **Safari**, download the CA, install it under Settings > General > VPN &
  Device Management, then turn it on under Settings > General > About >
  Certificate Trust Settings.
- Camera: open `https://192.168.8.232:8443/` and tap **Start camera**. The
  page holds a Screen Wake Lock, and you can set the resolution (4K, 1080p
  or 720p), the send rate (1–30 fps, 12 by default) and the JPEG quality.
  Each frame is acked, with at most two in flight.
- mtgcat overlay: run mtgcat with `--preview 127.0.0.1:8090` and tick
  "Show mtgcat overlay". mtgcatweb proxies `/preview/snapshot.jpg`,
  `/preview/raw.jpg` and `/preview/stream`.
- Status: `https://192.168.8.232:8443/api/status` (JSON).

Defaults (see `--help`): HTTPS `192.168.8.232:8443` and HTTP (CA only)
`192.168.8.232:8080`. Both bind the LAN address, never 0.0.0.0. The other
defaults are `--cert/--key/--ca-cert ~/.config/mtgcatweb/{server.crt,server.key,ca.crt}`,
`--device /dev/video10`, `--size 1920x1080` (frames are scaled and
letterboxed to it, so the device format never changes), `--out-fps 15` and
`--idle 3`.

The device always has a steady producer. Between phone frames the last
frame is repeated, and after `--idle` seconds without frames a black frame
is sent. If ffmpeg dies or the device is busy, it is restarted every 2 s
and nothing crashes. The device is opened on the first phone frame
(`--eager` opens it at startup).

When you're done, stop mtgcatweb and restart the DroidCam feed:
`cd ~/omdxca/omdx-mtgcat/scripts && setsid nohup ./droidcam-feed.sh > /tmp/droidcam-feed.log 2>&1 < /dev/null &`

TLS is rustls with aws-lc-rs, with no OpenSSL linking. The server offers
HTTP/1.1 only, so WebSockets stay plain RFC 6455.
