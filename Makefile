# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# mtgcat: build, install and package. Nothing else, except the two opt-in targets
# Ryan asked for: `make deps` (installs build/runtime packages, rustup, cargo-deb)
# and `make release` (tags and publishes a GitHub release).
#
# Every other target never edits the system: no sudo, no apt, no usermod, no udev,
# no config changes, no tool installs. Exceptions, as Ryan asked: `make deps`, and
# `make install`, which builds the Debian package and installs it with
# `sudo apt install` (apt resolves the dependencies). `make install-local` copies
# files under $(DESTDIR)$(PREFIX) (default ~/.local) and nothing more. Missing tools
# are reported, not fixed.
#
#   make                      help
#   make build | build-release debug / optimized build
#   make test                 cargo test
#   make install              build the .deb and install it (sudo apt install)
#   make install-local        install to $(PREFIX) (default ~/.local)
#   make install-local PREFIX=/usr DESTDIR=/tmp/stage     staged install
#   make uninstall            remove what install-local put there
#   make uninstall-deb        remove the Debian package (sudo apt remove mtgcat)
#   make deb                  Debian package into target/debian/
#   make clean

# rustup puts cargo in ~/.cargo/bin; this only changes PATH for this make run.
export PATH := $(HOME)/.cargo/bin:$(PATH)

NAME       := mtgcat
CARGO      ?= cargo
CARGOFLAGS ?=

# Single source of truth for the version: the first `version = "..."` line in Cargo.toml.
VERSION    := $(shell awk -F'"' '/^version[[:space:]]*=/ {print $$2; exit}' Cargo.toml 2>/dev/null)

# Install locations (GNU conventions). DESTDIR is for staging and packaging.
PREFIX     ?= $(HOME)/.local
DESTDIR    ?=
BINDIR     ?= $(PREFIX)/bin
MANDIR     ?= $(PREFIX)/share/man
DOCDIR     ?= $(PREFIX)/share/doc/$(NAME)

BIN        := target/release/$(NAME)
MAN_SRC    := man/$(NAME).1
DOC_SRC    := README.md

# Debian packaging.
#   DEB_TOOL=auto (default): cargo-deb when `cargo deb` exists, otherwise dpkg-deb.
#   DEB_TOOL=cargo-deb | dpkg-deb forces one. Both give the same file name and contents.
DEB_TOOL   ?= auto
DEB_REV    ?= 1
DEB_ARCH   := $(shell dpkg --print-architecture 2>/dev/null || echo amd64)
DEB_DIR    := target/debian
DEB_FILE   := $(DEB_DIR)/$(NAME)_$(VERSION)-$(DEB_REV)_$(DEB_ARCH).deb
DEB_STAGE  := $(DEB_DIR)/stage
# Used by the dpkg-deb path only; cargo-deb reads [package.metadata.deb] in Cargo.toml.
DEB_MAINTAINER ?= Ryan Warren <ryanw@buzz>
DEB_DEPENDS    ?= libc6, libgcc-s1, tesseract-ocr, tesseract-ocr-eng
DEB_DESC       ?= Print the name of the Magic: The Gathering card in front of a USB camera

HAVE_CARGO_DEB := $(shell $(CARGO) deb --version >/dev/null 2>&1 && echo yes)
ifeq ($(DEB_TOOL),auto)
  ifeq ($(HAVE_CARGO_DEB),yes)
    DEB_BACKEND := cargo-deb
  else
    DEB_BACKEND := dpkg-deb
  endif
else
  DEB_BACKEND := $(DEB_TOOL)
endif

.DEFAULT_GOAL := help
.PHONY: help check-cargo build build-release release publish test deps install install-local uninstall uninstall-deb deb deb-cargo-deb deb-dpkg-deb clean web web-test install-web-local gui gui-test

help: ## Show this help
	@echo "$(NAME) $(VERSION)"
	@echo
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z0-9_-]+:.*## / {printf "  %-14s %s\n", $$1, $$2}' $(MAKEFILE_LIST)
	@echo
	@echo "Variables: PREFIX=$(PREFIX) DESTDIR=$(DESTDIR) DEB_TOOL=$(DEB_TOOL) (deb uses $(DEB_BACKEND))"
	@echo "           DRY_RUN=1 (release: print the steps only)  DEPS_APT / DEPS_VIEWERS (deps: apt packages)"

check-cargo:
	@test -f Cargo.toml || { echo "error: no Cargo.toml here yet (this repo is still at the plan stage)"; exit 1; }
	@command -v $(CARGO) >/dev/null || { echo "error: $(CARGO) not found (rustup toolchain expected in ~/.cargo/bin)"; exit 1; }

build: check-cargo ## Debug build of mtgcat (target/debug/mtgcat) and mtgcatweb (mtgcatweb/target/debug/mtgcatweb)
	$(CARGO) build $(CARGOFLAGS)
	$(CARGO) build --manifest-path mtgcatweb/Cargo.toml $(CARGOFLAGS)

build-release: check-cargo ## Optimized build of mtgcat (target/release/mtgcat) and mtgcatweb (mtgcatweb/target/release/mtgcatweb)
	$(CARGO) build --release $(CARGOFLAGS)
	$(CARGO) build --release --manifest-path mtgcatweb/Cargo.toml $(CARGOFLAGS)

test: check-cargo ## Run the test suite (no camera, no network needed)
	$(CARGO) test $(CARGOFLAGS)
	@if pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then $(MAKE) --no-print-directory gui-test; else echo "gui tests skipped (install libgtk-4-dev libadwaita-1-dev)"; fi

install: deb ## Build the Debian package and install it (sudo apt install -y ./target/debian/...)
	sudo apt install -y --reinstall ./$(DEB_FILE)

install-local: build-release ## Install to $(DESTDIR)$(PREFIX) (default ~/.local), no sudo
	@if test "$(HAVE_GTK)" = yes; then $(MAKE) --no-print-directory gui; fi
	install -Dm755 $(BIN) $(DESTDIR)$(BINDIR)/$(NAME)
	test ! -f $(MAN_SRC) || install -Dm644 $(MAN_SRC) $(DESTDIR)$(MANDIR)/man1/$(NAME).1
	test ! -f $(DOC_SRC) || install -Dm644 $(DOC_SRC) $(DESTDIR)$(DOCDIR)/README.md
	test ! -f docs/USAGE.md || install -Dm644 docs/USAGE.md $(DESTDIR)$(DOCDIR)/docs/USAGE.md
	test ! -f LICENSE || install -Dm644 LICENSE $(DESTDIR)$(DOCDIR)/LICENSE
	test ! -f NOTICE || install -Dm644 NOTICE $(DESTDIR)$(DOCDIR)/NOTICE
	install -Dm755 $(WEB_BIN) $(DESTDIR)$(BINDIR)/mtgcatweb
	@if test -x $(GUI_BIN) && test -x $(WEB_GUI_BIN); then \
	  install -Dm755 $(GUI_BIN) $(DESTDIR)$(BINDIR)/mtgcat-gui; \
	  install -Dm755 $(WEB_GUI_BIN) $(DESTDIR)$(BINDIR)/mtgcatweb-gui; \
	  install -Dm644 gui/data/ca.omdx.mtgcat.desktop $(DESTDIR)$(PREFIX)/share/applications/ca.omdx.mtgcat.desktop; \
	  install -Dm644 gui/data/ca.omdx.mtgcatweb.desktop $(DESTDIR)$(PREFIX)/share/applications/ca.omdx.mtgcatweb.desktop; \
	  install -Dm644 gui/data/icons/mtgcat.png $(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/mtgcat.png; \
	  install -Dm644 gui/README.md $(DESTDIR)$(DOCDIR)/gui/README.md; \
	fi

# mtgcatweb: the phone web camera (own crate in mtgcatweb/, see mtgcatweb/README.md).
WEB_BIN := mtgcatweb/target/release/mtgcatweb
# Desktop GUIs (own crate in gui/, see gui/README.md). Built when GTK 4 / libadwaita headers exist.
GUI_BIN := gui/target/release/mtgcat-gui
WEB_GUI_BIN := gui/target/release/mtgcatweb-gui
HAVE_GTK := $(shell pkg-config --exists gtk4 libadwaita-1 2>/dev/null && echo yes)

gui: ## Build the desktop GUIs: gui/target/release/mtgcat-gui and mtgcatweb-gui
	@command -v $(CARGO) >/dev/null || { echo "error: $(CARGO) not found (rustup toolchain expected in ~/.cargo/bin)"; exit 1; }
	@pkg-config --exists gtk4 libadwaita-1 || { echo "error: GTK 4 / libadwaita development files not found (libgtk-4-dev libadwaita-1-dev)"; exit 1; }
	$(CARGO) build --release --manifest-path gui/Cargo.toml $(CARGOFLAGS)

gui-test: ## Run the desktop GUI tests (no camera, no display needed)
	$(CARGO) test --manifest-path gui/Cargo.toml $(CARGOFLAGS)

web: ## Build mtgcatweb (phone web camera): mtgcatweb/target/release/mtgcatweb
	@command -v $(CARGO) >/dev/null || { echo "error: $(CARGO) not found (rustup toolchain expected in ~/.cargo/bin)"; exit 1; }
	$(CARGO) build --release --manifest-path mtgcatweb/Cargo.toml $(CARGOFLAGS)

web-test: ## Run mtgcatweb's tests (no camera, no phone needed)
	$(CARGO) test --manifest-path mtgcatweb/Cargo.toml $(CARGOFLAGS)

install-web-local: web ## Install mtgcatweb to $(DESTDIR)$(PREFIX)/bin (default ~/.local), no sudo
	install -Dm755 $(WEB_BIN) $(DESTDIR)$(BINDIR)/mtgcatweb

uninstall: ## Remove what `make install-local` installed (cached card data in the user's data dir is kept)
	rm -f $(DESTDIR)$(BINDIR)/$(NAME)
	rm -f $(DESTDIR)$(BINDIR)/mtgcatweb
	rm -f $(DESTDIR)$(BINDIR)/mtgcat-gui $(DESTDIR)$(BINDIR)/mtgcatweb-gui
	rm -f $(DESTDIR)$(PREFIX)/share/applications/ca.omdx.mtgcat.desktop
	rm -f $(DESTDIR)$(PREFIX)/share/applications/ca.omdx.mtgcatweb.desktop
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/mtgcat.png
	rm -f $(DESTDIR)$(DOCDIR)/gui/README.md
	-rmdir $(DESTDIR)$(DOCDIR)/gui 2>/dev/null
	rm -f $(DESTDIR)$(MANDIR)/man1/$(NAME).1
	rm -f $(DESTDIR)$(DOCDIR)/README.md $(DESTDIR)$(DOCDIR)/docs/USAGE.md
	-rmdir $(DESTDIR)$(DOCDIR)/docs 2>/dev/null
	rm -f $(DESTDIR)$(DOCDIR)/LICENSE $(DESTDIR)$(DOCDIR)/NOTICE
	-rmdir $(DESTDIR)$(DOCDIR) 2>/dev/null

deb: deb-$(DEB_BACKEND) ## Debian package: target/debian/mtgcat_<version>-1_<arch>.deb
	@echo
	@ls -l $(DEB_FILE)

# Preferred: cargo-deb. Assets, Depends ("$$auto, tesseract-ocr-eng"), man page and
# version all come from Cargo.toml [package.metadata.deb].
# mtgcatweb is a separate crate, so build its release binary first; cargo-deb then
# packs it from the assets list in Cargo.toml.
deb-cargo-deb: check-cargo web
	@if test "$(HAVE_GTK)" = yes; then $(MAKE) --no-print-directory gui; else echo "gui not built (GTK 4 / libadwaita headers missing); packing CLI binaries only"; fi
	$(CARGO) deb $(CARGOFLAGS)
	@if test -x $(GUI_BIN); then $(MAKE) --no-print-directory deb-add-gui; fi

# Fallback when cargo-deb is not installed: stage with `make install-local`, write
# DEBIAN/control, build with dpkg-deb. Needs only dpkg-deb (dpkg).
deb-dpkg-deb: check-cargo build-release
	@if test "$(HAVE_GTK)" = yes; then $(MAKE) --no-print-directory gui; else echo "gui not built (GTK 4 / libadwaita headers missing); packing CLI binaries only"; fi
	@test -n "$(VERSION)" || { echo "error: could not read version from Cargo.toml"; exit 1; }
	rm -rf $(DEB_STAGE)
	$(MAKE) --no-print-directory install-local DESTDIR=$(CURDIR)/$(DEB_STAGE) PREFIX=/usr
	install -d $(DEB_STAGE)/DEBIAN
	printf '%s\n' \
	  "Package: $(NAME)" \
	  "Version: $(VERSION)-$(DEB_REV)" \
	  "Architecture: $(DEB_ARCH)" \
	  "Maintainer: $(DEB_MAINTAINER)" \
	  "Section: utils" \
	  "Priority: optional" \
	  "Installed-Size: $$(du -sk $(DEB_STAGE)/usr | cut -f1)" \
	  "Depends: $(DEB_DEPENDS)$$(test -x $(DEB_STAGE)/usr/bin/mtgcat-gui && echo ', libgtk-4-1, libadwaita-1-0')" \
	  "Description: $(DEB_DESC)" \
	  > $(DEB_STAGE)/DEBIAN/control
	dpkg-deb --root-owner-group --build $(DEB_STAGE) $(DEB_FILE)

uninstall-deb: ## Remove the Debian package (sudo apt remove mtgcat)
	sudo apt remove mtgcat

clean: ## Remove build output (cargo clean); installed files and card data are untouched
	@if test -f Cargo.toml && command -v $(CARGO) >/dev/null; then $(CARGO) clean; $(CARGO) clean --manifest-path mtgcatweb/Cargo.toml; $(CARGO) clean --manifest-path gui/Cargo.toml; else rm -rf target mtgcatweb/target gui/target; fi

# After cargo-deb, add the GUI binaries, launchers and icon when they were built.
# Kept out of Cargo.toml assets so `make deb` still works on a machine without GTK.
deb-add-gui:
	rm -rf $(DEB_DIR)/gui-stage
	dpkg-deb -R $(DEB_FILE) $(DEB_DIR)/gui-stage
	install -Dm755 $(GUI_BIN) $(DEB_DIR)/gui-stage/usr/bin/mtgcat-gui
	install -Dm755 $(WEB_GUI_BIN) $(DEB_DIR)/gui-stage/usr/bin/mtgcatweb-gui
	install -Dm644 gui/data/ca.omdx.mtgcat.desktop $(DEB_DIR)/gui-stage/usr/share/applications/ca.omdx.mtgcat.desktop
	install -Dm644 gui/data/ca.omdx.mtgcatweb.desktop $(DEB_DIR)/gui-stage/usr/share/applications/ca.omdx.mtgcatweb.desktop
	install -Dm644 gui/data/icons/mtgcat.png $(DEB_DIR)/gui-stage/usr/share/icons/hicolor/256x256/apps/mtgcat.png
	install -Dm644 gui/README.md $(DEB_DIR)/gui-stage/usr/share/doc/mtgcat/gui/README.md
	@if ! grep -q libgtk-4-1 $(DEB_DIR)/gui-stage/DEBIAN/control; then \
	  sed -i 's/^Depends: /Depends: libgtk-4-1, libadwaita-1-0, /' $(DEB_DIR)/gui-stage/DEBIAN/control; \
	fi
	dpkg-deb --root-owner-group --build $(DEB_DIR)/gui-stage $(DEB_FILE)

# ---------------------------------------------------------------------------------------------
# deps: install build and runtime dependencies (opt-in; uses sudo apt-get).
# Needed to build: build-essential (gcc, make), cmake (aws-lc-sys, the TLS backend of ureq),
# clang and libclang-dev (bindgen, used by v4l2-sys-mit), pkg-config.
# Runtime: tesseract-ocr and tesseract-ocr-eng (title reader).
# Scripts and release: curl, jq, gzip (fetch scripts), dpkg-dev (dpkg-deb fallback), gh (GitHub release).
DEPS_APT     ?= build-essential pkg-config cmake clang libclang-dev tesseract-ocr tesseract-ocr-eng curl jq gzip dpkg-dev gh libgtk-4-dev libadwaita-1-dev
# Optional viewers for `mtgcat mpv` / `mtgcat vlc`. Set DEPS_VIEWERS= to skip them.
DEPS_VIEWERS ?= mpv vlc
RUSTUP_URL   ?= https://sh.rustup.rs

deps: ## Install build/runtime dependencies (sudo apt-get; rustup and cargo-deb only if missing)
	@echo "==> [1/3] apt packages: $(DEPS_APT) $(DEPS_VIEWERS)"
	sudo apt-get update
	sudo apt-get install -y $(DEPS_APT) $(DEPS_VIEWERS)
	@echo "==> [2/3] Rust toolchain"
	@if command -v cargo >/dev/null 2>&1; then \
	  echo "    cargo found: $$(cargo --version)"; \
	else \
	  echo "    cargo not found: installing rustup (stable)"; \
	  curl --proto '=https' --tlsv1.2 -sSf $(RUSTUP_URL) | sh -s -- -y; \
	fi
	@echo "==> [3/3] cargo-deb (for make deb)"
	@if cargo deb --version >/dev/null 2>&1; then \
	  echo "    cargo-deb found: $$(cargo deb --version)"; \
	else \
	  echo "    cargo-deb not found: cargo install cargo-deb"; \
	  cargo install cargo-deb; \
	fi
	@echo "==> deps done"

# ---------------------------------------------------------------------------------------------
# release: publish a GitHub release v$(VERSION) with the .deb (opt-in; pushes a tag).
#   make release            do it
#   make release DRY_RUN=1  print the steps without running them
# Steps: clean tree; tag v$(VERSION) not on origin; cargo test; make deb; annotated tag if missing;
# push the tag; gh release create with the CHANGELOG section of this version (else --generate-notes).
TAG        := v$(VERSION)
NOTES_FILE := target/release-notes-$(TAG).md
REMOTE     ?= origin
# In dry-run mode every step is printed instead of run.
RUN = $(if $(DRY_RUN),@echo "[dry-run] ",)

release: ## Publish a GitHub release v$(VERSION) with the .deb (tests, deb, tag, push tag, gh); DRY_RUN=1 prints only
	@test -z "$(DRY_RUN)" || echo "==> DRY RUN: nothing is run, tagged, pushed or published"
	@test -n "$(VERSION)" || { echo "error: could not read version from Cargo.toml"; exit 1; }
	@echo "==> [1/7] git status must be clean"
	@if test -n "$$(git status --porcelain)"; then echo "error: working tree is not clean:"; git status --short; exit 1; fi
	@echo "    clean"
	@echo "==> [2/7] $(TAG) must not exist on $(REMOTE)"
	@if test -n "$$(git ls-remote --tags $(REMOTE) 'refs/tags/$(TAG)' 'refs/tags/$(TAG)^{}')"; then echo "error: $(TAG) already exists on $(REMOTE)"; exit 1; fi
	@echo "    not on $(REMOTE)"
	@echo "==> [3/7] cargo test"
	$(RUN)$(CARGO) test $(CARGOFLAGS)
	@echo "==> [4/7] make deb"
	$(RUN)$(MAKE) --no-print-directory deb
	@echo "==> [5/7] annotated tag $(TAG)"
	@if git rev-parse -q --verify 'refs/tags/$(TAG)' >/dev/null; then \
	  echo "    local tag $(TAG) exists: reused"; \
	else \
	  $(if $(DRY_RUN),echo "[dry-run] git tag -a $(TAG) -m \"mtgcat $(TAG)\"",git tag -a $(TAG) -m "mtgcat $(TAG)"); \
	fi
	@echo "==> [6/7] push $(TAG)"
	$(RUN)git push $(REMOTE) $(TAG)
	@echo "==> [7/7] gh release create $(TAG)"
	@mkdir -p target
	@awk -v v="$(VERSION)" 'index($$0, "## " v " ") == 1 {p=1; next} p && /^## / {exit} p {if (!started && $$0 ~ /^[[:space:]]*$$/) next; started=1; print}' CHANGELOG.md > $(NOTES_FILE)
	@if test -s $(NOTES_FILE); then \
	  echo "    notes: CHANGELOG.md section $(VERSION) -> $(NOTES_FILE)"; \
	  $(if $(DRY_RUN),echo "[dry-run] gh release create $(TAG) $(DEB_FILE) --title \"mtgcat $(TAG)\" --notes-file $(NOTES_FILE)",gh release create $(TAG) $(DEB_FILE) --title "mtgcat $(TAG)" --notes-file $(NOTES_FILE)); \
	else \
	  echo "    no CHANGELOG.md section for $(VERSION): --generate-notes"; \
	  $(if $(DRY_RUN),echo "[dry-run] gh release create $(TAG) $(DEB_FILE) --title \"mtgcat $(TAG)\" --generate-notes",gh release create $(TAG) $(DEB_FILE) --title "mtgcat $(TAG)" --generate-notes); \
	fi

# ---------------------------------------------------------------------------------------------
# publish: GitHub release for the latest local tag, with the .deb, the release binary
# (mtgcat-linux-<arch>), SHA256SUMS and, if a GPG secret key is available, SHA256SUMS.asc.
# The logic is in scripts/publish.sh. Never creates or pushes a tag.
#   make publish              publish (tag must be on origin already)
#   make publish TAG=v0.0.14  a specific tag
#   make publish DRY_RUN=1    build the assets, print the gh commands instead of running them
#   FORCE=1                   go on despite version mismatch / HEAD not at the tag / dirty files
#   SIGN=0                    no signature
publish: ## GitHub release for the latest local tag (deb, binary, SHA256SUMS); DRY_RUN=1 prints the gh commands
	@scripts/publish.sh $(if $(DRY_RUN),--dry-run)
