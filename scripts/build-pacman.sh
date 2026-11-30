#!/usr/bin/env bash
#
# Build an Arch Linux package (.pkg.tar.zst) for hush.
#
#   scripts/build-pacman.sh [makepkg args...]
#
# The package is built from the current working tree (not from a GitHub tag
# archive), so uncommitted changes are included. Any extra arguments are
# forwarded to makepkg, e.g. `--nocheck` or `-f` (force a rebuild).
#
# Install the result with:
#   sudo pacman -U packaging/arch/hush-<version>-<pkgrel>-x86_64.pkg.tar.zst
#
# The release workflow runs this same script inside an archlinux/base-devel
# container.

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pkgbuild_dir="$repo_root/packaging/arch"

if [[ $EUID -eq 0 ]]; then
  echo "error: makepkg refuses to run as root. Build as a regular user." >&2
  exit 1
fi

for cmd in makepkg tar node; do
  command -v "$cmd" >/dev/null || {
    echo "error: '$cmd' not found (install base-devel, nodejs)." >&2
    exit 1
  }
done

pkgver="$(node -p "require('$repo_root/package.json').version")"
pkgbuild_ver="$(sed -n 's/^pkgver=//p' "$pkgbuild_dir/PKGBUILD" | head -1)"
if [[ "$pkgver" != "$pkgbuild_ver" ]]; then
  echo "error: package.json version ($pkgver) != PKGBUILD pkgver ($pkgbuild_ver)." >&2
  echo "       Run RELEASE_TAG=v$pkgver node scripts/set-version.mjs, or update PKGBUILD." >&2
  exit 1
fi

archive="$pkgbuild_dir/hush-$pkgver.tar.gz"
echo "Creating source archive: $archive"
rm -f "$archive"
tar -C "$repo_root" \
  --exclude=./.git \
  --exclude=./node_modules \
  --exclude=./dist \
  --exclude=./src-tauri/target \
  --exclude=./src-tauri/gen \
  --exclude=./src-tauri/gstreamer-runtime \
  --exclude=./hush-sync/target \
  --exclude=./packaging/arch/src \
  --exclude=./packaging/arch/pkg \
  --exclude='*.pkg.tar.*' \
  --exclude='./packaging/arch/*.tar.gz' \
  --transform "s|^\./|hush-$pkgver/|" \
  -czf "$archive" .

cd "$pkgbuild_dir"
# The tarball above is placed in SRCDEST (the PKGBUILD directory), so makepkg
# uses it instead of downloading the GitHub tag archive.
makepkg -s --noconfirm "$@"

shopt -s nullglob
packages=("$pkgbuild_dir"/hush-"$pkgver"-*.pkg.tar.*)
if ((${#packages[@]} == 0)); then
  echo "error: makepkg did not produce a package." >&2
  exit 1
fi

for package in "${packages[@]}"; do
  echo
  echo "Package: $package"
done
echo
echo "Install with: sudo pacman -U ${packages[0]}"
