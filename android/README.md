<!--
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Ryan Warren
See LICENSE and NOTICE for details.
-->
# mtgcat for Android

Native Android scanner that runs the **full** mtgcat pipeline on the phone: camera, on-device OCR, catalog matching, set handling, prices, and YAML export. It does not stream frames to a PC.

Target device: Blackview Wave 8 (Android 14, Unisoc T606). The analysis path is kept light: 640×480 frames, crop to the card overlay, ~2.5 OCR passes per second, `KEEP_ONLY_LATEST` (no queued frames).

This is a modified Android port of mtgcat, not the original CLI.

## Stack

Kotlin + CameraX + ML Kit on-device Latin text recognition.

- Camera, continuous autofocus, and torch are Android APIs; a Rust/NDK core would still need a separate camera and OCR stack.
- Tesseract and the picture index (hundreds of MB of Scryfall images) are a poor fit for a T606. ML Kit’s bundled Latin model runs offline and is tuned for mobile CPUs.
- Name matching, set resolution, prices, and YAML are a Kotlin port of mtgcat’s rules so unit tests run on the JVM without a device.

Picture matching (`--method image`) is not in this first Android version. Recognition is by title, with the collector line used for set and collector number.

## What it does

- Live rear-camera preview with a 63×88 card frame, continuous autofocus, torch toggle.
- On-device OCR of the title strip; fuzzy match against the local catalog (same normalization and OCR-aware edit distance as mtgcat).
- Collector-line OCR for set and collector number. Exact / ambiguous / unknown, with `set_candidates` when several printings remain.
- Catalog and price snapshot from Scryfall `default_cards`, downloaded in the app and cached for offline use.
- Price per card and a running total. Snapshot first, then 24 h cache, then the Scryfall API (100 ms between requests). Exact printing → that printing’s price; otherwise the spread over all printings.
- Scanned-card list: duplicate suppression while the same card stays in view, quantity when the same card is scanned again, tap to edit, long-press to delete, export `cards.yaml` in mtgcat’s YAML list format (share sheet).

## Build

Needs JDK 17+ and an Android SDK (`platforms;android-35`, `build-tools;35.0.0`).

```sh
cd android
echo "sdk.dir=$ANDROID_HOME" > local.properties   # or sdk.dir=/opt/android-sdk
./gradlew testDebugUnitTest assembleDebug assembleRelease
```

Outputs:

- Debug APK (sideload): `android/app/build/outputs/apk/debug/app-debug.apk`
- Release APK (unsigned unless you add a signing config): `android/app/build/outputs/apk/release/app-release-unsigned.apk`

`minSdk` is 26; `targetSdk` is 34 (Android 14).

## Install over USB (Linux, adb)

On the phone: Settings → About phone → tap Build number seven times → Developer options → USB debugging on. Connect USB, accept the RSA prompt.

```sh
# Debian/Ubuntu
sudo apt install adb
adb devices                  # should show the Wave 8 as "device"
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
```

The debug build’s application id is `ca.omdx.mtgcat.debug`. Launch **mtgcat** from the app drawer.

First run: open **Catalog** → **Download / update catalog** (Wi-Fi; tens of MB). After that, scanning and snapshot prices work offline. Grant the camera permission when asked.

Release install (after signing the release APK with your key):

```sh
adb install -r app-release.apk
```

## Use

1. Download the catalog once.
2. Hold one card in the gold frame, title at the top. Wait until the name is voted in.
3. The bottom panel shows the card, its price, and the running total.
4. **List**: edit, delete, **Export YAML**. Share or save `cards.yaml`.

YAML matches mtgcat `--format yaml`: one list, each card one `- event: card` item, price nested on the card, collector numbers quoted.

## License

GNU Affero General Public License v3.0 only (`AGPL-3.0-only`). Copyright (C) 2026 Ryan Warren. See [LICENSE](../LICENSE) and [NOTICE](../NOTICE).
