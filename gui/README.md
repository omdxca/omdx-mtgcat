<!--
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Ryan Warren
See LICENSE and NOTICE for details.
-->
# mtgcat desktop GUI

Ubuntu desktop front-ends for the existing `mtgcat` and `mtgcatweb` programs.
They do not re-implement recognition, pricing or the phone-camera feed: the
windows start those binaries, read their JSONL / YAML / preview / status
output, and write the same YAML list `mtgcat --format yaml` writes.

**Toolkit.** GTK 4 + libadwaita (`gtk-rs`). Ubuntu 26.04 ships GTK 4 and
libadwaita as the GNOME desktop stack, so the windows follow the system theme,
header bar and file dialogs. Build needs `libgtk-4-dev` and `libadwaita-1-dev`.

## Build and run

From the repo root (after `mtgcat` and `mtgcatweb` are built or installed):

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev
make gui                 # gui/target/release/mtgcat-gui and mtgcatweb-gui
./gui/target/release/mtgcat-gui
./gui/target/release/mtgcatweb-gui
```

The GUI looks for `mtgcat` / `mtgcatweb` next to itself, then on `PATH`, then
in the repo build directories. Override with `MTGCAT_BIN` / `MTGCATWEB_BIN`.

`make install-local` and the `.deb` install the two GUI binaries, desktop
launchers and the icon when the GUI was built.

## mtgcat-gui

- Pick a V4L2 camera, including `/dev/video10` from mtgcatweb.
- Set focus (`sweep`, `auto`, or a fixed value) and apply it while idle
  (`mtgcat camera --focus`).
- Start / stop scanning (`SIGINT`, so mtgcat restores camera controls).
- Live preview from mtgcat's MJPEG preview (`/snapshot.jpg`).
- Live list of scanned cards with prices and a running USD total.
- Ambiguous sets: pick a printing from `set_candidates` and save it as exact.
- Open / save the YAML output file (default `cards.yaml`).
- Main CLI options: method, reader, `--set` `--link` `--price` `--unique`,
  `--max-card-count`, size, exposure, pixel format, price source, hi-res still,
  votes, min score, timeout, `--once`, preview price, scan JPEGs.

The GUI turns on `--set --link --price --unique` by default so the list shows
printings and a running total. Recognition defaults to `--method text`, the
same as the CLI; choose `both` or `image` after `mtgcat index build`. CLI
defaults are unchanged.

Card data is still required: `mtgcat data update`, and for picture matching
the image fetch scripts plus `mtgcat index build`. The **Update card data**
button runs `mtgcat data update`.

## mtgcatweb-gui

- Start / stop the phone-camera HTTPS server.
- Shows the camera URL, a QR code, and the CA download link
  (`http://<host>:8080/`).
- Polls `https://<host>:8443/api/status` for phones connected, FPS, frame
  size and the v4l2 sink state (the local CA is accepted).
- Main options: bind addresses, device, size, output FPS, idle timeout,
  preview proxy, `--eager`, `--no-device`, certificate paths.

Then scan with mtgcat-gui on `/dev/video10` and focus `auto`.

## Tests

```sh
cargo test --manifest-path gui/Cargo.toml
```

Tests cover argument mapping, YAML open/save, JSONL events, set resolution,
device listing, QR PNG output and preview HTTP parsing. They do not need a
camera or a display.
