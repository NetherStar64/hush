# Changelog

All notable changes to hush are documented here.

## \[0.5.0\]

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

## \[0.4.8\]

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
