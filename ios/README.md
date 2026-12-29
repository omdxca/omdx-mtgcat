# mtgcat for iPhone

Native iPhone app that runs the mtgcat scanner **on the phone**: live camera, on-device
text recognition, the same name matcher as the CLI, set/collector handling, Scryfall prices,
and YAML export.

This is a modified version of mtgcat. Original work by Ryan Warren. Licensed
`AGPL-3.0-only` (see the repository `LICENSE` and `NOTICE`).

## What it does

- Live camera (AVFoundation) with continuous autofocus, a torch toggle, and a 63×88 card frame.
- Apple Vision reads the title and the collector line. The title is matched with the same
  normalized Damerau-Levenshtein matcher as `mtgcat match` (OCR confusions, prefix rule, votes).
- Set and collector number come from the collector line plus the on-device printing list.
  One printing is `exact`; several remaining printings are `ambiguous` with `set_candidates`;
  an unread collector line is `unknown` (or `ambiguous` when every printing shares one artwork).
- Card names, printings and prices are downloaded from Scryfall bulk data (`oracle_cards` and
  `default_cards`) and cached on the phone. Scanning works offline after that download.
- Prices: local snapshot first, then the 24 h cache, then the Scryfall API. Each scanned card
  shows its price; the scan screen and the list show a running USD total.
- Duplicate suppression uses the same key as `--unique --set`. Cards can be edited or deleted.
- Export writes the same YAML list mtgcat writes (`- event: card` …) and opens the share sheet.

Picture matching (`--method image`) is not on the phone: that needs the desktop image index.
Recognition is title OCR plus the collector line.

The iOS Simulator has no camera. Use **Scan a photo** there, or run on a real iPhone.

## Requirements

- A Mac with Xcode 15 or later (iOS 17 SDK).
- An iPhone running iOS 17 or later. The owner’s phone is an iPhone 13.
- A free Apple ID is enough to install on your own phone (no paid developer account).

## Open and build

The Xcode project is committed. From the repository root:

```sh
open ios/Mtgcat.xcodeproj
```

If you change `ios/project.yml`, regenerate the project (optional; the committed project is enough to build):

```sh
brew install xcodegen
ios/scripts/generate.sh
```

Command-line build and tests (Simulator):

```sh
xcodebuild -project ios/Mtgcat.xcodeproj -scheme Mtgcat \
  -destination 'platform=iOS Simulator,name=iPhone 27.2' \
  -configuration Debug build

xcodebuild -project ios/Mtgcat.xcodeproj -scheme Mtgcat \
  -destination 'platform=iOS Simulator,name=iPhone 27.2' \
  test
```

Use a simulator name that `xcrun simctl list devices available` shows.

## Sign with a free Apple ID and install on the iPhone

1. On the Mac, open **Xcode → Settings → Accounts** and add your Apple ID.
2. Open `ios/Mtgcat.xcodeproj`. Select the **Mtgcat** target → **Signing & Capabilities**.
3. Check **Automatically manage signing**. Set **Team** to your Personal Team (your name).
4. If Xcode says the bundle id `ca.omdx.mtgcat` is unavailable, change it to something unique
   such as `ca.omdx.mtgcat.yourname`.
5. Plug the iPhone in with a cable. Unlock it and tap **Trust** if asked.
6. At the top of Xcode, pick your iPhone as the run destination (not a simulator).
7. Press Run (▶). The first install asks you to trust the developer on the phone:
   **Settings → General → VPN & Device Management → Developer App → Trust**.
8. Open **mtgcat**. Allow the camera. Open the **Catalog** tab and tap
   **Download / update catalog** (Wi-Fi; about 80 MB). Then scan.

A free Apple ID signature lasts **7 days**. After that, plug the phone in and Run again from Xcode.
The catalog and the scanned list stay on the phone.

## Use

1. Catalog tab: download the catalog once.
2. Scan tab: hold one card in the frame, title at the top. Wait until the name prints.
   Torch is the flashlight button. The running total is at the top.
3. Cards tab: tap a row to edit, swipe to delete, **Export YAML** to share `cards.yaml`.

## Layout

| Path | Role |
|---|---|
| `ios/Mtgcat/Core/` | Matcher, prices, YAML, collector line, set resolution (unit-tested) |
| `ios/Mtgcat/Data/` | Scryfall download, gzip, on-device cache, price lookup |
| `ios/Mtgcat/Camera/` | AVFoundation session, Vision OCR, scan pipeline |
| `ios/Mtgcat/UI/` | Scan, list, catalog screens |
| `ios/MtgcatTests/` | XCTest for matching, prices, YAML, sets |
| `ios/project.yml` | XcodeGen spec |

## License

GNU Affero General Public License v3.0 only. Keep the copyright notice and the name
Ryan Warren in About / credits. This iPhone app is a modified version of mtgcat.
