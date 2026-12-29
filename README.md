# mtgcat

Hold a MTG card in front of a USB camera and `mtgcat` prints its name, optionally with the
set and collector number, the Scryfall page and the price. It recognises cards by their title or picture, one
card or several at once.

<p align="center"><img src="demo-single-card.gif" alt="mtgcat single card demo" width="720"></p>
<p align="center"><img src="demo-multiple-cards.gif" alt="mtgcat multiple card demo" width="720"></p>

## Download

From the [Releases page](https://github.com/omdxca/omdx-mtgcat/releases): download the
`mtgcat_<version>-1_amd64.deb` of the latest release in a browser, or with the GitHub CLI:

```sh
gh release download --repo omdxca/omdx-mtgcat --pattern '*.deb'
```

Source code:

```sh
git clone https://github.com/omdxca/omdx-mtgcat.git && cd omdx-mtgcat
```

## Install

Debian package (apt also installs the dependencies, `tesseract-ocr` and `tesseract-ocr-eng`):

```sh
sudo apt install ./mtgcat_<version>-1_amd64.deb
```

From source:

```sh
make deps            # build tools, tesseract (+ English data), curl/jq/gzip for the fetch scripts, dpkg-dev, gh, mpv, vlc; rustup and cargo-deb if missing
make install         # builds the .deb and installs it with sudo apt install
make install-local   # instead: ~/.local/bin/mtgcat, man page and docs, no sudo
```

## Card data (one-time)

```sh
mtgcat data update                            # card names from Scryfall (needed for title reads)
scripts/fetch-scryfall-images-all-prints.sh   # Scryfall images, then:
mtgcat index build --bulk default_cards       # picture index (needed for --method image|both and --set)
scripts/fetch-scryfall-prices.sh              # optional: local price snapshot, used by --price first
```

## Use

```sh
mtgcat                     # watch the camera, print each card as it is recognized
mtgcat mpv                 # the same, with a live preview in mpv (overlay: card outline, guess, printed name)
mtgcat mpv --method both --set --link --price --unique --format yaml -o cards.yaml
                           # recommended fuller setup: picture + title, set, Scryfall link, price,
                           # each card once, YAML output also written to cards.yaml
mtgcat mpv --max-card-count 9    # several cards at once, e.g. a binder page
mtgcat mpv --preview-width 1920  # larger preview (default 960), e.g. for a demo recording
```

## iPhone app

A native iPhone scanner lives in [`ios/`](ios/README.md). It runs the camera, on-device
recognition, catalog, prices and YAML export on the phone. Build it with Xcode; see
[ios/README.md](ios/README.md) for signing with a free Apple ID and installing on the device.

## Documentation

Full documentation: [docs/USAGE.md](docs/USAGE.md). Changes per version: [CHANGELOG.md](CHANGELOG.md).

## Contributing and bug reports

- **Bugs:** open an issue at https://github.com/omdxca/omdx-mtgcat/issues with `mtgcat --version`, your OS, the camera,
  the command you ran and its output, and if possible the saved scan of the card from `~/.local/share/mtgcat/scans/`.
- **Contributions:** fork the repo, make your change on a branch, run `cargo test` (or `make test`) and open a pull
  request against `main`. New files need the AGPL SPDX header (`SPDX-License-Identifier: AGPL-3.0-only`);
  contributions are licensed under AGPL-3.0-only.

## Author

Made by Ryan Warren · [omdx.ca](https://omdx.ca) · [LinkedIn](https://www.linkedin.com/in/ryan-w-94819052/)

## License

GNU Affero General Public License v3.0 only (`AGPL-3.0-only`); see [LICENSE](LICENSE) and [NOTICE](NOTICE).
