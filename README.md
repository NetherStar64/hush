# hush

A calm desktop music player for Navidrome and other Subsonic-compatible servers. hush uses a native Rust/GStreamer playback engine, so audio decoding and ReplayGain do not depend on the WebView.

**Platforms:** Linux and Windows 10/11 (x64).

## Features

- Browse artists, albums, songs, playlists, favorites, and listening history (plus genre pages linked from albums), with paged library views and server-backed search.
- Navidrome/OpenSubsonic 5-star ratings on track lists, the player bar, album pages, and the song context menu, with optimistic updates and click-again-to-clear.
- Queue, shuffle, repeat, gapless playback, ReplayGain (including Smart Auto), parametric EQ with AutoEQ import and per-device profiles, and similar-track radio.
- Personalized **For You** radio built from local listening history and library metadata. Optional local audio embeddings are experimental and remain opt-in.
- Offline downloads with progress, cancellation, and retry after failure from the Offline downloads view or Settings, plus a dedicated library for playing and managing saved tracks.
- Synced and word-timed lyrics from the server and supported online providers, a local lyrics editor with LRC/TTML import and export, and optional local ML auto-alignment.
- **hush Rewind**, a local year-in-music recap.
- Mini player, fullscreen player with an audio-reactive WebGL2 visualizer (Liquid, Ribbons, Halo, and Horizon presets with live tuning), Battery Eco Mode (Auto/On/Off), system media controls, tray controls, Discord Rich Presence, and optional Listen Together sessions through the self-hosted `hush-sync` relay.
- **Settings → Diagnostics** checks server connectivity, GStreamer playback components and common decoders, and available audio output devices. Diagnostics are local; a server check contacts only the configured music server.
- A rotating `hush.log` in the app log directory records warnings and playback errors (useful on Windows, where release builds have no console). Set `HUSH_LOG=off|error|warn|info|debug|trace` to change verbosity.

## Install

Download the latest release from [GitHub Releases](https://github.com/highimnoah/hush/releases).

- **Linux:** `.deb`, AppImage, and Arch package. hush uses the system GStreamer installation; install GStreamer base, good, bad, ugly, and libav plugins, plus an audio output plugin appropriate for your system. If playback fails, open **Settings → Diagnostics** to see which components are missing.
- **Windows:** NSIS installer or portable ZIP. The installer bundles GStreamer; WebView2 is required.

For a first connection, open **Settings → Music server**, enter the full `http://` or `https://` server URL (including any reverse-proxy path), username, and either an API token with its salt or a password. Keep credentials out of the URL. Use **Test connection** before saving. HTTPS is recommended when connecting over an untrusted network.

## Develop and build locally

Install Node.js 22+, Rust stable, and the native Tauri development dependencies for your platform. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). Linux builds also need GStreamer development libraries and the GStreamer plugins used at runtime; see your distribution's package documentation. Windows builds need the MSVC Rust toolchain, WebView2, and the 64-bit MSVC GStreamer development/runtime package.

Install frontend dependencies, then run the desktop app in development mode:

```bash
npm ci
npm run tauri:dev
```

`npm run build` builds only the frontend; use one of the Tauri/package commands below to build the desktop app.

### Linux

Build both supported Linux bundles (`.deb` and AppImage):

```bash
npm run tauri:build:linux
```

To build only the AppImage:

```bash
npm run tauri:build:appimage
```

The AppImage commands use the project wrapper, so the bundle uses the host's GStreamer, as the `.deb` does. Outputs are under `src-tauri/target/release/bundle/` (`deb/` and/or `appimage/`).

On Arch Linux, build a native pacman package from the current working tree (run as a regular, non-root user):

```bash
bash scripts/build-pacman.sh
```

This requires the Arch `base-devel`, Rust, Node.js/npm, and `pkgconf` packages. The `.pkg.tar.zst` is written to `packaging/arch/`. Alternatively, from that directory, `makepkg -s` builds from the version's source archive.

### Windows

In PowerShell, install the 64-bit MSVC GStreamer development package and `pkg-config`, then point the build at its installation (adjust the path if installed elsewhere). For example, with GStreamer installed at `C:\gstreamer`:

```powershell
$env:GSTREAMER_1_0_ROOT_MSVC_X86_64 = "C:\gstreamer"
$env:PKG_CONFIG_PATH = "C:\gstreamer\lib\pkgconfig"
$env:GST_PLUGIN_PATH = "C:\gstreamer\lib\gstreamer-1.0"
$env:Path = "C:\gstreamer\bin;$env:Path"
./scripts/stage-gstreamer.ps1 -GStreamerRoot C:\gstreamer
npm ci
npm run tauri:build -- --bundles nsis
```

This builds the NSIS installer under `src-tauri/target/release/bundle/nsis/`. The staged GStreamer runtime is bundled with the app; WebView2 is required to run it.

To make the supported portable ZIP as well, use the release binary and staged runtime produced above:

```powershell
$portable = Join-Path $PWD "hush-portable"
New-Item -ItemType Directory -Force $portable | Out-Null
Copy-Item "src-tauri\target\release\hush.exe" $portable
Copy-Item "src-tauri\target\release\*.dll" $portable -ErrorAction SilentlyContinue
Copy-Item "src-tauri\gstreamer-runtime\bin\*" $portable
foreach ($dir in @("lib", "libexec", "etc", "share")) {
  Copy-Item "src-tauri\gstreamer-runtime\$dir" $portable -Recurse
}
Compress-Archive -Path "$portable\*" -DestinationPath "hush-windows-portable.zip" -Force
```

For a portable build on machines without the Visual C++ runtime installed, include the appropriate MSVC runtime DLLs in the ZIP. The release workflow's portable ZIP step shows how it stages those files.

Run checks:

```bash
npm test
npm run build
npm run check:bundle
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo test --manifest-path hush-sync/Cargo.toml
```

## Listen Together

Listen Together is optional and requires a running relay. See [`hush-sync/README.md`](./hush-sync/README.md) to run it, then set its URL in **Settings → Listen together**. If the relay sets `HUSH_SYNC_TOKEN`, enter the same token there (stored in the OS keyring and used for timestamped HMAC-SHA256 request signing so the secret never crosses the wire). For remote use, configure TLS and use `wss://`.

## Privacy

Music credentials stay in the native backend and are stored in the OS keyring where available. Audio streams directly from your music server; the Listen Together relay routes session metadata and playback state, never credentials or audio. Listening history, Rewind data, and recommendation inputs are stored locally. Optional audio embeddings and lyric alignment are computed locally and are not sent to a hosted model service. If **Separate vocals first** is enabled for lyric sync, hush downloads the [HTDemucs CPU model](https://huggingface.co/StemSplitio/htdemucs-onnx) (~316 MB) and, when supported hardware is detected, a [GPU-compatible split model](https://huggingface.co/t4t2k1m/metronitor-htdemucs-coreml) (~174 MB). Separation runs on-device and audio is never uploaded. Windows uses DirectML and Linux can use NVIDIA CUDA with compatible CUDA/cuDNN runtime libraries; if GPU setup or inference fails, hush falls back to CPU. macOS currently uses CPU. Separation may take several minutes and use over 1 GB of RAM, and may not improve timing for every mix. Uncheck it to align against the original audio.

## More

- [Changelog](./CHANGELOG.md)
- [Releases](https://github.com/highimnoah/hush/releases)
