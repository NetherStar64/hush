# Changelog

All notable changes to hush are documented here. The project follows semantic
versioning once releases are published.

## [0.4.0] — unreleased

### Security

- Server credentials are no longer serialized into the WebView. The frontend
  receives only `hasToken` / `hasPassword` flags and sends new credentials only
  when the user changes them.
- Added a private local credential fallback for Linux sessions without a
  Secret Service/keyring, with `0600` permissions on Unix.
- Added tests that assert credentials never appear in serialized public
  settings or `settings.json`.

### Fixed

- Imported TTML lyrics keep standalone adlib lines as background vocals when the
  file marks them with `ttm:role="x-bg"` on the `<p>` element (Apple Music's
  layout) instead of on an inner `<span>`. Word timings are preserved, the
  parentheses are dropped, and saving from the timing editor no longer loses the
  background role on reload.
- Queue entries now have stable identities, so duplicate tracks can be added,
  removed, reordered, and restored without affecting the wrong occurrence.
- Scrobbles count actual playing time instead of paused wall-clock time.
- Restored legacy queues are upgraded with queue identities automatically.
- The fullscreen ambient backdrop no longer flickers. It is now painted with
  GPU-composited gradient layers (each rasterised once, then animated purely with
  `transform`) instead of a per-frame WebGL canvas, whose presentation path
  flickered under WebKitGTK while the lyrics animated above it. The resolved
  cover URL also survives queue-driven track updates, so the palette no longer
  resets to the default between songs.

### Added

- **hush Rewind** — a local year-in-music recap with total listening time,
  top artists, tracks and albums, genre and listening-rhythm charts, streaks,
  a copyable summary, and a year picker. Listening history is stored on-device
  and can be reset from the Rewind page.
- **Offline downloads** — download individual tracks from the song context
  menu or a whole album from the album page, see downloaded tracks marked in
  every list, play them without a network, and manage storage from
  **Settings → Offline downloads**.
- Frontend test suite with Vitest.
- Relay unit tests and relay checks in CI.
- Changelog and release-version synchronization for the relay crates.

### Changed

- Redesigned the mini player as a square, cover-art-backed glass card with
  remaining-time display, volume, shuffle/repeat, lyrics, queue, and
  minimize/close window controls.
- Bumped the app, relay, and protocol versions to `0.4.0`.
- User-agent strings now derive from the crate version instead of hard-coded
  values.
- Updated the README for credential storage, offline downloads, tests, and
  media-control support.
