<!--
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Ryan Warren
See LICENSE and NOTICE for details.
-->
# mtgcat for Android

Native Android scanner that runs the **full** mtgcat pipeline on the phone: camera, on-device OCR, catalog matching, set handling, prices, and YAML export. It does not stream frames to a PC.

Target device: Blackview Wave 8 (Android 14, Unisoc T606). The analysis path is kept light: 640×480 frames, crop to the card overlay, ~2.5 OCR passes per second, `KEEP_ONLY_LATEST` (no queued frames). The catalog loads on a background thread so the camera UI stays responsive.

This is a modified Android port of mtgcat, not the original CLI.

## Stack

Kotlin + CameraX + ML Kit on-device Latin text recognition.

- Camera, continuous autofocus, and torch are Android APIs; a Rust/NDK core would still need a separate camera and OCR stack.
- Tesseract and the picture index (hundreds of MB of Scryfall images) are a poor fit for a T606. ML Kit’s bundled Latin model runs offline and is tuned for mobile CPUs.
- Name matching, set resolution, prices, and YAML are a Kotlin port of mtgcat’s rules so unit tests run on the JVM without a device.

Picture matching (`--method image`) is not in this Android version. Recognition is by title, with the collector line used for set and collector number.

## What it does

- Live rear-camera preview with a 63×88 card frame, continuous autofocus, torch toggle.
- On-device OCR of the title strip; fuzzy match against the local catalog (same normalization and OCR-aware edit distance as mtgcat).
- Collector-line OCR for set and collector number. Exact / ambiguous / unknown, with `set_candidates` when several printings remain.
- **Bundled catalog and prices** from Scryfall `default_cards` (compact gzipped TSV in the APK). Scanning and snapshot prices work right after install.
- Optional in-app **Catalog → update** over Wi-Fi.
- Price per card and a running total. Snapshot first, then 24 h cache, then the Scryfall API. Exact printing → that printing’s price; otherwise the spread over all printings.
- Scanned-card list: duplicate suppression, quantity, tap to edit, long-press to delete.
- Library auto-saves as mtgcat YAML to **Documents/mtgcat/cards.yaml** (survives reinstall; copy over USB). Share/export is still available.
- **Sync to buzz**: pair with mtgcatweb and upload the library over HTTPS.

## Bundled catalog

Rebuild the assets (needs network once):

```sh
python3 android/scripts/build-catalog-assets.py
# or: cd android && ./gradlew generateCatalogAssets
```

The script downloads Scryfall `default_cards`, keeps name / oracle id / faces / URI / set / collector number / finishes / prices, and writes:

- `android/app/src/main/assets/catalog/names.tsz`
- `android/app/src/main/assets/catalog/prints.tsz`

(`.tsz` is gzipped TSV; the extension keeps AAPT from unpacking the assets.)
- `android/app/src/main/assets/catalog/meta.json`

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
sudo apt install adb
adb devices
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
```

The debug build’s application id is `ca.omdx.mtgcat.debug`. Launch **mtgcat**. Grant the camera permission. Scanning works immediately from the bundled catalog.

Copy the library off the phone:

```sh
adb pull /sdcard/Documents/mtgcat/cards.yaml
```

## Pair and sync to buzz

mtgcatweb serves the local CA on **HTTP :8080** and the app on **HTTPS :8443**. The phone app:

1. List → **Sync to buzz**.
2. Enter the PC host (for example `192.168.8.232`).
3. Optionally paste the CA SHA-256 fingerprint printed by mtgcatweb (`SHA-256 …` on the CA line).
4. **Pair** downloads `http://HOST:8080/ca.crt` (certificate only) and pins that CA.
5. **Sync to buzz** POSTs the YAML library to `https://HOST:8443/api/library`.

The library is never sent over plain HTTP to a LAN address. After a successful sync the file is:

`~/.local/share/mtgcat/scans/android-library.yaml`

(`$XDG_DATA_HOME/mtgcat/scans/android-library.yaml` if `XDG_DATA_HOME` is set), next to the other scan folders.

## Use

1. Hold one card in the gold frame, title at the top. Wait until the name is voted in.
2. The bottom panel shows the card, its price, and the running total.
3. **List**: edit, delete, export YAML, or sync to buzz.

YAML matches mtgcat `--format yaml`: one list, each card one `- event: card` item, price nested on the card, collector numbers quoted.

## License

GNU Affero General Public License v3.0 only (`AGPL-3.0-only`). Copyright (C) 2026 Ryan Warren. See [LICENSE](../LICENSE) and [NOTICE](../NOTICE).
