#!/usr/bin/env bash
#
# Linux Tauri build wrapper.
#
# Tauri's AppImage bundler runs linuxdeploy, which copies libgstreamer (hush
# links it) and forces libgobject/libgio/glib into the AppImage even when
# `bundleMediaFramework` is false. That creates a hybrid AppImage: bundled old
# GStreamer/glib, host plugins, which breaks playback on modern distros.
#
# This wrapper excludes those libraries from linuxdeploy, runs the normal Tauri
# build, and then strips any leftovers from the generated AppImage. It is used
# by the Linux release job (via tauri-action's tauriScript) and can be used
# locally:
#
#   npm run tauri:build:linux
#   scripts/build-appimage.sh build --bundles appimage
#
# The resulting AppImage uses the host's GStreamer, just like the .deb.

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

# linuxdeploy reads this environment variable (semicolon-separated globs).
# Keep GStreamer, GLib/GObject/GIO and their shared dependency stack out of
# the AppImage; the host provides them.
exclude_file="$repo_root/scripts/appimage-excluded-libraries.txt"
if [[ -z "${LINUXDEPLOY_EXCLUDED_LIBRARIES:-}" ]]; then
  LINUXDEPLOY_EXCLUDED_LIBRARIES="$(grep -v '^[[:space:]]*#' "$exclude_file" | sed '/^[[:space:]]*$/d' | paste -sd';' -)"
fi
export LINUXDEPLOY_EXCLUDED_LIBRARIES
echo "LINUXDEPLOY_EXCLUDED_LIBRARIES=$LINUXDEPLOY_EXCLUDED_LIBRARIES"

# Do not reuse an AppDir from an older build (possibly containing a bundled
# GStreamer runtime). This also keeps the release artifact deterministic.
rm -rf src-tauri/target/release/bundle

tauri_args=("$@")
if [[ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
  # createUpdaterArtifacts requires a private key. Local builds without the
  # release key should still produce an AppImage; CI has the key and signs.
  tauri_args+=(-c '{"bundle":{"createUpdaterArtifacts":false}}')
fi

npx tauri "${tauri_args[@]}"

shopt -s nullglob
appimages=(src-tauri/target/release/bundle/appimage/*.AppImage)
if ((${#appimages[@]} == 0)); then
  echo "No AppImage was produced; nothing to strip."
  exit 0
fi

for appimage in "${appimages[@]}"; do
  bash scripts/strip-appimage-gstreamer.sh "$appimage"
done
