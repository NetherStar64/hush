# hush

**hush** is a calm, minimal desktop music player for [Navidrome](https://www.navidrome.org/) and any Subsonic-compatible server. It pairs a Tauri v2 shell with a native Rust audio pipeline (GStreamer), so playback quality and ReplayGain do not depend on the WebView.

The visual language is a flat, dark gothic-greyscale theme with off-white text, monochrome accents, and **no gradients** (aside from the optional fullscreen ambient lyrics backdrop). Typography is self-hosted Montserrat. The app name is always written lowercase: **hush**.

---

## Features

- Browse your library: Home, Artists, Albums, Songs, Playlists, Liked, and genre detail pages; each list has its own search/filter bar (Artists and Playlists filter locally, Albums and Songs search the server).
- Command Palette (`Ctrl+K` / `Cmd+K` or the titlebar search pill) for quick navigation, searching tracks/albums/artists, and triggering playback actions.
- Back buttons on album, artist, playlist, genre and lyrics-editor pages: in-app navigation returns to the previous view, while deep links fall back to the parent list.
- Album pages end with "More by {artist}" and "More {genre} albums" shelves (current album and duplicates excluded, empty shelves hidden).
- Full transport: play, pause, stop/clear, next, previous, seek, volume, mute.
- Scroll-wheel volume control (5% per step) with a transient percentage readout in the player bar.
- Audio output device selection in Settings.
- Queue management: play next, add to queue, remove, drag-to-reorder, clear, save as playlist.
- Offline downloads: save individual tracks or albums for playback without a network, with per-track progress and storage management in Settings.
- Shuffle and repeat (off / all / one), plus automatic Subsonic scrobbling (now-playing and played submissions).
- Native GStreamer playback: FLAC, MP3, AAC/M4A, Opus, Ogg Vorbis, WAV (ALAC with `gst-libav`).
- Gapless album playback (next track preloaded in Rust) with an optional short fade between tracks.
- Linux and Windows 10/11 x64 builds; the Windows installer bundles the GStreamer runtime.
- Borderless, theme-matched window controls (minimize, maximize/restore, close) in the titlebar and the fullscreen view, with drag and double-click-to-maximize support.
- Automatic update checks (opt-out) for the Windows installer and the Linux AppImage, with in-app download progress and restart-to-apply.
- ReplayGain: Off / Track / Album, applied with GStreamer `rgvolume`, optional pre-amp.
- Configurable seek bar style in Settings: **Normal** (default) or **Waveform**. In waveform mode, peaks are generated from the audio you play (a zero-bandwidth playthrough probe) plus a background analyser, persisted across restarts, and filled in progressively; hovering highlights the bars up to the skip target and shows the target time.
- Fullscreen ambient lyrics view with a configurable blurred artwork backdrop (vividness, motion speed, dithering), optional auto-hiding chrome, a spectrum visualizer, and inline playback controls.
- Click the player bar title to open the current track's album and scroll directly to the playing song.
- Live 5-bar spectrum visualizer next to the active track in every list, driven by the GStreamer audio pipeline.
- Synced (word/syllable and line) or plain lyrics from **LyricsPlus**, the music server (OpenSubsonic `getLyricsBySongId`), or **LRCLIB**, with duet alignment, background vocals, optional interlude dots, click-to-seek lines, and a unified source dropdown in both the fullscreen view and editor.
- Local lyrics layer and editor: tap-sync lines or word/syllable timings, nudge/distribute timings, import and export `.lrc` and `.ttml` files, and manage edited tracks (plus the currently playing track) from the Lyrics view. Local lyrics always take priority in Auto mode.
- Track quality information (format, bit depth, sample rate, bitrate) in the player bar, plus an explicit-content badge.
- Artist pictures in artist cards and the artist page: server-provided images first, then an automatic, locally cached Deezer lookup with an iTunes fallback (can be limited to server-only or turned off in Settings).
- Favorites for songs (heart in track lists) and albums (hero + card).
- Playlist editing: create, rename, delete, add/remove songs, and drag-to-reorder.
- Resume session: the queue, track, position, shuffle and repeat state are restored on launch (optionally auto-resuming playback).
- Library metadata is cached locally, so the last known artists/albums/songs appear immediately after relaunch while the server refreshes in the background.
- Home shelves for recently added/played, most played, starred albums and a Continue listening card.
- **hush Rewind** — a private, local year-in-music recap (in the spirit of Spotify Wrapped / Apple Music Replay): total listening time, top artists, tracks and albums, genre and listening-rhythm charts, streaks, a copyable summary, and a year picker. History is stored on-device and can be reset from the Rewind page.
- Discord Rich Presence (Listening), hidden on pause/stop, with customizable templates, an optional album-art cover (proxied without credentials via `hush-sync`), and a progress timeline.
- **Listen together** — browse live sessions on your relay or share a 6-character code, keep playback in sync with friends on the same Navidrome server via the self-hosted `hush-sync` relay, with private sessions, optional collaborative guest queueing, live emoji reactions, host handoff ("Make DJ"), kick moderation, and guest local pause.
- MPRIS desktop integration (media keys + desktop media controls) on Linux; System Media Transport Controls (media overlay + hardware keys) on Windows.
- System tray with Play/Pause, Next, Previous, Show and Quit.
- Compact always-on-top mini player window, available from the player bar and command palette.
- Volume and window size restored between launches.
- Settings persisted between restarts, with a comfortable UI scale.
- Loading, empty and error states throughout; keyboard-accessible controls.

---

## Architecture

```
┌──────────────────────────────  React (WebView)  ─────────────────────────────┐
│  Views: Home · Together · Artists · Albums · Songs · Playlists · Liked · …   │
│  Zustand: player · library · session · settings · lyrics · offline · …       │
│  lib/ipc.ts — typed invoke() wrappers + event subscriptions                  │
└──────────────▲───────────────────────────────┬───────────────────────────────┘
      commands (invoke)                events (player://state, position, …)
┌──────────────┴───────────────────────────────▼───────────────────────────────┐
│  Rust core                                                                   │
│  ├─ config.rs        settings persistence (atomic JSON write)                │
│  ├─ secrets.rs       OS keyring + private local fallback                     │
│  ├─ artist_images.rs artist artwork providers + disk cache (hushimg://)      │
│  ├─ lyrics.rs        local LRC/TTML storage, parser and serializer           │
│  ├─ ttml.rs          TTML word/syllable lyrics parser and writer             │
│  ├─ lyricsplus.rs    LyricsPlus word/syllable lyrics provider + cache        │
│  ├─ lrclib.rs        LRCLIB lyrics provider + session cache                  │
│  ├─ session_state.rs resumable queue/position snapshot (atomic JSON)         │
│  ├─ rewind.rs        local listening history + annual Rewind aggregation     │
│  ├─ server/          MusicServer trait + SubsonicClient (reqwest + rustls)   │
│  ├─ player/engine.rs playbin (audio-filter: tee → rg → fade → volume;        │
│  │                   waveform probe tap; gapless preload, fades, levels)     │
│  ├─ discord.rs       discord-rich-presence IPC (dedicated thread)            │
│  ├─ mpris/           MPRIS on Linux, SMTC on Windows, no-op stub elsewhere   │
│  ├─ session/         Listen Together: WebSocket client + clock sync          │
│  ├─ tray.rs          system tray menu                                        │
│  └─ commands.rs      thin Tauri command layer with friendly errors           │
└──────────────────────────────────────────────────────────────────────────────┘
        │ Subsonic REST                             │ authenticated stream URL
        ▼                                           ▼
   Navidrome / Subsonic                    GStreamer → PipeWire / Pulse / ALSA
```

Listen Together is optional and additive: hush instances connect to a tiny self-hosted WebSocket relay (`hush-sync/`) and exchange only playback state (track, position, play/pause, clock pings, optional queue additions and reactions). Audio still streams directly from each listener's own Navidrome.

### Frontend / backend split

- The **Rust backend** owns credentials, the Subsonic client, audio decoding, ReplayGain, gapless preloading, fades, Discord, media controls (MPRIS/SMTC) and the Listen Together session client. Credentials never reach JavaScript.
- The **React frontend** owns the queue, shuffle/repeat ordering, views and transport intent. It drives Rust with commands and listens to events; it also serializes the queue to `player-session.json` for resume.
- Native surfaces (tray, MPRIS/SMTC media keys) emit a `hush://command` event that the frontend translates into the same store actions, keeping a single source of truth for the queue.
- In a Listen Together session, the host forwards `player://state`/`player://position`; guests estimate the host clock and apply the shared state through the same player commands.

---

## Recommended libraries and why

| Area | Choice | Rationale |
| --- | --- | --- |
| Shell | **Tauri v2** | Small binaries, Rust backend, native WebView, minimal permissions. |
| UI | **React 19 + TypeScript + Vite** | Fast iteration, strong typing, small runtime. |
| State | **Zustand** | Tiny, no boilerplate, ideal for a player + queue store. |
| Styling | **CSS Modules + CSS variables** | Zero-runtime, scoped styles, design tokens drive the flat theme. |
| Font | **`@fontsource-variable/montserrat`** | Self-hosted/bundled, one variable file for every weight. |
| Icons | **`lucide-react`** | MIT, tree-shakeable, matches the minimal aesthetic. |
| Routing | **`react-router-dom` (HashRouter)** | Cheap client routing that is safe under Tauri’s custom protocol. |
| Audio | **GStreamer (`gstreamer` crate)** | Native decoding for all required formats, real ReplayGain via `rgvolume`, HTTP streaming through `souphttpsrc`. |
| HTTP | **`reqwest` (rustls)** | Async, no OpenSSL coupling, works cleanly with Navidrome HTTPS. |
| Discord | **`discord-rich-presence`** | Simple IPC client, supports the “Listening” activity type. |
| Media keys | **`mpris-server`** (Linux) · **`souvlaki`** (Windows) | MPRIS on Linux and System Media Transport Controls on Windows. Target-scoped so D-Bus and WinRT stay out of the other platform builds. |
| Listen Together | **`tokio-tungstenite` + `hush-sync`** | Small JSON WebSocket protocol and a self-hosted relay; keeps the feature private and free. |

---

## Project structure

```
hush/
├── index.html
├── package.json
├── vite.config.ts
├── tsconfig.json
├── src/
│   ├── main.tsx                 # entry; chooses App or MiniApp
│   ├── App.tsx                  # shell, routing, event wiring, shortcuts
│   ├── MiniApp.tsx              # compact mini-player window
│   ├── components/
│   │   ├── TitleBar.tsx · Sidebar.tsx · PlayerBar.tsx · NowPlaying.tsx (fullscreen) · QueuePanel.tsx
│   │   ├── library/             TrackList · AlbumCard · ArtistCard · PlaylistCard
│   │   ├── lyrics/              LyricsSourceMenu · WordTimingEditor
│   │   └── ui/                  AmbientBackdrop · Artwork · ArtistAvatar · AsyncContent ·
│   │                            CommandPalette · Dialog · EmptyState · ErrorState · ExplicitBadge ·
│   │                            JamReactions · LyricsPanel · Modal · NotConfigured · Slider ·
│   │                            SongContextMenu · Switch · TimelineSeek · ToastHost · UpdateDialog ·
│   │                            ViewSearchBar · VolumeControl · WaveformSeek · WindowControls ·
│   │                            WindowResizeHandles
│   ├── views/                   Home · Together · Artists · Artist · Albums · Album · Songs · Genre ·
│   │                            Playlists · Playlist · Liked · Lyrics · LyricsEditor · Settings (+ settings/*)
│   ├── store/                   player.ts · library.ts · lyrics.ts · session.ts · settings.ts ·
│   │                            offline.ts · updater.ts · contextMenu.ts · toast.ts
│   ├── lib/                     ipc.ts · types.ts · cache.ts · cubicBezier.ts · format.ts · hooks.ts ·
│   │                            lyrics.ts · lyricsEngine.ts · queue.ts · scrobble.ts · spectrum.ts ·
│   │                            spring.ts · track.ts · useAsync.ts · usePresence.ts
│   └── styles/                  tokens.css · global.css · *.module.css
├── hush-sync/                   # self-hosted Listen Together relay
│   ├── Cargo.toml · Dockerfile · README.md
│   ├── protocol/                # shared wire types (hush-session-protocol)
│   └── src/                     # main.rs (rooms, presence, cover proxy, /health) · updater.rs
├── scripts/
│   ├── set-version.mjs          # sync version from a release tag
│   ├── build-appimage.sh        # Linux build wrapper; keeps GStreamer out of the AppImage
│   ├── strip-appimage-gstreamer.sh  # strip/repack/re-sign the AppImage
│   ├── appimage-excluded-libraries.txt  # host multimedia libraries not bundled
│   ├── stage-gstreamer.ps1      # stage the Windows GStreamer runtime
│   └── build-pacman.sh          # build the Arch Linux .pkg.tar.zst with makepkg
├── packaging/arch/PKGBUILD      # Arch Linux package definition
├── .github/workflows/           # ci.yml · release.yml
└── src-tauri/
    ├── Cargo.toml · tauri.conf.json · tauri.windows.conf.json
    ├── capabilities/default.json · icons/
    ├── gstreamer-runtime/       # Windows runtime staging (binaries gitignored)
    └── src/
        ├── main.rs · lib.rs · commands.rs · config.rs · secrets.rs · error.rs · events.rs · playback.rs
        ├── artist_images.rs  (artist artwork providers, disk cache, hushimg:// handler)
        ├── lyrics.rs  (local .lrc/.ttml parser, storage and export helpers)
        ├── ttml.rs  (TTML word/syllable parser and serializer)
        ├── lyricsplus.rs  (LyricsPlus word/syllable lyrics provider with session cache)
        ├── lrclib.rs  (LRCLIB lyrics provider with session cache)
        ├── session_state.rs  (resumable queue/position snapshot)
        ├── rewind.rs  (local listening history + annual Rewind aggregation)
        ├── offline.rs  (offline download index and local playback paths)
        ├── server/  mod.rs (trait) · subsonic.rs · types.rs
        ├── player/  mod.rs · engine.rs · waveform.rs
        ├── session/  mod.rs · service.rs
        ├── mpris/   mod.rs · linux.rs · windows.rs · stub.rs
        └── discord.rs · tray.rs
```

---

## App icon

The icon set is generated from `hush.png` at the repository root:

```bash
npx tauri icon hush.png
```

This regenerates `src-tauri/icons/` (desktop PNG/ICO/ICNS plus mobile assets). hush also sets the window and tray icons from the embedded PNGs at runtime.

> On KDE Wayland in `tauri dev`, KWin resolves the window-decoration icon through a desktop entry (e.g. a hidden `~/.local/share/applications/hush.desktop` with `NoDisplay=true`, pointing at `src-tauri/icons/128x128.png` and `StartupWMClass=hush`). Production bundles ship their own desktop entry and hicolor icons.

---

## Prerequisites

- Node.js 22+ and npm
- Rust stable + Cargo
- GStreamer 1.24+ (base, good, bad, ugly). Install `gst-libav` for ALAC.
- GStreamer development headers (required to compile the `gstreamer` crate).
- PipeWire, PulseAudio or ALSA for audio output

### Linux (primary target)

- GTK 3 and WebKitGTK 4.1 development packages
- `libappindicator`/`libayatana-appindicator` for the system tray

### Arch Linux

```bash
sudo pacman -S --needed base-devel curl wget file openssl \
  gtk3 webkit2gtk-4.1 librsvg \
  libappindicator-gtk3 \
  gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav
```

### Debian / Ubuntu

```bash
sudo apt install build-essential curl file libssl-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev librsvg2-dev \
  libayatana-appindicator3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav
```

### Fedora

```bash
sudo dnf install gcc gcc-c++ make curl file openssl-devel \
  gtk3-devel webkit2gtk4.1-devel librsvg2-devel \
  libappindicator-gtk3-devel \
  gstreamer1-devel gstreamer1-plugins-base-devel \
  gstreamer1-plugins-base gstreamer1-plugins-good \
  gstreamer1-plugins-bad-free gstreamer1-plugins-ugly gstreamer1-libav
```

> Codec availability can be verified with `gst-inspect-1.0 flacdec`, `opusdec`, `mpg123audiodec`, `faad`, `avdec_alac`, etc.

### Windows 10/11 (x64)

- Visual Studio Build Tools with the **Desktop development with C++** workload.
- Rust stable with the MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`).
- The official [GStreamer MSVC x86_64 installer](https://gstreamer.freedesktop.org/download/#windows), using the **runtime and development** installation type. Install it to a short path such as `C:\gstreamer` and add `C:\gstreamer\bin` to `PATH`.
- `pkg-config`. The GStreamer development package usually includes it; otherwise install it with `choco install pkgconfiglite`.
- WebView2 (preinstalled on current Windows 10/11; the Tauri installer can bootstrap it).

Stage the GStreamer runtime so it is bundled next to `hush.exe`, then build:

```powershell
./scripts/stage-gstreamer.ps1 -GStreamerRoot C:\gstreamer
npm install
npm run tauri build -- --bundles nsis
```

`src-tauri/tauri.windows.conf.json` bundles the staged runtime DLLs, plugins, GIO TLS modules, plugin scanner and CA bundle. At startup hush points GStreamer at those files, so end users do not need a separate GStreamer install. `npm run tauri dev` can use the system GStreamer installation instead.

---

## Setup and run

```bash
# 1. install frontend dependencies
npm install

# 2. run the frontend and Rust test suites
npm test
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo test --manifest-path hush-sync/Cargo.toml

# 3. run in development (starts Vite + the Tauri app)
npm run tauri dev
```

For Listen Together, run the self-hosted relay in a separate terminal:

```bash
cd hush-sync
cargo run --release
# listening on 0.0.0.0:8787
```

The app defaults to `ws://127.0.0.1:8787`; change it in **Settings → Listen together**. `hush-sync` also includes a `/health` endpoint and a built-in GitHub Releases self-updater (`--update` or `HUSH_SYNC_AUTO_UPDATE=1`) — see [`hush-sync/README.md`](./hush-sync/README.md).

### Production build

```bash
npm run tauri build
```

For Linux release builds, use the wrapper instead of calling Tauri directly:

```bash
npm run tauri:build:linux
```

It runs `tauri build` and then strips GStreamer, GLib/GObject/GIO, ORC and their shared dependency stack from the AppImage so it uses the host's GStreamer, like the `.deb`. The exclusion list lives in `scripts/appimage-excluded-libraries.txt`. Calling `tauri build` directly on Linux produces a hybrid AppImage (bundled old GStreamer/glib plus host plugins) that can fail to play audio on modern distros.

Bundles land in `src-tauri/target/release/bundle/` (`.deb`, `.rpm`, `.AppImage`, etc., depending on the tooling available).

### Arch Linux package (pacman)

Tauri has no native pacman bundler, so the Arch package is produced with `makepkg`
from `packaging/arch/PKGBUILD`:

```bash
bash scripts/build-pacman.sh          # builds packaging/arch/hush-<version>-1-x86_64.pkg.tar.zst
sudo pacman -U packaging/arch/hush-*.pkg.tar.zst
```

The script archives the current working tree, drops it next to the `PKGBUILD`
(so `makepkg` uses it instead of downloading the GitHub tag archive), and runs
`makepkg -s`. The result is a normal pacman package: files in `/usr/bin` and
`/usr/share`, dependencies resolved by pacman, no bundler runtime, host
GStreamer. Removing it with `pacman -R hush` leaves settings in
`~/.config/app.hush.desktop` untouched.

The release workflow builds the same package in an `archlinux:base-devel`
container and attaches `hush-<version>-1-x86_64.pkg.tar.zst` to the GitHub
release, so Arch users can install it without a toolchain:

```bash
sudo pacman -U hush-0.4.0-1-x86_64.pkg.tar.zst
```

Note: pacman packages are `.pkg.tar.zst` archives; there is no `.pacman` file
format. The in-app updater stays disabled for this build (it only applies to the
AppImage and the Windows installer), so update it with `pacman -U` on each
release. Running `makepkg` on the `PKGBUILD` directly (e.g. from the AUR)
downloads `https://github.com/highimnoah/hush/archive/refs/tags/v<version>.tar.gz`
instead and needs the `base-devel`, `nodejs`, `npm` and `rust` packages; note
that it fetches npm and cargo dependencies during `build()`, which AUR build
servers do not allow.

The Linux **AppImage**, `.deb` and Arch package all use the host's GStreamer packages. Install `gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav gstreamer1.0-pulseaudio` on Debian/Ubuntu, or `gstreamer gst-plugins-good gst-plugins-bad gst-libav` on Arch.

The desktop identifier is `app.hush.desktop`, so the config file lives at:

```
~/.config/app.hush.desktop/settings.json         # Linux
~/.config/app.hush.desktop/player-session.json   # Linux (resume queue)
~/.config/app.hush.desktop/waveforms.json        # Linux (cached waveforms)
~/.config/app.hush.desktop/secrets.json          # Linux (fallback when no keyring)
~/.local/share/app.hush.desktop/offline/         # Linux (offline downloads)
%APPDATA%\app.hush.desktop\settings.json         # Windows
%APPDATA%\app.hush.desktop\player-session.json   # Windows (resume queue)
%APPDATA%\app.hush.desktop\waveforms.json        # Windows (cached waveforms)
%APPDATA%\app.hush.desktop\secrets.json          # Windows (fallback when no keyring)
%APPDATA%\app.hush.desktop\offline\              # Windows (offline downloads)
```

Waveforms are collected from the audio being played (no second download) and from a background analyser, then reduced to 240 peak bars per track. Up to 2,000 tracks are kept and written atomically, so a track you have played once shows its waveform instantly — even after a restart.

### CI & Releases

- `.github/workflows/ci.yml` runs frontend tests/build (`npm test`, `npm run build`) and Rust formatting, clippy, and unit tests for both `src-tauri` and `hush-sync` on pushes and pull requests.
- `.github/workflows/release.yml` builds and publishes:
  - **Linux:** `.deb` + `.AppImage` on Ubuntu 22.04, plus an Arch Linux `.pkg.tar.zst` built in an `archlinux:base-devel` container.
  - **Windows:** NSIS `.exe` installer + a portable `.zip`, with the GStreamer runtime bundled.
  - **Relay:** a Linux x86_64 `hush-sync` binary (with SHA-256 checksum).

Push a semver tag to trigger a release:

```bash
git tag v0.4.0
git push origin v0.4.0
```

The workflow derives the app version from the tag (dropping the leading `v`), creates a **draft** GitHub release and attaches the artifacts. Review the draft, then publish it. For a manual run, use **Actions → Release → Run workflow** and enter an existing tag.

Windows builds are unsigned, so SmartScreen may warn on first launch. Code signing can be added later through the Tauri Windows signing options.

### Updater signing

App updates are signed with a minisign key. The **public** key lives in
`src-tauri/tauri.conf.json` under `plugins.updater.pubkey`. The **private** key
must be stored in the repository secrets:

- `TAURI_SIGNING_PRIVATE_KEY` — the contents of the private key file
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — its password, or empty if it has none

To rotate the keypair, generate a new pair and update both the public key in `tauri.conf.json` and the repository secret (existing installs will need one manual update):

```bash
npx tauri signer generate -w ~/.tauri/hush.key
```

Then add the **private** key to the repository:

- GitHub → **Settings → Secrets and variables → Actions → New repository secret**
- Name: `TAURI_SIGNING_PRIVATE_KEY`
- Value: the entire contents of `~/.tauri/hush.key`

If the generated key has no password, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` can
be left unset. Keep the private key safe: losing it means existing installs can
no longer verify or apply updates.

Local production builds also need the key exported:

```bash
export TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.tauri/hush.key)"
npm run tauri build
```

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$HOME\.tauri\hush.key" -Raw
npm run tauri build
```

If you only need a local binary and not installers, use
`npm run tauri build -- --no-bundle` (this skips bundling and signing).

**“Missing comment in secret key”** means the secret is not the private key
file. `~/.tauri/hush.key` is one long base64 line (~348 characters). Do **not**
use `~/.tauri/hush.key.pub` (~152 characters), a file path, or only the decoded
payload. The release workflow validates the secret before building and fails
with a clear message if it is malformed. Leave `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
unset if the key has no password. After fixing the secret, re-run the failed
workflow; the `.sig` files and `latest.json` will be attached to the draft release.

`tauri-action` writes the `.sig` files and
`latest.json` into the release. Draft releases are invisible to the updater,
so **publishing the draft is the rollout step**. The app checks:

```
https://github.com/highimnoah/hush/releases/latest/download/latest.json
```

Automatic updates work for the Windows NSIS installer and the Linux AppImage.
The `.deb` and Arch packages are updated manually from GitHub Releases. The first release
that contains the updater must itself be installed by hand; every release
after that can self-update.

---

## Configuration

Everything is editable in **Settings**. A representative `settings.json`:

```json
{
  "serverUrl": "https://music.example.com",
  "username": "you",
  "salt": "REPLACE_WITH_SALT",
  "serverName": "Home",
  "replaygain": "album",
  "replaygainPreamp": 0,
  "volume": 0.8,
  "muted": false,
  "audioDevice": "",
  "resumePlayback": false,
  "transitionMode": "gapless",
  "fadeSeconds": 3,
  "timelineStyle": "normal",
  "lyricsProvider": "auto",
  "lyricsInterludeDots": true,
  "fullscreenAutoHideChrome": true,
  "fullscreenAutoHideSeconds": 5,
  "ambientVividness": 1,
  "ambientSpeed": 1,
  "ambientDither": true,
  "discordEnabled": true,
  "discordClientId": "1573866319844212849",
  "discordDetails": "{title}",
  "discordState": "by {artist}",
  "discordLargeImage": "hush",
  "discordTimestamps": true,
  "discordUseCover": true,
  "artistImages": "auto",
  "autoUpdate": true,
  "sessionName": "you",
  "sessionRelayUrl": "ws://127.0.0.1:8787",
  "windowWidth": 1280,
  "windowHeight": 840,
  "windowMaximized": false
}
```

### Authentication

- **API token (preferred):** paste the token and salt generated by Navidrome. hush sends Subsonic `t` + `s` parameters.
- **Password:** if no token is set, hush sends the Subsonic `p` parameter.

Credentials are stored in the OS keyring (Windows Credential Manager, macOS Keychain, or Linux Secret Service). If the keyring is unavailable, hush falls back to a private `secrets.json` file next to the settings file (mode `0600` on Unix) and logs a warning. Credentials are never sent to the WebView; the frontend only sees `hasToken` / `hasPassword` flags. Prefer a token and keep the fallback file private.

### Artist images

Artist pictures are resolved in this order:

1. `artistImageUrl` from your server (Navidrome sends one when the artist folder has an image).
2. A **Deezer** artist search (no API key; the result must match the artist name).
3. An **iTunes** album-art lookup as a fallback (upscaled to 600×600).

Downloads happen in Rust and are cached under the app cache directory
(`artist-images/`, with a small `index.json`). The WebView loads cached images
through the `hushimg://` protocol, so they work offline. Misses are cached for
a week to avoid re-querying obscure artists. Settings → Artist images switches
between **Off**, **Server** (no external lookups) and **Automatic** (default),
and can clear the cache; only artist names are sent to the providers.

---

## Offline downloads

- Use the context menu on any song and choose **Download for offline**, or use **Download** on an album page to save all its tracks.
- Downloads are stored in `<app data>/offline/` with a JSON index. The player prefers the local file over the server stream, so a downloaded track keeps working when the server or network is unavailable.
- A small download icon appears next to downloaded tracks in every list.
- **Settings → Offline downloads** shows the number of saved tracks and disk usage, and can clear all downloads.
- Playlists are not expanded automatically yet; download the tracks or album they contain.

---

## Discord Rich Presence

1. Create an application at <https://discord.com/developers/applications>.
2. Copy its **Application ID** (client ID) into Settings (the default is already `1573866319844212849`).
3. Under **Rich Presence → Art Assets**, upload a square image and name the asset `hush` (matches the default large-image key).
4. Enable Rich Presence in Settings.

Presence is shown only while a track is playing and is cleared on pause, stop, track end and app exit. If Discord is not running, hush retries in the background and playback is unaffected.

Templates support:

`{app}` `{title}` `{artist}` `{album}` `{albumArtist}` `{server}` `{format}` `{bitrate}` `{elapsed}` `{duration}`

Example: details `{title}`, state `on {album} • {app}`.

**Album art and timeline**

- **Use album art as the large image** (Settings → Discord) uploads the current track's cover bytes to your configured `hush-sync` relay's `/cover` proxy (when using a public `wss://` relay) and passes that credential-free URL to Discord. Your Subsonic credentials are never sent to Discord. If no public relay is configured or upload fails, hush falls back to the configured static asset key.
- The presence uses both a start and end timestamp, so Discord renders a live progress timeline rather than only elapsed time.

---

## Listen together

Hear the same track at the same time with friends.

**How it works**

- Start a session (public or private) to get a 6-character code, or join an active public session directly from the Listen Together lobby (or via a `#/together?code=CODE` invite link).
- The host controls playback. Play, pause, seek and track changes are mirrored; every guest streams from their own copy of the **same Navidrome server**.
- Guests estimate the host clock with NTP-style pings and correct drift with periodic seeks, and can locally pause/resume without disrupting the room.
- Hosts can toggle **collaborative guest queueing**, **live floating emoji reactions**, and **private sessions**, hand off host control ("Make DJ"), or kick members.

**Self-host the relay**

The relay is a separate, tiny Rust service. Each hush release also ships a prebuilt Linux x86_64 binary:

```bash
cd hush-sync
cargo run --release
# [hush-sync] listening on 0.0.0.0:8787
```

Or Docker:

```bash
cd hush-sync
docker build -t hush-sync .
docker run --rm -p 8787:8787 hush-sync
```

Set the relay URL in **Settings → Listen together** (`ws://host:8787`). For remote friends, put it behind a TLS reverse proxy and use `wss://` — see [`hush-sync/README.md`](./hush-sync/README.md).

**Requirements and limits**

- Everyone must use the **same Navidrome server**; sync is by stable track ID.
- Music-grade sync: the host clock is estimated continuously and playback is corrected when drift becomes noticeable. Final alignment depends on network and seek latency.
- The relay sees display names and track metadata/positions, never music credentials or audio. Treat a private session's 6-character code as a shared secret.

---

## Lyrics

hush can pull lyrics from multiple providers and keeps its own editable layer on top:

- **Provider order** — local lyrics always win in **Auto** mode. Without a local file, hush checks **LyricsPlus** (word/syllable-synced lyrics with duet and background-vocal metadata), the music server (OpenSubsonic `getLyricsBySongId`), and **LRCLIB** (lrclib.net), preferring syllable-synced over line-synced over plain lyrics. Provider lookups are cached for the session (including misses) and never written to the local layer.
- **Source switcher** — both the fullscreen ambient view and the lyrics editor have a unified source dropdown (**Auto**, **LyricsPlus**, **Server**, **LRCLIB**). The choice is remembered across restarts, and explicitly choosing a provider bypasses local lyrics so you can compare sources.
- **Local storage** — edited lyrics live in `<app data>/lyrics/` (`.lrc` for line-synced/plain or `.ttml` for word/syllable-synced; track IDs are hex-encoded in the filename so they are always filesystem-safe). Writes are atomic.
- **Precedence** — a local file always overrides provider lyrics in Auto mode. Provider lyrics remain visible and editable: saving creates a local copy without touching any provider.
- **Editor route** — open **Lyrics** in the sidebar, or use the song context menu. The editor (`#/lyrics/:trackId`) includes:
  - a real waveform timeline and transport for the track;
  - **Tap** sync (button or `T`) that stamps the selected — or next untimed — line with the *exact* pipeline position, then advances;
  - a **Word Timing Editor** for fine-tuning word/syllable timestamps, duet alignment, and background vocals;
  - per-line timestamp editing, ±100 ms nudges, shift-all, even distribution, sort-by-time and undo;
  - import and export of `.lrc`, `.ttml`, and `.txt` files;
  - validation hints for untimed, duplicate and out-of-order lines.
- **Management view** — `#/lyrics` pins the currently playing track at the top, lists saved local lyrics, and searches the library with a lazily loaded source/sync status badge for each track.
- **Navidrome bridge** — export the `.lrc` next to the audio file on the server's music mount and trigger a Navidrome rescan. Navidrome then serves those lyrics natively, including to other clients. hush does not upload files itself.

The lyrics editor needs the track's audio to be playable, so it relies on the configured Navidrome/Subsonic server for playback while the lyric text itself stays local.

---

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| `Ctrl` + `K` / `Cmd` + `K` | Open Command Palette |
| `Space` | Play / pause |
| `Ctrl` + `→` / `←` | Next / previous |
| `Ctrl` + `↑` / `↓` | Volume up / down |
| `Ctrl` + `M` | Mute toggle |
| `T` (lyrics editor) | Tap-sync the selected / next untimed line |
| `↑` / `↓` (lyrics editor) | Select the previous / next line |
| `Z` (lyrics editor) | Undo the last timing edit |
| `Esc` | Close the fullscreen ambient lyrics view / queue / command palette |

Media keys and desktop media controls are handled via MPRIS on Linux and SMTC on Windows.

---

## ReplayGain

- Modes: **Off**, **Track**, **Album**.
- Applied in the GStreamer pipeline with `rgvolume`; the album/track mode only changes one property.
- Switching between **Off** and an active mode rebuilds the pipeline at the current position (the gain stage is added/removed).
- GStreamer honours ReplayGain peak tags to reduce clipping when present. A pre-amp (dB) is available in Settings.
- If a file has no ReplayGain tags, `rgvolume` falls back to 0 dB (`fallback-gain`), i.e. no change.

---

## Audio format support

| Format | Support | Notes |
| --- | --- | --- |
| FLAC | ✅ | `flacdec` |
| MP3 | ✅ | `mpg123audiodec` (plugins-ugly) |
| AAC / M4A | ✅ | `faad` + `qtdemux` (or `avdec_aac` from `gst-libav` on newer GStreamer) |
| Opus | ✅ | `opusdec` |
| Ogg Vorbis | ✅ | `vorbisdec` |
| WAV | ✅ | `wavparse` |
| ALAC | ⚠️ | requires `gst-libav` (`avdec_alac`) or a GStreamer build with the `alac` element |

Navidrome should serve the **original** file (transcoding off) so ReplayGain tags and full quality are preserved.

---

## Troubleshooting

### WebKitGTK / GTK

- Ensure `webkit2gtk-4.1` and `gtk3` development packages match your Tauri version (v2 uses WebKitGTK 4.1).
- A blank white window usually means the frontend failed to load. Run `npm run dev` and open <http://localhost:1420> to check for JS errors, and inspect the Tauri terminal output.

### Wayland vs X11

- hush works on both. On Linux it forces WebKitGTK's hardware DMABUF renderer
  (`WEBKIT_DISABLE_DMABUF_RENDERER=0`) because the software path makes the
  ambient lyrics view extremely slow. If the window is blank or flickers under
  Wayland, fall back to the software path:

  ```bash
  HUSH_SOFTWARE_RENDERING=1 npm run tauri dev
  ```

- To force XWayland:

  ```bash
  GDK_BACKEND=x11 npm run tauri dev
  ```

### NVIDIA (proprietary driver)

- No CUDA is required. Rendering uses normal WebKitGTK/GTK GL paths.
- hush defaults to the hardware DMABUF renderer. If you see compositing
  artefacts or a stalled window on NVIDIA + Wayland, force the software-rendered
  path:

  ```bash
  HUSH_SOFTWARE_RENDERING=1 npm run tauri dev
  ```

  This sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` and `WEBKIT_DISABLE_COMPOSITING_MODE=1`.
- As a last resort: `LIBGL_ALWAYS_SOFTWARE=1`.

### No audio

- Confirm a sink exists: `gst-inspect-1.0 autoaudiosink` and `pactl info` (PipeWire-Pulse) or `wpctl status`.
- Try `GST_DEBUG=3 npm run tauri dev` to see pipeline errors.
- If a format fails, verify its decoder with `gst-inspect-1.0 <element>`.
- **AppImage:** hush does not bundle GStreamer; install the GStreamer packages listed under [Production build](#production-build). Check the AppImage with `./hush_*.AppImage --appimage-extract`, then confirm `usr/lib` contains no `libgst*` or `libglib*` files. `GST_DEBUG=3 ./hush_*.AppImage` shows host plugin loading errors.

### System tray missing

- Install `libappindicator-gtk3` (Arch) / `libayatana-appindicator3` (Debian) / `libappindicator-gtk3` (Fedora).
- GNOME may hide legacy tray icons; install an AppIndicator extension or use KDE/other desktops. If the tray is unavailable, hush logs a warning and continues normally.

### MPRIS / media keys (Linux) and SMTC (Windows)

- MPRIS is exposed as `org.mpris.MediaPlayer2.hush`. Check with `playerctl -l` and `playerctl status`.
- Media keys work when a D-Bus session bus exists (normal desktop sessions). Headless sessions may not provide one; hush degrades gracefully.
- On Windows, System Media Transport Controls drive the media overlay and hardware media keys. Control is bound to the main window handle; if the main window is closed while the mini player keeps the app alive, the overlay unregisters until the main window is shown again.
- macOS has no media-control integration yet; use the tray or in-app controls.

### Windows playback

- The release installer bundles GStreamer next to `hush.exe`; no separate GStreamer install is needed.
- If audio or waveform analysis fails after a manual build, run `./scripts/stage-gstreamer.ps1 -GStreamerRoot C:\gstreamer` before `npm run tauri build`.
- HTTPS streams need the bundled CA file (`etc\ssl\certs\ca-certificates.crt`). The app points `SSL_CERT_FILE` at it automatically when present.
- hush uses an app-private plugin registry at `%LOCALAPPDATA%\app.hush.desktop\gstreamer-registry.bin` and its own plugin paths, so an existing system GStreamer installation cannot interfere.
- Playback failures are appended to `%LOCALAPPDATA%\app.hush.desktop\hush.log`.
- Set `HUSH_GST_DEBUG=1` before launching `hush.exe` to write a detailed GStreamer log to `%LOCALAPPDATA%\app.hush.desktop\gstreamer.log`.
- `GST_DEBUG=3` also works on Windows; run a development build (`npm run tauri dev`) to see GStreamer and hush log output.

### Discord

- Ensure the Discord desktop client is running. hush retries every few seconds and never blocks playback.
- If presence does not appear, verify the client ID and that the `hush` asset exists under Rich Presence → Art Assets.
- Flatpak/Snap Discord sockets are supported by the underlying crate.

### Cover art

- Cover art URLs are authenticated Subsonic `getCoverArt` links loaded directly by the WebView. On a plain-HTTP Navidrome instance behind a WebView that treats its own protocol as secure, the browser may block the image as mixed content. Use HTTPS (recommended) or ensure the server is reachable over the same scheme the app expects. Missing artwork always falls back to a flat placeholder.

---

## Limitations and assumptions

- **ALAC** requires `gst-libav`; it is not available on a minimal GStreamer install.
- **Gapless playback** uses playbin's documented `about-to-finish` mechanism with a preloaded next track; MP3 gapless depends on accurate stream metadata. "Fade" transitions are sequential (fade-out, rebuild, fade-in), not an overlapping crossfade. Boundary bookkeeping is anchored to stream-start / end-of-track detection, with a narrow end-of-track fallback, so early buffering cannot trigger a premature advance.
- **Explicit badges** require the server to expose `explicitStatus` (Navidrome 0.56+, which reads `ITUNESADVISORY`/`rtng` at scan time). Older servers only get the `🅴`-in-title fallback.
- **Resume session** is written to `player-session.json` with a short debounce; an abrupt kill can lose the last few seconds of position.
- **Discord cover art** requires a publicly reachable `wss://` `hush-sync` relay (for the credential-free `/cover` proxy). When unavailable (or disabled) hush falls back to the static `hush` asset key.
- **Artist images** in `Automatic` mode send artist names to Deezer and iTunes when no server image exists. Set the mode to **Server** or **Off** for fully offline operation; cached images keep working offline regardless.
- **Songs view** browses the library through `search3` with an empty query (the OpenSubsonic full-library mechanism). Navidrome 0.63+ keeps deep-offset paging fast; older versions slow down progressively on very large libraries, and strict legacy Subsonic servers may require a search term.
- **Credentials** are stored in the OS keyring, with a private local fallback when no keyring is available. Prefer a token and keep the fallback file private.
- **Offline downloads** are per track (or per album). They consume disk space until removed from the context menu or Settings, and they are not automatically refreshed when the server replaces a file.
- **Listen Together** requires a running `hush-sync` relay and the same Navidrome server for all participants. Sync is music-grade, not video-grade.
- **Media controls** are MPRIS on Linux and SMTC on Windows. SMTC is bound to the main window handle: closing the main window while the mini player keeps the app alive unregisters the overlay until the main window is shown again. `souvlaki` cover art is passed only for HTTPS URLs (token-bearing query strings never go over plain HTTP).
- **Windows** releases are unsigned and target Windows 10/11 x64 with WebView2. The Windows runtime bundles GStreamer (LGPL; sources and license at [gstreamer.freedesktop.org](https://gstreamer.freedesktop.org/)); the Linux `.deb` and AppImage use the distribution's GStreamer packages.
- **Automatic updates** are supported for the Windows NSIS installer and the Linux AppImage. The `.deb`, the Arch package and the Windows portable `.zip` must be updated manually from GitHub Releases. Updates roll out only when a draft release is published, and the first release containing the updater must be installed by hand. On Windows the installer closes hush while applying the update; reopen hush when it finishes. On Linux the AppImage relaunches automatically.
- The main window is **borderless**, so Windows 11 snap layouts (hovering the Maximize button) are not available, and some Linux compositors may not draw a drop shadow. Maximize/restore, dragging and double-click-to-maximize all work normally.
- **Transcoding** should be disabled on the server to keep ReplayGain metadata and quality.
- Linux (WebKitGTK/GTK3/GStreamer/AppIndicator) remains the primary development target. Windows x64 releases are built in CI with a bundled GStreamer runtime; macOS is not packaged yet.

---

## Changelog

Release notes live in [`CHANGELOG.md`](./CHANGELOG.md).

## Testing checklist

- [ ] App launches; window title and branding read `hush`; Montserrat is applied.
- [ ] Theme is flat dark gothic greyscale; no gradients outside the fullscreen ambient backdrop.
- [ ] Command Palette (`Ctrl+K` / `Cmd+K`) opens, searches library items, and triggers actions.
- [ ] Settings shows a grid of cards; clicking a card opens its section in a modal; **Cancel** discards, **Save** persists.
- [ ] Settings → Music server: enter URL + token/salt; **Test connection** succeeds; **Save** persists across restart without returning the secret to the WebView.
- [ ] Settings → Music server with invalid URL / wrong credentials → clear error state.
- [ ] Home loads recently added / recently played / most played / starred, plus Continue listening when a session exists.
- [ ] Artists, Albums, Songs and Playlists each have a working search/filter bar; clearing a query restores the normal listing (and the album sort control).
- [ ] Songs view loads the library, Play/Shuffle work, and "Load more" pages through it without duplicates; searching filters the list.
- [ ] Album, artist, genre and playlist detail pages render; **Play** and **Shuffle** start playback.
- [ ] Detail pages show a back button; it returns to the previous in-app view, or to the parent list when the page was opened directly.
- [ ] An album page shows "More by …" and "More <genre> albums" when data exists, with no duplicates or empty headings; "See all" links open the artist/genre pages.
- [ ] Clicking the player bar title opens that track's album and smoothly scrolls the playing row into the center of the view.
- [ ] The active row in any track list shows a live 5-bar spectrum visualizer while playing; it pauses to a short static bar when paused and respects reduced motion.
- [ ] Scrolling over the player-bar volume slider steps the volume; the percentage chip appears for drag/wheel/keyboard changes; the page does not scroll.
- [ ] Seek bar switches cleanly between **Normal** and **Waveform** in Settings; hovering a waveform shows a marker line, a highlighted skip region and the target time; dragging keeps the indicator on the commit target.
- [ ] Play, pause, stop, next, previous work; progress and time labels update.
- [ ] Click/drag the seek bar; volume slider, mute, and audio output device selection work.
- [ ] The waveform timeline fills in from the left on first play, is instant on replay/restart, and seeks correctly.
- [ ] Add/remove favorites for a song and an album; reload and confirm they persist.
- [ ] Shuffle toggles order; repeat cycles off → all → one; queue advances on track end.
- [ ] Add to queue / play next / remove / drag-reorder / clear queue; save queue as a playlist.
- [ ] Download a track from its context menu, confirm the offline icon appears, stop the server or disconnect the network, and confirm the track still plays; remove it from Settings and confirm the icon disappears.
- [ ] Create, rename, delete and reorder a playlist; add/remove songs from the context menu; owner-only controls hidden.
- [ ] Play FLAC, MP3, M4A/AAC, Opus, Ogg Vorbis and WAV; confirm technical info.
- [ ] Explicit badge appears for flagged tracks/albums (and the 🅴 title fallback).
- [ ] ReplayGain Off/Track/Album applies gain; pre-amp changes loudness.
- [ ] Album playback is gapless; fade mode ramps at boundaries; changing the mode applies immediately.
- [ ] Fullscreen: the ambient lyrics view opens from the player bar, shows synced lyrics and controls, auto-hides chrome when enabled, and `Esc` closes it.
- [ ] Synced lyrics (syllable & line) highlight and auto-scroll; clicking a line seeks; plain lyrics render; missing lyrics show an empty state. The source dropdown switches between Auto, LyricsPlus, Server, and LRCLIB, and a saved local `.lrc`/`.ttml` file overrides Auto.
- [ ] Artist images appear in the artist grid and artist page; obscure artists keep the initial-letter avatar; no request burst when opening the full artist grid; images still show offline after they were cached.
- [ ] Discord presence appears while playing, hides on pause/stop; templates update; proxied album art and the progress timeline show.
- [ ] Tray play/pause/next/previous/show/quit.
- [ ] MPRIS (Linux): `playerctl play-pause`, `playerctl next`, media keys.
- [ ] SMTC (Windows): media overlay and hardware keys control playback; metadata updates at gapless boundaries.
- [ ] AppImage: no GStreamer/GLib libraries are bundled; playback works on a host with the GStreamer packages installed.
- [ ] Windows: install from the NSIS `.exe` or run the portable `.zip`; audio, waveform and HTTPS streams work without installing GStreamer separately.
- [ ] Windows: tray menu, mini player, Discord presence and Listen Together work.
- [ ] Mini player opens, stays on top, controls playback, closes.
- [ ] Volume and window size are restored after closing and relaunching.
- [ ] Resume session: queue/track/position/shuffle/repeat restored on relaunch; optional auto-resume works.
- [ ] Listen together: start a session, join from the lobby or with a code (`#/together?code=…`), and confirm both sides show the same now-playing, participants, guest queue, reactions, and private toggle.
- [ ] Host play/pause/seek/skip mirrors on the guest; the sync badge settles to “In sync”; guest local pause works cleanly.
- [ ] Host leaves → the relay promotes another member; relay down → clear error state.
- [ ] Custom titlebar: drag the window, double-click to maximize/restore, resize from the edges/corners, and verify minimize/maximize/close; the maximize icon flips when the window is restored or maximized. The controls are also reachable in the fullscreen ambient lyrics view.
- [ ] Updates: Settings shows the current version; a manual check reports up to date or a network error gracefully; the startup check respects the "Check automatically" toggle; on a published release, download progress and "Restart now" work.
- [ ] Settings → Artist images: Off / Server / Automatic behave as described; the cache size is shown and "Clear cache" empties it.
- [ ] Keyboard shortcuts work; focus rings visible; contrast is comfortable.
- [ ] Launch on X11 and Wayland; verify the NVIDIA software-rendering fallback.
