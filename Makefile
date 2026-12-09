# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# mtgcat: build, install and package. Nothing else.
#
# This Makefile never edits the system: no sudo, no apt, no usermod, no udev,
# no config changes, no tool installs. `make install` copies files under
# $(DESTDIR)$(PREFIX) and nothing more. Missing tools are reported, not fixed.
#
#   make                      help
#   make build | release      debug / optimized build
#   make test                 cargo test
#   make install              install to $(PREFIX) (default ~/.local)
#   make install PREFIX=/usr DESTDIR=/tmp/stage     staged install
#   make uninstall            remove what install put there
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
.PHONY: help check-cargo build release test install uninstall deb deb-cargo-deb deb-dpkg-deb clean

help: ## Show this help
	@echo "$(NAME) $(VERSION)"
	@echo
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z0-9_-]+:.*## / {printf "  %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)
	@echo
	@echo "Variables: PREFIX=$(PREFIX) DESTDIR=$(DESTDIR) DEB_TOOL=$(DEB_TOOL) (deb uses $(DEB_BACKEND))"

check-cargo:
	@test -f Cargo.toml || { echo "error: no Cargo.toml here yet (this repo is still at the plan stage)"; exit 1; }
	@command -v $(CARGO) >/dev/null || { echo "error: $(CARGO) not found (rustup toolchain expected in ~/.cargo/bin)"; exit 1; }

build: check-cargo ## Debug build
	$(CARGO) build $(CARGOFLAGS)

release: check-cargo ## Optimized build: target/release/mtgcat
	$(CARGO) build --release $(CARGOFLAGS)

test: check-cargo ## Run the test suite (no camera, no network needed)
	$(CARGO) test $(CARGOFLAGS)

install: release ## Install to $(DESTDIR)$(PREFIX) (default ~/.local)
	install -Dm755 $(BIN) $(DESTDIR)$(BINDIR)/$(NAME)
	test ! -f $(MAN_SRC) || install -Dm644 $(MAN_SRC) $(DESTDIR)$(MANDIR)/man1/$(NAME).1
	test ! -f $(DOC_SRC) || install -Dm644 $(DOC_SRC) $(DESTDIR)$(DOCDIR)/README.md
	test ! -f LICENSE || install -Dm644 LICENSE $(DESTDIR)$(DOCDIR)/LICENSE
	test ! -f NOTICE || install -Dm644 NOTICE $(DESTDIR)$(DOCDIR)/NOTICE

uninstall: ## Remove what `make install` installed (cached card data in the user's data dir is kept)
	rm -f $(DESTDIR)$(BINDIR)/$(NAME)
	rm -f $(DESTDIR)$(MANDIR)/man1/$(NAME).1
	rm -f $(DESTDIR)$(DOCDIR)/README.md
	rm -f $(DESTDIR)$(DOCDIR)/LICENSE $(DESTDIR)$(DOCDIR)/NOTICE
	-rmdir $(DESTDIR)$(DOCDIR) 2>/dev/null

deb: deb-$(DEB_BACKEND) ## Debian package: target/debian/mtgcat_<version>-1_<arch>.deb
	@echo
	@ls -l $(DEB_FILE)

# Preferred: cargo-deb. Assets, Depends ("$$auto, tesseract-ocr-eng"), man page and
# version all come from Cargo.toml [package.metadata.deb].
deb-cargo-deb: check-cargo
	$(CARGO) deb $(CARGOFLAGS)

# Fallback when cargo-deb is not installed: stage with `make install`, write
# DEBIAN/control, build with dpkg-deb. Needs only dpkg-deb (dpkg).
deb-dpkg-deb: check-cargo release
	@test -n "$(VERSION)" || { echo "error: could not read version from Cargo.toml"; exit 1; }
	rm -rf $(DEB_STAGE)
	$(MAKE) --no-print-directory install DESTDIR=$(CURDIR)/$(DEB_STAGE) PREFIX=/usr
	install -d $(DEB_STAGE)/DEBIAN
	printf '%s\n' \
	  "Package: $(NAME)" \
	  "Version: $(VERSION)-$(DEB_REV)" \
	  "Architecture: $(DEB_ARCH)" \
	  "Maintainer: $(DEB_MAINTAINER)" \
	  "Section: utils" \
	  "Priority: optional" \
	  "Installed-Size: $$(du -sk $(DEB_STAGE)/usr | cut -f1)" \
	  "Depends: $(DEB_DEPENDS)" \
	  "Description: $(DEB_DESC)" \
	  > $(DEB_STAGE)/DEBIAN/control
	dpkg-deb --root-owner-group --build $(DEB_STAGE) $(DEB_FILE)

clean: ## Remove build output (cargo clean); installed files and card data are untouched
	@if test -f Cargo.toml && command -v $(CARGO) >/dev/null; then $(CARGO) clean; else rm -rf target; fi
