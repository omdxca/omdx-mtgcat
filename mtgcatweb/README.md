<!--
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Ryan Warren
See LICENSE and NOTICE for details.
-->
# mtgcatweb

The native Android app can pair with this server and upload its scanned-cards
library: `POST https://HOST:8443/api/library` with the YAML body. The file is
saved as `~/.local/share/mtgcat/scans/android-library.yaml`. Pairing downloads
the CA from HTTP `:8080` and pins its SHA-256 fingerprint; the library itself
is sent only over HTTPS.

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

## v0.0.2 additions

- **Camera switcher:** after permission is granted, the Camera dropdown
  lists the `videoinput` devices, and **Flip camera** cycles through them
  (or toggles front/rear when the browser lists only one). Switching stops
  the old track, opens the new camera at the chosen resolution, rebinds the
  video and keeps the same WebSocket. Changing the resolution works the
  same way. If a chosen camera won't open, the page falls back to the rear
  camera.
- **Flash:** after each camera start, the page checks
  `track.getCapabilities().torch`. **Flash: Off / On** always starts Off and
  calls `applyConstraints({advanced:[{torch}]})`. If the lens or browser
  doesn't offer torch, the button stays disabled with "Flash unavailable on
  this lens/browser". Chrome on iOS uses WebKit, which may not expose torch.
- **GPS (opt-in):** tick **Collect GPS**. The page calls
  `watchPosition` with high accuracy and shows lat, lon and ±accuracy. It
  sends each fix as a JSON text frame over the WebSocket, or by
  `POST /api/gps` when the socket isn't open. Unticking it calls
  `clearWatch` and sends `{"clear":true}`.
  - Server: `POST /api/gps` takes
    `{"lat","lon","accuracy_m","altitude_m","heading","speed","ts_ms"}` or
    `{"clear":true}`. `DELETE /api/gps` also clears. Invalid input gets 400.
  - `GET /api/status` has `"gps"`, which is `null` or the latest fix plus
    `received_at_s`. It holds only the latest fix, in memory.

## v0.0.3: full-screen camera and settings drawer

- The camera preview fills the screen (`100dvh`, `object-fit: contain`). A
  slim bottom bar holds only **Start/Stop**, **Flip**, **Flash off/on** and
  **Settings**.
- **Settings** slides up a drawer over the bottom of the camera. It starts
  collapsed and holds the camera lens list, resolution, send rate, JPEG
  quality, the flash hint, **Show mtgcat overlay** and **Collect GPS**.
  **Done**, or Settings again, closes it.
- The stats, the overlay banner and messages are stacked in one HUD column
  at the top left, so nothing overlaps. The overlay `<img>` has an empty
  `alt`, so its alt text can't show over the stats while it isn't loaded.
- If **Show mtgcat overlay** is ticked while mtgcat isn't serving its
  preview, the live camera stays visible and a small banner says it's
  waiting for `mtgcat --preview 127.0.0.1:8090`. The overlay appears by
  itself once snapshots load.
