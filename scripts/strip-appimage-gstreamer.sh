#!/usr/bin/env bash
#
# Strip the host multimedia stack from a Tauri AppImage.
#
# hush uses the host's GStreamer on Linux. linuxdeploy still copies
# libgstreamer-1.0.so.0 because hush links it, and Tauri's GTK plugin forces
# libgobject/libgio (and therefore glib) into the AppImage. Mixing those
# libraries with a newer host GStreamer makes the host's plugins fail to load
# (`undefined symbol: g_once_init_leave_pointer` on modern distros).
#
# This script extracts the AppImage, removes the libraries listed in
# scripts/appimage-excluded-libraries.txt plus GIO modules, repacks it with
# appimagetool, and re-signs it for the Tauri updater when
# TAURI_SIGNING_PRIVATE_KEY is set.
#
# Usage:
#   scripts/strip-appimage-gstreamer.sh path/to/hush_*.AppImage

set -euo pipefail

appimage="${1:?usage: $0 path/to/hush_*.AppImage}"
appimage="$(realpath "$appimage")"

if [[ ! -x "$appimage" ]]; then
  echo "error: AppImage is not executable: $appimage" >&2
  exit 1
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Extracting $appimage"
(cd "$tmp" && "$appimage" --appimage-extract >/dev/null)
appdir="$tmp/squashfs-root"

exclude_file="$repo_root/scripts/appimage-excluded-libraries.txt"
mapfile -t patterns < <(grep -v '^[[:space:]]*#' "$exclude_file" | sed '/^[[:space:]]*$/d')
if ((${#patterns[@]} == 0)); then
  echo "error: no exclusion patterns in $exclude_file" >&2
  exit 1
fi

# Remove every library matched by the shared exclusion list.
for pattern in "${patterns[@]}"; do
  find "$appdir/usr/lib" -maxdepth 3 \( -type f -o -type l \) \
    -name "$pattern" -delete
done

# GStreamer plugins/helpers and GIO modules are not libraries; remove them
# explicitly. The AppRun hooks that point at them are removed/cleaned too.
find "$appdir/usr/lib" -maxdepth 3 -type d \
  \( -name 'gstreamer-1.0' -o -name 'gstreamer1.0' -o -path '*/gio/modules' \) \
  -prune -exec rm -rf {} +
rm -f "$appdir"/apprun-hooks/linuxdeploy-plugin-gstreamer.sh
if [[ -f "$appdir/apprun-hooks/linuxdeploy-plugin-gtk.sh" ]]; then
  sed -i '/^export GIO_MODULE_DIR=/d' "$appdir/apprun-hooks/linuxdeploy-plugin-gtk.sh"
fi

# Fail the build if anything we intended to remove survived.
leftovers=()
for pattern in "${patterns[@]}"; do
  while IFS= read -r -d '' file; do
    leftovers+=("$file")
  done < <(find "$appdir/usr/lib" -maxdepth 3 \( -type f -o -type l \) \
    -name "$pattern" -print0)
done
if ((${#leftovers[@]})); then
  echo "error: excluded libraries still present in AppImage:" >&2
  printf '  %s\n' "${leftovers[@]}" >&2
  exit 1
fi
if [[ -e "$appdir/apprun-hooks/linuxdeploy-plugin-gstreamer.sh" ]]; then
  echo "error: GStreamer AppRun hook still present" >&2
  exit 1
fi

# hush must resolve libgstreamer from the host, not from the AppImage.
ldd_out="$(LD_LIBRARY_PATH="$appdir/usr/lib" ldd "$appdir/usr/bin/hush")"
if ! grep -q 'libgstreamer-1.0.so.0 => /' <<<"$ldd_out"; then
  echo "error: hush does not resolve libgstreamer-1.0.so.0 from the host:" >&2
  grep 'libgstreamer' <<<"$ldd_out" >&2 || true
  exit 1
fi
if grep 'libgstreamer-1.0.so.0' <<<"$ldd_out" | grep -Fq "$appdir"; then
  echo "error: hush still resolves libgstreamer from the AppImage" >&2
  exit 1
fi

# Smoke-test the host plugin set through the AppImage's library path. This
# catches the common failure mode where an older bundled lib shadows a host
# GStreamer dependency.
if command -v gst-inspect-1.0 >/dev/null 2>&1; then
  inspect() {
    env \
      -u GST_PLUGIN_SYSTEM_PATH -u GST_PLUGIN_SYSTEM_PATH_1_0 \
      -u GST_PLUGIN_PATH -u GST_PLUGIN_PATH_1_0 \
      -u GST_PLUGIN_SCANNER -u GST_PLUGIN_SCANNER_1_0 \
      -u GIO_MODULE_DIR -u GIO_EXTRA_MODULES \
      LD_LIBRARY_PATH="$appdir/usr/lib" \
      GST_REGISTRY="$tmp/gst-registry.bin" \
      gst-inspect-1.0 "$1" >/dev/null 2>&1
  }

  for factory in \
    playbin souphttpsrc flacdec mpg123audiodec opusdec vorbisdec wavparse \
    rgvolume spectrum level; do
    if ! inspect "$factory"; then
      echo "error: host GStreamer factory '$factory' is not available" >&2
      exit 1
    fi
  done
  if ! inspect pulsesink && ! inspect pipewiresink; then
    echo "error: no host audio sink (pulsesink/pipewiresink) is available" >&2
    exit 1
  fi
else
  echo "warning: gst-inspect-1.0 not found; skipping host plugin smoke test" >&2
fi

# Repack. appimagetool is cached next to Tauri's other tools.
appimagetool="${APPIMAGETOOL:-$HOME/.cache/tauri/appimagetool-x86_64.AppImage}"
if [[ ! -x "$appimagetool" ]]; then
  echo "Downloading appimagetool"
  mkdir -p "$(dirname "$appimagetool")"
  curl -fsSL --retry 3 \
    -o "$appimagetool" \
    https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$appimagetool"
fi

echo "Repacking $appimage"
rm -f "$appimage" "$appimage.sig"
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 \
  "$appimagetool" --no-appstream "$appdir" "$appimage" >/dev/null
chmod +x "$appimage"

# The AppImage changed after Tauri signed it, so regenerate the updater
# signature. tauri-action reads this .sig when it builds latest.json.
if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
  version="$(cd "$repo_root" && node -p "require('./src-tauri/tauri.conf.json').version")"
  echo "Signing $appimage (version $version)"
  (cd "$repo_root" && npx tauri signer sign --app-version "$version" "$appimage")
else
  echo "TAURI_SIGNING_PRIVATE_KEY not set; AppImage left unsigned."
fi

echo "Stripped GStreamer from $appimage"
