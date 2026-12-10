#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Ryan Warren
# See LICENSE and NOTICE for details.

# Publish a GitHub release for the latest local tag (called by `make publish`).
#
#   scripts/publish.sh              build the assets, then create or update the GitHub release
#   scripts/publish.sh --dry-run    build the assets and print the gh commands instead of running them
#
# Environment (make passes these):
#   TAG=vX.Y.Z    the tag to publish (default: the newest version tag on the commit that
#                 `git describe --tags --abbrev=0` finds)
#   FORCE=1       go on despite a tag/Cargo.toml version mismatch, HEAD not at the tag, or changed
#                 tracked files (the assets are still built from the working tree)
#   SIGN=0        do not sign SHA256SUMS even if a GPG secret key is available
#   GPG_KEY=ID    sign with this key
#   REMOTE=origin the git remote that must have the tag
#
# Assets in target/release-assets/<TAG>/: the .deb, the release binary as mtgcat-linux-<arch>,
# SHA256SUMS and, when signed, SHA256SUMS.asc. Never creates or pushes tags.

set -euo pipefail

dry_run=0
case "${1:-}" in
  --dry-run) dry_run=1 ;;
  "") ;;
  *) echo "usage: scripts/publish.sh [--dry-run]" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/.."
remote=${REMOTE:-origin}
die() { echo "error: $*" >&2; exit 1; }
warn() { echo "warning: $*" >&2; }
step() { echo "==> $*"; }
# Run a gh command, or print it in a dry run.
gh_cmd() {
  if [[ $dry_run == 1 ]]; then
    printf '[dry-run]'
    printf ' %q' "$@"
    printf '\n'
  else
    "$@"
  fi
}

# --- 1. which tag -----------------------------------------------------------------------
git rev-parse --git-dir >/dev/null 2>&1 || die "not a git repository"
tag=${TAG:-}
if [[ -z $tag ]]; then
  nearest=$(git describe --tags --abbrev=0 2>/dev/null) || die "no local tag found (git describe --tags). Create one first, e.g. git tag v$(awk -F'"' '/^version[[:space:]]*=/ {print $2; exit}' Cargo.toml)"
  at=$(git rev-parse "$nearest^{commit}")
  # several tags on one commit: git describe names one of them; take the highest version
  tag=$(git tag --points-at "$at" | sort -V | tail -n 1)
  [[ $tag == "$nearest" ]] || echo "note: git describe says $nearest, but $tag is on the same commit: using $tag (override with TAG=...)"
fi
git rev-parse -q --verify "refs/tags/$tag" >/dev/null || die "no local tag $tag"
tag_commit=$(git rev-parse "$tag^{commit}")
step "tag $tag ($(git rev-parse --short "$tag_commit"))"

# --- 2. checks --------------------------------------------------------------------------
cargo_version=$(awk -F'"' '/^version[[:space:]]*=/ {print $2; exit}' Cargo.toml)
problems=()
if [[ ${tag#v} != "$cargo_version" ]]; then
  problems+=("tag $tag does not match Cargo.toml version $cargo_version (the .deb and the binary are built as $cargo_version).
       To publish v$cargo_version: git tag v$cargo_version && git push origin v$cargo_version   (then make publish TAG=v$cargo_version)")
fi
head_commit=$(git rev-parse HEAD)
if [[ $head_commit != "$tag_commit" ]]; then
  problems+=("HEAD ($(git rev-parse --short HEAD)) is not the commit of $tag ($(git rev-parse --short "$tag_commit")); the assets would be built from HEAD")
fi
if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
  problems+=("tracked files have uncommitted changes; the assets would not match $tag:
$(git status --short --untracked-files=no | sed 's/^/       /')")
fi
if ((${#problems[@]})); then
  for p in "${problems[@]}"; do
    if [[ ${FORCE:-0} == 1 ]]; then warn "$p (FORCE=1: going on)"; else echo "error: $p" >&2; fi
  done
  [[ ${FORCE:-0} == 1 ]] || die "stopped. Fix the above, or set FORCE=1 to publish anyway"
fi

command -v gh >/dev/null || die "gh (GitHub CLI) not found"
gh auth status >/dev/null 2>&1 || die "gh is not logged in: run gh auth login"

remote_tag=$(git ls-remote --tags "$remote" "refs/tags/$tag" "refs/tags/$tag^{}" | awk '/\^\{\}$/ {p=$1} !/\^\{\}$/ && !l {l=$1} END {print (p ? p : l)}')
if [[ -z $remote_tag ]]; then
  die "$tag is not on $remote. Push it first: git push $remote $tag"
fi
if [[ $remote_tag != "$tag_commit" ]]; then
  msg="$tag on $remote is $(git rev-parse --short "$remote_tag" 2>/dev/null || echo "${remote_tag:0:7}"), locally it is $(git rev-parse --short "$tag_commit"): GitHub would use $remote's commit"
  if [[ ${FORCE:-0} == 1 ]]; then warn "$msg (FORCE=1: going on)"; else die "$msg.
       Check with: git ls-remote --tags $remote $tag ; git rev-parse $tag
       FORCE=1 publishes anyway"; fi
fi

# --- 3. build the assets ----------------------------------------------------------------
assets="target/release-assets/$tag"
rm -rf "$assets"
mkdir -p "$assets"
step "build the Debian package and the release binary"
make --no-print-directory deb >/dev/null
deb="target/debian/mtgcat_${cargo_version}-1_$(dpkg --print-architecture 2>/dev/null || echo amd64).deb"
[[ -f $deb ]] || die "no Debian package $deb"
cp "$deb" "$assets/"
bin_name="mtgcat-linux-$(uname -m)"
cp target/release/mtgcat "$assets/$bin_name"
chmod 755 "$assets/$bin_name"

step "SHA256SUMS"
names=("$(basename "$deb")" "$bin_name")
(cd "$assets" && sha256sum "${names[@]}" > SHA256SUMS && sha256sum -c --quiet SHA256SUMS) || die "checksum verification failed"
sed 's/^/    /' "$assets/SHA256SUMS"
names+=(SHA256SUMS)

step "signature"
if [[ ${SIGN:-1} == 0 ]]; then
  echo "    SIGN=0: SHA256SUMS not signed"
elif [[ -n ${GPG_KEY:-} ]] || gpg --list-secret-keys 2>/dev/null | grep -q '^sec'; then
  key_args=()
  [[ -n ${GPG_KEY:-} ]] && key_args=(--local-user "$GPG_KEY")
  gpg --armor --detach-sign "${key_args[@]}" --output "$assets/SHA256SUMS.asc" --yes "$assets/SHA256SUMS"
  echo "    SHA256SUMS.asc written"
  names+=(SHA256SUMS.asc)
else
  echo "    no GPG secret key (gpg --list-secret-keys is empty): SHA256SUMS not signed"
fi
files=()
for n in "${names[@]}"; do files+=("$assets/$n"); done

# --- 4. release notes -------------------------------------------------------------------
notes="target/release-notes-$tag.md"
version=${tag#v}
awk -v v="$version" 'index($0, "## " v " ") == 1 {p=1; next} p && /^## / {exit} p {if (!started && $0 ~ /^[[:space:]]*$/) next; started=1; print}' CHANGELOG.md > "$notes"

# --- 5. GitHub --------------------------------------------------------------------------
[[ $dry_run == 1 ]] && echo "==> DRY RUN: no gh command is run"
if gh release view "$tag" >/dev/null 2>&1; then
  step "release $tag exists on GitHub: upload the assets (--clobber)"
  gh_cmd gh release upload "$tag" "${files[@]}" --clobber
else
  step "no release $tag on GitHub: create it"
  if [[ -s $notes ]]; then
    echo "    notes: CHANGELOG.md section $version"
    gh_cmd gh release create "$tag" "${files[@]}" --title "$tag" --notes-file "$notes"
  else
    echo "    no CHANGELOG.md section for $version: --generate-notes"
    gh_cmd gh release create "$tag" "${files[@]}" --title "$tag" --generate-notes
  fi
fi
