# Changelog

All notable changes to hush are documented here.

## [0.5.2]

### Security

- **hush-sync auto-updates are now Minisign-signed.** Release binaries are signed with the same key as the desktop app, the signature is required, and the signed version must match the announced release. Unsigned or tampered binaries are never installed. `hush-sync` release assets now include a `.sig` file, and the updater writes temporary files atomically (`create_new`, random suffix, mode `0755` on Unix).
- **Optional relay authentication (`HUSH_SYNC_TOKEN`):** constant-time verification protects WebSocket upgrades, `POST /cover`, `/rooms`, and `/listeners`, while unauthenticated `/health` returns a minimal `{ok:true}`. Requests use timestamped HMAC-SHA256 signing so the token never crosses the wire. Run `hush-sync --generate-token` to generate a key. The desktop app stores the token in the OS keyring (`session-relay-token`, never in `settings.json`) and warns in Settings → Listen Together if used over non-loopback `ws://` or `http://`.
- The relay throttles room creation, joins (`Join` and `JoinUser`), cover uploads, and its public directory per source IP; `HUSH_SYNC_PUBLIC_DIRECTORY=0` removes `/rooms` and `/listeners` entirely, and hush is now private-by-default in the listener directory.
- **Public-edge hardening in `hush-sync`:** caps concurrent connections per IP (`16`), tightens header and WebSocket idle timeouts (`5s` / `16 KiB` / `120s`), strictly validates `POST /cover` (rejects `Transfer-Encoding` and missing/duplicate `Content-Length`, sniffs JPEG/PNG/WebP/GIF magic bytes), requires a 32-char lowercase hex token and sets `Referrer-Policy`/`CSP` headers on `GET`/`HEAD /cover/{token}`, and bounds the rate-limiter map size.
- Additional hardening: fixed relay `JoinUser` isolation, room auth headers, and SSRF protection in the image proxy; restricted `openExternalUrl` to `https:`; and added SHA-256 checksum verification for downloaded Discogs-EffNet and Whisper ML models.
- Images proxied via `hushimg://` (cover art and server-provided artist images) are streamed with an 8 MB cap, a timeout, and type sniffing, so a mislabeled response can never be served as HTML/SVG, and oversized bodies cannot exhaust memory.
- The WebView Content-Security-Policy no longer allows remote `connect-src`, and remote images are proxied through Rust, so the WebView never contacts a remote origin.
- Lyrics import/export commands re-validate user-selected paths (absolute, expected extension, regular file, size cap, no symlinks), so the WebView cannot use them to read or clobber arbitrary files.
- `settings.json` is written owner-only (0600) on Unix; `cargo audit` and `npm audit --omit=dev` run in CI, Dependabot is configured, and workflow actions are pinned by SHA. `serde_json` and `cookie` were updated to patched releases.

### Added

- On-disk cover-art cache (bounded, content-addressed) so artwork is not re-fetched and re-decoded every launch, plus a proxy for server-provided artist images.
- A rotating, timestamped log file (`hush.log` in the app log directory) replaces `eprintln!` diagnostics that were invisible in release builds; set `HUSH_LOG=off|error|warn|info|debug|trace` to control verbosity.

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
- A setting to toggle the fullscreen player’s translucent glass panel.

### Changed

- Improved visualizer responsiveness: spectrum-to-motion latency is down from roughly 140 ms to 25 ms, liquid motion has smoother inertia, and sustained cymatic standing waves hold through bass notes.
- The fullscreen player’s ambient card now scales to fit shorter viewports, and lyrics credits are centered in visualizer mode.
- For You radio tuning now reduces probe exposure bias, locks a session mood, calibrates sonic clusters, and handles skips more reliably.
- Broad performance work across rendering, WebGL shaders, Rust audio, library, and recommendation paths, ML memory use, Discord presence, and hush-sync lowers CPU/GPU usage and idle wakeups.

### Fixed

- Playback recovers automatically from transient WASAPI2 buffer and device I/O errors.
- Albums without usable disc or track numbers now sort by title instead of the server’s artist grouping.
- DirectML vocal separation initializes reliably on Intel iGPUs, and the working init tier is cached across sessions.
- Linux CUDA packaging includes the CUDA providers on Arch and detects cuDNN 9.
- Fixed stale drag state in the queue and track lists, unnecessary EQ and lyrics wakeups, and races in artist-image and embedding persistence.

## [0.5.0]

### Added

- **Bulk lyrics paste:** paste a full set of lyrics into the editor at once; non-empty lines are appended as untimed lines.
- **Optional HTDemucs vocal separation** before automatic line, word, or syllable sync. Models are downloaded on demand, verified, and run locally.
- GPU acceleration for vocal separation where supported: DirectML on Windows and CUDA on Linux, with automatic CPU fallback.

### Changed

- Improved the lyric editor’s sync workflow with a remembered vocal-separation option and progress reporting for model downloads and separation.
- GPU separation requires compatible runtime support; Linux CUDA acceleration requires CUDA/cuDNN libraries. macOS uses the CPU path.

## [0.4.9]

### Changed

- Refreshed the home page layout: moved Quick picks ahead of the album shelves, renamed Starred albums to Liked albums, and removed the Continue listening card.
- Rewind’s top artists are now ranked by total listening time, with play count used as a tiebreaker.

### Added

- A Rewind banner on the home page that appears once per day when listening stats are available.
- A queue toggle in the fullscreen player, with the queue panel sized to fit the fullscreen view.

## [0.4.8]

### Added

- **Server and audio diagnostics** in Settings: test the configured server, inspect GStreamer playback and common decoder availability, see detected audio outputs, and view the latest player error.
- **Offline download recovery:** show per-track progress, cancel an active transfer, retry a failed transfer, and keep partial files out of the offline library. Clearing the library is disabled while a transfer is active.
- **Personalized For You radio** based on local listening history and a server metadata catalog, with similar-track radio, previews, and quick-search context actions.
- **hush Rewind**, a local year-in-music recap with listening totals, favorites, genre and rhythm summaries, streaks, and a copyable summary.
- **Offline downloads** with a dedicated library for playing and managing saved tracks.
- **Lyrics improvements:** lrc.red as a lyrics source; the ability to reject an incorrect source for a track; word- and syllable-timed lyrics; LRC/TTML import and export; and optional local ML auto-alignment tools.
- **Playback tools:** parametric EQ with AutoEQ/EqualizerAPO import and per-device profiles, Smart ReplayGain Auto, a perceptual dB volume scale, audio-device selection, and improved spectrum analysis.
- Extended release, mastering, contributor, and channel metadata in the metadata inspector.
- Optional local Discogs-EffNet audio embeddings for experimental recommendation features.

### Changed

- Redesigned the mini player and refined the fullscreen player, ambient artwork, lyrics presentation, and player-bar context actions. Matched the fullscreen artwork and track-info panel to the player bar’s glass background.
- Improved library search and paging, radio discovery, Listen Together presence and session controls, and local ML alignment caching and progress reporting.
- Added CI coverage for the Windows app, relay checks, and a frontend initial-bundle-size budget.

### Security and privacy

- Server credentials are excluded from WebView settings data and stored through the OS keyring, with a private local fallback where a keyring is unavailable.
- The relay uses bounded WebSocket messages and outbound queues, caps concurrent connections, and times out incomplete request headers.
- Offline downloads are written to temporary files and become playable only after the completed file and index are committed.

### Fixed

- Queue entries use stable identities, so duplicate tracks can be removed, reordered, and restored reliably.
- Scrobble and Rewind listening time counts actual playback rather than paused wall-clock time.
- Improved playback recovery, audio-state handling across track transitions, imported TTML background-vocal preservation, and lyrics alignment across pauses and repeated sections.
- Fixed issues with EQ device changes, ambient backdrop flicker, mini-player layout, and Listen Together relay error guidance.

## Earlier releases

See [GitHub Releases](https://github.com/highimnoah/hush/releases) for earlier release artifacts and notes.
