# hush

A calm desktop music player for Navidrome and other Subsonic-compatible servers. hush uses a native Rust/GStreamer playback engine, so audio decoding and ReplayGain do not depend on the WebView.

**Platforms:** Linux and Windows 10/11 (x64). **Next release:** 0.4.8.

## Features

- Browse artists, albums, songs, playlists, favorites, genres, and listening history, with paged library views and server-backed search.
- Queue, shuffle, repeat, gapless playback, ReplayGain (including Smart Auto), parametric EQ with AutoEQ import and per-device profiles, and similar-track radio.
- Personalized **For You** radio built from local listening history and library metadata. Optional local audio embeddings are experimental and remain opt-in.
- Offline downloads with progress, cancellation, and retry after failure from the Offline downloads view or Settings, plus a dedicated library for playing and managing saved tracks.
- Synced and word-timed lyrics from the server and supported online providers, a local lyrics editor with LRC/TTML import and export, and optional local ML auto-alignment.
- **hush Rewind**, a local year-in-music recap.
- Mini player, fullscreen player, system media controls, tray controls, Discord Rich Presence, and optional Listen Together sessions through the self-hosted `hush-sync` relay.
- **Settings → Diagnostics** checks server connectivity, GStreamer playback components and common decoders, and available audio output devices. Diagnostics are local; a server check contacts only the configured music server.

## Install

Download the latest release from [GitHub Releases](https://github.com/highimnoah/hush/releases).

- **Linux:** `.deb`, AppImage, and Arch package. hush uses the system GStreamer installation; install GStreamer base, good, bad, ugly, and libav plugins, plus an audio output plugin appropriate for your system. If playback fails, open **Settings → Diagnostics** to see which components are missing.
- **Windows:** NSIS installer or portable ZIP. The installer bundles GStreamer; WebView2 is required.

For a first connection, open **Settings → Music server**, enter the full `http://` or `https://` server URL (including any reverse-proxy path), username, and either an API token with its salt or a password. Keep credentials out of the URL. Use **Test connection** before saving. HTTPS is recommended when connecting over an untrusted network.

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
npm run check:bundle
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo test --manifest-path hush-sync/Cargo.toml
```

For Linux release bundles, use `npm run tauri:build:linux`. For Windows, stage GStreamer with `scripts/stage-gstreamer.ps1` before building. See `package.json` for other build scripts.

## Listen Together

Listen Together is optional and requires a running relay. See [`hush-sync/README.md`](./hush-sync/README.md) to run it, then set its URL in **Settings → Listen together**. For remote use, configure TLS and use `wss://`.

## Privacy

Music credentials stay in the native backend and are stored in the OS keyring where available. Audio streams directly from your music server; the Listen Together relay routes session metadata and playback state, never credentials or audio. Listening history, Rewind data, and recommendation inputs are stored locally. Optional audio embeddings are computed locally and are not sent to a hosted model service.

## More

- [Changelog](./CHANGELOG.md)
- [Releases](https://github.com/highimnoah/hush/releases)
