# hush

A minimal desktop music player for Navidrome and other Subsonic-compatible servers. hush uses a native Rust/GStreamer playback engine, so audio decoding and ReplayGain do not depend on the WebView.

**Platforms:** Linux and Windows 10/11 (x64). **Status:** active development.

## Features

- Browse artists, albums, songs, playlists, favorites and listening history, with paged library views and server-backed artist search.
- Queue, shuffle, repeat, gapless playback, ReplayGain, and similar-track radio that keeps the queue going.
- Offline downloads with a dedicated library for playing and managing saved tracks.
- Synced lyrics, fullscreen player and local lyrics editor.
- Mini player, system media controls, tray controls and Discord Rich Presence.
- Optional Listen Together sessions through the self-hosted `hush-sync` relay.

## Install

Download the latest release from [GitHub Releases](https://github.com/highimnoah/hush/releases).

- **Linux:** `.deb`, AppImage and Arch package. Install your distribution's GStreamer plugins (base, good, bad, ugly and libav); the AppImage does not bundle GStreamer.
- **Windows:** NSIS installer or portable ZIP. The installer bundles GStreamer; WebView2 is required.

## Develop

Install Node.js 22+, Rust stable, and the native Tauri and GStreamer development dependencies for your platform. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) and your distribution's GStreamer development package documentation.

```bash
npm ci
npm run tauri:dev
```

Run checks:

```bash
npm test
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo test --manifest-path hush-sync/Cargo.toml
```

For Linux release bundles, use `npm run tauri:build:linux`. For Windows, stage GStreamer with `scripts/stage-gstreamer.ps1` before building. See `package.json` for other build scripts.

## Listen Together

Listen Together is optional and requires a running relay. See [`hush-sync/README.md`](./hush-sync/README.md) to run it, then set its URL in **Settings → Listen together**. For remote use, configure TLS and use `wss://`.

## Privacy

Music credentials stay in the native backend and are stored in the OS keyring where available. Audio streams directly from your music server; the Listen Together relay only routes session metadata and playback state.

## More

- [Changelog](./CHANGELOG.md)
- [Releases](https://github.com/highimnoah/hush/releases)
