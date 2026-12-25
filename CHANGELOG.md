# Changelog

All notable changes to hush are documented here.

## [Unreleased]

### Security

- **hush-sync auto-updates are now Minisign-signed.** Release binaries are signed with the same key as the desktop app, the signature is required, and the signed version must match the announced release. Unsigned or tampered binaries are never installed. `hush-sync` release assets now include a `.sig` file, and the updater writes temporary files atomically (`create_new`, random suffix, mode `0755` on Unix).
- **Optional relay authentication (`HUSH_SYNC_TOKEN`):** constant-time verification protects WebSocket upgrades, `POST /cover`, `/rooms`, and `/listeners`, while unauthenticated `/health` returns a minimal `{ok:true}`. Requests use timestamped HMAC-SHA256 signing so the token never crosses the wire. Run `hush-sync --generate-token` to generate a key. The desktop app stores the token in the OS keyring (`session-relay-token`, never in `settings.json`) and warns in Settings → Listen Together if used over non-loopback `ws://` or `http://`.
- The relay throttles room creation, joins (`Join` and `JoinUser`), cover uploads, and its public directory per source IP; `HUSH_SYNC_PUBLIC_DIRECTORY=0` removes `/rooms` and `/listeners` entirely, and hush is now private-by-default in the listener directory.
- **Public-edge hardening in `hush-sync`:** caps concurrent connections per IP (`16`), tightens header and WebSocket idle timeouts (`5s` / `16 KiB` / `120s`), strictly validates `POST /cover` (rejects `Transfer-Encoding` and missing/duplicate `Content-Length`, sniffs JPEG/PNG/WebP/GIF magic bytes), requires a 32-char lowercase hex token and sets `Referrer-Policy` / `CSP` headers on `GET`/`HEAD /cover/{token}`, and bounds the rate-limiter map size.
- Additional hardening: fixed relay `JoinUser` isolation, room auth headers, and SSRF protection in the image proxy; restricted `openExternalUrl` to `https:`; and added SHA-256 checksum verification for downloaded Discogs-EffNet and Whisper ML models.
- Images proxied via `hushimg://` (cover art and server-provided artist images) are streamed with an 8 MB cap, a timeout, and type sniffing, so a mislabeled response can never be served as HTML/SVG, and oversized bodies cannot exhaust memory.
- The WebView Content-Security-Policy no longer allows remote `connect-src`, and remote images are proxied through Rust, so the WebView never contacts a remote origin.
- Lyrics import/export commands re-validate user-selected paths (absolute, expected extension, regular file, size cap, no symlinks), so the WebView cannot use them to read or clobber arbitrary files.
- `settings.json` is written owner-only (`0600`) on Unix; `cargo audit` and `npm audit --omit=dev` run in CI, Dependabot is configured, and workflow actions are pinned by SHA. `serde_json` and `cookie` were updated to patched releases.

### Added

- On-disk cover-art cache (bounded, content-addressed) so artwork is not re-fetched and re-decoded every launch, plus a proxy for server-provided artist images.
- A rotating, timestamped log file (`hush.log` in the app log directory) replaces `eprintln!` diagnostics that were invisible in release builds; set `HUSH_LOG=off|error|warn|info|debug|trace` to control verbosity.
- Restored the top-level **Genres** view (sidebar and `Ctrl+K` command palette) and made the album header's genre label clickable.

### Changed

- The player bar now sizes itself with container queries, so its layout follows the bar's width rather than the window's.
- The seek timeline is centred in the player bar (equal side columns).
- Seek sliders expose `aria-valuetext`, so screen readers announce a time instead of raw seconds.
- Updated major dependencies including Tauri `2.13.1`, TypeScript `~7.0.2`, `sha2` `0.11`, `base64` `0.23`, `rand` `0.10`, `libloading` `0.9`, and `ndarray` `0.17` (including vendored `charon-audio`), along with GitHub Actions updates.

### Fixed

- Restored the `hushimg://` fallback for locally cached artist images (with MIME sniffing).

## [0.5.1]

### Added

- **Fullscreen visualizer:** four WebGL2 presets — Liquid, Ribbons, Halo, and Horizon — driven by the live spectrum, bass, and vocal activity. Switch presets from the on-screen bar or with keys 1–4, and tune viscosity, reactivity, cymatics, and gloss in a live popover.
- **Navidrome star ratings:** 5-star ratings on track lists, album pages, the player bar, and the song context menu, with optimistic updates, keyboard navigation, and click-again-to-clear.
- **Battery Eco Mode:** an Auto/On/Off setting that caps visualizer and lyrics frame rate and disables heavy backdrop blur; Auto enables it only while on battery.
- A setting to toggle the fullscreen player's translucent glass panel.

### Changed

- Improved visualizer responsiveness: spectrum-to-motion latency is down from roughly 140 ms to 25 ms, liquid motion has smoother inertia, and sustained cymatic standing waves hold through bass notes.
- The fullscreen player's ambient card now scales to fit shorter viewports, and lyrics credits are centered in visualizer mode.
- For You radio tuning now reduces probe exposure bias, locks a session mood, calibrates sonic clusters, and handles skips more reliably.
- Broad performance work across rendering, WebGL shaders, Rust audio, library, and recommendation paths, ML memory use, Discord presence, and `hush-sync` lowers CPU/GPU usage and idle wakeups.

### Fixed

- Playback recovers automatically from transient WASAPI2 buffer and device I/O errors.
- Albums without usable disc or track numbers now sort by title instead of the server's artist grouping.
- DirectML vocal separation initializes reliably on Intel iGPUs, and the working init tier is cached across sessions.
- Linux CUDA packaging includes the CUDA providers on Arch and detects cuDNN 9.
- Fixed stale drag state in the queue and track lists, unnecessary EQ and lyrics wakeups, and races in artist-image and embedding persistence.

## [0.5.0]

### Added

- **Bulk lyrics paste:** paste a full set of lyrics into the editor at once; non-empty lines are appended as untimed lines.
- **Optional HTDemucs vocal separation** before automatic line, word, or syllable sync. Models are downloaded on demand, verified, and run locally.
- GPU acceleration for vocal separation where supported: DirectML on Windows and CUDA on Linux, with automatic CPU fallback.

### Changed

- Improved the lyric editor's sync workflow with a remembered vocal-separation option and progress reporting for model downloads and separation.
- GPU separation requires compatible runtime support; Linux CUDA acceleration requires CUDA/cuDNN libraries. macOS uses the CPU path.

## [0.4.9]

### Added

- A Rewind banner on the home page that appears once per day when listening stats are available.
- A queue toggle in the fullscreen player, with the queue panel sized to fit the fullscreen view.

### Changed

- Refreshed the home page layout: moved Quick picks ahead of the album shelves, renamed Starred albums to Liked albums, and removed the Continue listening card.
- Rewind's top artists are now ranked by total listening time, with play count used as a tiebreaker.

## [0.4.8]

### Added

- **Personalized For You radio** built from local listening history and a server metadata catalog, with a radio preview page, shuffle button, and quick-search right-click menus.
- **Optional Discogs-EffNet audio embeddings** (in Beta settings) with smart unplayed sampling, batch pre-embedding, multi-cluster sonic moods, and a personal preference probe.
- **Server and audio diagnostics** in Settings: test the configured server, inspect GStreamer playback and common decoder availability, view detected audio outputs, and see the latest player error.
- **Offline download recovery:** per-track progress, cancel/retry controls, partial files kept out of the offline library, and clearing disabled while a transfer is active.
- **lrc.red** as a lyrics source, plus the ability to reject an incorrect lyrics source so it is skipped on replay.
- **Ambient backdrop controls:** gamma-smooth blob blending, dither strength, and 24 fps GPU-animated film grain sliders.
- Translucent glass panel behind the fullscreen player artwork and track-info card.
- Automated player-flow integration tests, Windows CI coverage, and a frontend initial-bundle-size budget check.

### Changed

- Improved library browsing and radio discovery.
- Split monolithic backend command handlers into modular files.

### Security

- The `hush-sync` relay now uses bounded WebSocket messages and outbound queues, caps concurrent connections, and times out incomplete request headers.

### Fixed

- ML lyrics auto-alignment now runs only when lyrics are visible in focus.
- Fixed ambient backdrop radial-gradient clipping around edges.

## [0.4.7]

### Added

- **Optional local ML lyrics auto-alignment** (gated behind Beta & debug settings): Whisper-Base and Whisper-Small cross-attention alignment with Kim Vocal 2 separation, 3-stage Needleman-Wunsch global DP / semi-global DTW, a Needleman-Wunsch refine toggle, streaming previews, DP heatmap, whole-song quality graph, and per-run cancellation.
- Persistent disk cache (up to 4,096 entries) with cross-granularity alignment reuse.
- Collapsible Auto-Sync (ML) section in the lyrics source menu.

### Fixed

- Audio state is now handled cleanly across track transitions.
- Imported TTML lyrics preserve role tags.
- Fixed Whisper cross-attention off-by-one, overlap clamping, silence trimming, syllable spacing, and Stage 1 DTW wedging on low-confidence leading lines.

## [0.4.6]

### Added

- **Parametric EQ:** live 24-band EQ with AutoEQ / EqualizerAPO import, per-device profiles, A/B compare, and a 512-bin FFT analyzer with peak hold, studio region labels, dB zoom, and cursor note readout.
- **Smart ReplayGain (Auto)** mode.
- **Perceptual logarithmic volume curve** with a dB readout.
- **Extended release metadata inspector** covering release, mastering, contributor, and channel details.
- Right-click song context menu on the player bar (and suppressed the default WebView context menu).

### Fixed

- Editing EQ bands applies live in-place without rebuilding the audio pipeline or re-probing WASAPI2 devices, and recovers from WASAPI2 invalidation.
- Listen Together reaction picker now extracts only actual emoji graphemes.
- Listen Together shows an actionable hint when the relay rejects presence with an invalid message.
- Resolved clippy lints and a locale-dependent test in Rewind.

## [0.4.5]

### Added

- **hush Rewind:** a local year-in-music recap with listening totals, favorites, genre and rhythm summaries, streaks, and a copyable summary.

## [0.4.4]

### Added

- **Visual word & syllable TTML lyrics studio:** live karaoke stage, draggable zoomable waveform timeline (20 ms resolution), undo/redo, pitch-preserving slow-motion playback, line looping, `()` background-vocal lanes, and a unified lyrics source dropdown.
- **Local Wav2Vec2 / MMS-300M CTC auto-sync** prototype with anchor-and-refine alignment and an ML badge in the source selector.
- **Listen Together rework:** live server lobby, always-joinable server presence, private session/room toggles, host moderation, pause sync, and reaction anti-spam.
- **`hush-sync` self-updater and `/health` endpoint** backed by GitHub Releases.
- Fullscreen chrome (top bar and mouse cursor) auto-hides after inactivity.
- Monochrome greyscale ambient palettes for black-and-white and single-accent album covers.

### Changed

- Parallelized CI and release workflows with caching for relay, GStreamer, and Arch deps (and switched Linux CI to Ubuntu 24.04 for ONNX Runtime linking).
- Refreshed documentation and README.

### Fixed

- Fixed lyrics clock jump-back, now-playing indicator in the lyrics manager, fullscreen time contrast, and smooth auto-hide fade in ambient mode.
- Disabled native window shadow on Windows mini-player to align rounded transparent corners.
- Kept modal content visible during close transitions and aligned Updates modal buttons.
- Reused a single process-wide ONNX Runtime environment across models.

## [0.4.3]

### Added

- Ambient backdrop vividness, speed, and dithering settings.

### Fixed

- Stopped the ambient backdrop from flickering between songs.
- Added background blur behind modals for frosted-glass readability.
- Smoothed highlight fade-out for emphasized words in lyrics.
- Stopped word-synced sweep bleed across pauses and added syllable-level accents.

## [0.4.2]

### Added

- Redesigned the mini-player as a cover-backed glass card.

### Fixed

- Sharpened mini-player artwork and inset the player bar.
- Used finer scroll-wheel volume steps.

## [0.4.1]

### Added

- **Word-synced lyrics** and TTML import.
- **WebGL ambient backdrop canvas.**
- Stream recovery improvements.

### Fixed

- Hardened credential handling, offline downloads, cover proxy, and playback edge cases.
- Added `libunwind-dev` to Linux CI and resolved rustfmt/clippy lints.

## [0.4.0]

### Security

- Server credentials are no longer serialized into the WebView; the frontend receives only `hasToken` / `hasPassword` flags and sends new credentials only when changed.
- Added a private local credential fallback for Linux sessions without a Secret Service/keyring (`0600` permissions on Unix).
- Added tests asserting credentials never appear in serialized public settings or `settings.json`.

### Added

- **Offline downloads:** download individual tracks or whole albums, see downloaded indicators across track lists, play offline, and manage storage from **Settings → Offline downloads**.
- Frontend test suite with Vitest and relay unit tests / CI checks.
- Shared release-version synchronization script (`scripts/set-version.mjs`) for the app, relay, and protocol crates.

### Changed

- User-agent strings now derive from the crate version instead of hard-coded values.

### Fixed

- Queue entries use stable identities, so duplicate tracks can be added, removed, reordered, and restored without affecting the wrong occurrence. Legacy queues are upgraded automatically.
- Scrobble time counts actual playing time instead of paused wall-clock time.

## Earlier releases (0.1.0 – 0.3.9)

### [0.3.9]

- **Added:** Re-added the mini player, fullscreen lyrics provider switching, and closing animations for overlays and panels.
- **Changed:** Improved settings modal layering and playback options, unified window control hover states, and hardened app infrastructure.

### [0.3.8]

- **Added:** Fullscreen volume control, lyrics toggle with centered lyrics-off layout, and clickable song, artist, and album links across fullscreen and track lists.
- **Changed:** Brightened fullscreen track metadata, matched the file-info badge outline to the ReplayGain badge, and increased the window corner radius to match chrome panels.
- **Removed:** Removed the Genres view and the ambient audio visualizer.

### [0.3.7]

- **Added:** Transparent, rounded app window with clipped ambient backdrop and crossfading transitions between views.
- **Changed:** Renamed "Listen Now" to "Home" and "Ambient Lyrics" to "Fullscreen", replaced the sleep-timer button with a favourite toggle (outlining active shuffle/repeat buttons), linked fullscreen title/artist to their pages, and dropped per-page back buttons in favor of titlebar history.
- **Removed:** Temporarily removed the mini player and the sleep timer.

### [0.3.5 – 0.3.6]

- **Added:** Liquid Glass theme and Apple Music-inspired shell (floating sidebar, history/search titlebar, ambient album backdrop), selectable normal or waveform timeline, Discord album art via the relay cover proxy, Arch Linux pacman packaging, and playing-track highlighting with compact back buttons.
- **Changed:** Made the Ambient Lyrics view more performant, removed the separate Now Playing view, and streamlined ambient lyrics controls.
- **Fixed:** Updated the UI immediately on gapless track advance.

### [0.3.0 – 0.3.4]

- **Added:** Ambient Lyrics polish with karaoke sweep, 32-band visualizer with dynamic contrast curve, 1-click open, and Like button (PR #18–#20).
- **Changed:** Centered Ambient Lyrics controls, removed visualizer peak caps, softened contrast, and enlarged the left column.
- **Fixed:** Fixed Linux NVIDIA issues and switched the Linux AppImage to use system/host GStreamer instead of bundled libraries (clearing linuxdeploy GStreamer env vars at startup).

### [0.2.7 – 0.2.8]

- **Added:** Listen Together Jam (collaborative queue, DJ handoff, live reactions with floating on-screen reactions, quick-react popovers, and searchable custom emoji picker), Full-Screen Ambient Lyrics mode with cozy cinema-style redesign, Instant Mix / Similar Songs radio, `Ctrl+K` command palette and quick search, and an audio output device selector via GStreamer `DeviceMonitor`.

### [0.2.5 – 0.2.6]

- **Security:** Stored server credentials in the OS keyring instead of plaintext `settings.json` (PR #3).
- **Fixed:** Resolved Windows miniplayer deadlock by making `toggle_mini_player` async (PR #4); fixed spectrum queue backpressure, 16 kHz band cap, and album scroll-to-track (PR #5); bundled Linux audio sinks and GIO TLS modules in AppImage (PR #9); and completed four bug-fix passes across high/medium/low-severity security, concurrency, playback, Listen Together, Subsonic, and UI issues (PR #6–#8, #10).

### [0.2.0 – 0.2.4]

- **Added:** Per-view search bars replacing global search, paged Songs view, LRC lyrics editor, artist picture fetching, LRCLIB provider, waveform hover seek and target time, scroll-wheel volume control with percentage readout, album "More like this" recommendations, detail-page back buttons, player-bar click actions, and small visualizer with scroll-to-clicked-song.
- **Changed:** Reworked the settings menu, improved waveform timeline loading, adjusted Linux volume management, and shipped performance, animation, and design refinements.
- **Fixed:** Fixed lyrics timing drift.

### [0.1.0 – 0.1.7]

- **Added:** Initial release with Windows and Linux builds, release workflow, fullscreen rework, lyrics, playlists, gapless playback, custom window controls, updater signing validation and auto-update checking, and fullscreen volume bar.
- **Fixed:** AppImage GStreamer plugin handling, `libunwind-dev` build dependency, platform-scoped GStreamer env vars, and Windows runtime hardening.

See [GitHub Releases](https://github.com/highimnoah/hush/releases) for earlier release artifacts and notes.
