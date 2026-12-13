//! Personalized "For You" radio engine backed by a local metadata cache.
//!
//! Instead of requiring server-side ML embeddings, this module caches the
//! library's song metadata, starred items, and playlists locally, then builds
//! a multi-signal taste profile and co-occurrence graph from:
//!
//! - Local listening history (`RewindStore`): recency-decayed artist, genre,
//!   album, era, contributor/producer, and time-of-day affinities, plus
//!   session co-occurrence (tracks heard back-to-back within 25 minutes) and
//!   completion/skip ratios.
//! - Server metadata: starred songs/albums/artists, server play counts,
//!   multi-genre tags, contributor/producer credits, featured-artist parsing,
//!   and optional `similarSongs2` enrichment.
//! - Live session steering: tracks skipped or starred/completed during the
//!   current radio session immediately steer subsequent batches.
//! - Library-aware DJ sequencing: proportional artist spacing (so dominant
//!   favorite artists recur naturally instead of being harshly banned),
//!   canonical title deduplication (preventing multiple leak/live versions of
//!   the same song in one session), album spacing, and genre/era/collab flow.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::error::{HushError, Result};
use crate::rewind::{PlayEvent, MIN_PLAY_MS};
use crate::server::types::Song;
use crate::server::MusicServer;

const CACHE_FILE: &str = "catalog-cache.json";
/// Automatically refresh the metadata cache when older than 6 hours.
const CACHE_TTL_MS: u64 = 6 * 60 * 60 * 1000;
const SONG_PAGE_SIZE: u32 = 500;
const MAX_SONG_PAGES: u32 = 50; // Up to 25,000 tracks.
const MAX_PLAYLISTS_TO_SYNC: usize = 30;
const SESSION_COOCCUR_WINDOW_MS: u64 = 25 * 60 * 1000;
/// Guest listens in someone else's Listen Together session weigh much less
/// than the user's own listening so another listener's taste doesn't skew "For You".
const LISTEN_TOGETHER_GUEST_WEIGHT: f64 = 0.20;
const DAY_MS: f64 = 86_400_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ForYouMode {
    /// Balanced mix of favorites, adjacent tracks, rediscovery, and deep cuts.
    #[default]
    ForYou,
    /// Lean heavily into comfort tracks, top artists, and tight neighbors.
    Familiar,
    /// Prioritize unheard tracks, deep cuts, and wider artist exploration.
    Discovery,
    /// Surface loved tracks and artists not played recently.
    Rediscover,
}

impl ForYouMode {
    pub fn label(self) -> &'static str {
        match self {
            ForYouMode::ForYou => "For You",
            ForYouMode::Familiar => "Familiar",
            ForYouMode::Discovery => "Discovery",
            ForYouMode::Rediscover => "Rediscover",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionContext {
    pub mode: ForYouMode,
    pub limit: Option<usize>,
    /// Song IDs already queued or heard this session (excluded from output).
    pub exclude_song_ids: Vec<String>,
    /// Most recent tracks in playback order (oldest -> newest) for flow & spacing.
    pub recent_song_ids: Vec<String>,
    /// Tracks skipped early during this radio session (steers away from them).
    pub skipped_song_ids: Vec<String>,
    /// Tracks starred or enthusiastically completed this session (steers toward them).
    pub liked_song_ids: Vec<String>,
    /// Listener's local hour (0–23) for time-of-day vibe matching.
    pub local_hour: Option<u32>,
    /// Nonce to vary sampling when the user refreshes a mix.
    pub seed_offset: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedTrack {
    pub song: Song,
    pub reason: String,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForYouResponse {
    pub mode: ForYouMode,
    pub tracks: Vec<RecommendedTrack>,
    pub catalog_size: usize,
    pub synced_at: u64,
    pub subtitle: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogStatus {
    pub catalog_size: usize,
    pub synced_at: u64,
    pub stale: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CachedPlaylist {
    pub id: String,
    pub name: String,
    pub song_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CatalogCache {
    pub server_key: String,
    pub synced_at: u64,
    pub songs: Vec<Song>,
    pub starred_song_ids: HashSet<String>,
    pub starred_album_ids: HashSet<String>,
    pub starred_artist_ids: HashSet<String>,
    pub playlists: Vec<CachedPlaylist>,
}

impl CatalogCache {
    pub fn is_fresh(&self, server_key: &str, now: u64) -> bool {
        !self.songs.is_empty()
            && self.server_key == server_key
            && now.saturating_sub(self.synced_at) < CACHE_TTL_MS
    }
}

struct CatalogSlot {
    cache: Arc<CatalogCache>,
    features: Arc<Vec<TrackFeatures>>,
}

pub struct CatalogStore {
    path: PathBuf,
    slot: Mutex<CatalogSlot>,
    loaded: AtomicBool,
    ready_signal: (Mutex<bool>, Condvar),
    sync_lock: tokio::sync::Mutex<()>,
}

fn load_catalog_from_disk(path: &std::path::Path) -> (Arc<CatalogCache>, Arc<Vec<TrackFeatures>>) {
    let cache = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<CatalogCache>(&raw).ok())
        .unwrap_or_default();
    let features = Arc::new(build_features(&cache));
    (Arc::new(cache), features)
}

fn persist_catalog_to_disk(path: &std::path::Path, cache: &CatalogCache) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(cache)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

impl CatalogStore {
    pub fn load(data_dir: PathBuf) -> Self {
        let path = data_dir.join(CACHE_FILE);
        let (cache, features) = load_catalog_from_disk(&path);
        Self {
            path,
            slot: Mutex::new(CatalogSlot { cache, features }),
            loaded: AtomicBool::new(true),
            ready_signal: (Mutex::new(true), Condvar::new()),
            sync_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Create a catalog store whose disk cache and track features are loaded on a background thread.
    pub fn load_in_background(data_dir: PathBuf) -> Arc<Self> {
        let path = data_dir.join(CACHE_FILE);
        let store = Arc::new(Self {
            path: path.clone(),
            slot: Mutex::new(CatalogSlot {
                cache: Arc::new(CatalogCache::default()),
                features: Arc::new(Vec::new()),
            }),
            loaded: AtomicBool::new(false),
            ready_signal: (Mutex::new(false), Condvar::new()),
            sync_lock: tokio::sync::Mutex::new(()),
        });
        let bg = Arc::clone(&store);
        std::thread::spawn(move || {
            let (cache, features) = load_catalog_from_disk(&path);
            if let Ok(mut guard) = bg.slot.lock() {
                guard.cache = cache;
                guard.features = features;
            }
            let (lock, cvar) = &bg.ready_signal;
            if let Ok(mut ready) = lock.lock() {
                *ready = true;
                bg.loaded.store(true, Ordering::Release);
                cvar.notify_all();
            } else {
                bg.loaded.store(true, Ordering::Release);
            }
        });
        store
    }

    fn wait_ready(&self) {
        if self.loaded.load(Ordering::Acquire) {
            return;
        }
        let (lock, cvar) = &self.ready_signal;
        if let Ok(mut ready) = lock.lock() {
            while !*ready {
                match cvar.wait(ready) {
                    Ok(g) => ready = g,
                    Err(_) => break,
                }
            }
        }
    }

    pub fn snapshot(&self) -> Result<Arc<CatalogCache>> {
        self.wait_ready();
        self.slot
            .lock()
            .map(|guard| Arc::clone(&guard.cache))
            .map_err(|_| HushError::Other("Catalog cache lock poisoned.".into()))
    }

    pub(crate) fn features_for(&self, cache: &Arc<CatalogCache>) -> Arc<Vec<TrackFeatures>> {
        self.wait_ready();
        if let Ok(guard) = self.slot.lock() {
            if Arc::ptr_eq(&guard.cache, cache) {
                return Arc::clone(&guard.features);
            }
        }
        Arc::new(build_features(cache))
    }

    pub fn status(&self, server_key: &str) -> Result<CatalogStatus> {
        self.wait_ready();
        let guard = self
            .slot
            .lock()
            .map_err(|_| HushError::Other("Catalog cache lock poisoned.".into()))?;
        let now = now_ms();
        let matches = guard.cache.server_key == server_key;
        let catalog_size = if matches { guard.cache.songs.len() } else { 0 };
        let synced_at = if matches { guard.cache.synced_at } else { 0 };
        let stale = !guard.cache.is_fresh(server_key, now);
        Ok(CatalogStatus {
            catalog_size,
            synced_at,
            stale,
        })
    }

    pub fn clear(&self) -> Result<()> {
        self.wait_ready();
        let mut guard = self
            .slot
            .lock()
            .map_err(|_| HushError::Other("Catalog cache lock poisoned.".into()))?;
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        guard.cache = Arc::new(CatalogCache::default());
        guard.features = Arc::new(Vec::new());
        Ok(())
    }

    fn fresh_snapshot_if_valid(
        &self,
        server_key: &str,
        now: u64,
    ) -> Result<Option<Arc<CatalogCache>>> {
        self.wait_ready();
        let guard = self
            .slot
            .lock()
            .map_err(|_| HushError::Other("Catalog cache lock poisoned.".into()))?;
        if guard.cache.is_fresh(server_key, now) {
            Ok(Some(Arc::clone(&guard.cache)))
        } else {
            Ok(None)
        }
    }

    /// Ensure the local metadata catalog is synced for `server_key`.
    /// Uses an async mutex so concurrent requests share one sync pass.
    pub async fn ensure_synced(
        &self,
        server: Arc<dyn MusicServer>,
        server_key: &str,
        force: bool,
    ) -> Result<Arc<CatalogCache>> {
        let now = now_ms();
        if !force {
            if let Some(current) = self.fresh_snapshot_if_valid(server_key, now)? {
                return Ok(current);
            }
        }

        let _sync_guard = self.sync_lock.lock().await;
        // Re-check after acquiring the lock in case another caller just finished syncing.
        let now = now_ms();
        if !force {
            if let Some(current) = self.fresh_snapshot_if_valid(server_key, now)? {
                return Ok(current);
            }
        }

        let mut songs = Vec::new();
        let mut seen_ids = HashSet::new();
        for page in 0..MAX_SONG_PAGES {
            let offset = page * SONG_PAGE_SIZE;
            let batch = server.songs_page("", SONG_PAGE_SIZE, offset).await?;
            let batch_len = batch.len();
            for song in batch {
                if !song.id.is_empty() && seen_ids.insert(song.id.clone()) {
                    songs.push(song);
                }
            }
            if batch_len < SONG_PAGE_SIZE as usize {
                break;
            }
        }

        let (starred_res, playlists_res) = tokio::join!(server.starred(), server.playlists());

        let (starred_song_ids, starred_album_ids, starred_artist_ids) = match starred_res {
            Ok(res) => (
                res.songs.into_iter().map(|s| s.id).collect(),
                res.albums.into_iter().map(|a| a.id).collect(),
                res.artists.into_iter().map(|a| a.id).collect(),
            ),
            Err(_) => (HashSet::new(), HashSet::new(), HashSet::new()),
        };

        let playlists = if let Ok(list) = playlists_res {
            let playlist_ids: Vec<String> = list
                .into_iter()
                .take(MAX_PLAYLISTS_TO_SYNC)
                .filter(|pl| pl.song_count.unwrap_or(0) > 0)
                .map(|pl| pl.id)
                .collect();
            let details = stream::iter(playlist_ids)
                .map(|pl_id| {
                    let server = Arc::clone(&server);
                    async move { server.playlist(&pl_id).await.ok() }
                })
                .buffer_unordered(6)
                .collect::<Vec<_>>()
                .await;
            let mut out = Vec::with_capacity(details.len());
            for detail in details.into_iter().flatten() {
                let song_ids: Vec<String> = detail
                    .songs
                    .into_iter()
                    .map(|s| s.id)
                    .filter(|id| !id.is_empty())
                    .collect();
                if !song_ids.is_empty() {
                    out.push(CachedPlaylist {
                        id: detail.playlist.id,
                        name: detail.playlist.name,
                        song_ids,
                    });
                }
            }
            out
        } else {
            Vec::new()
        };

        let next = Arc::new(CatalogCache {
            server_key: server_key.to_string(),
            synced_at: now_ms(),
            songs,
            starred_song_ids,
            starred_album_ids,
            starred_artist_ids,
            playlists,
        });

        let path = self.path.clone();
        let next_for_bg = Arc::clone(&next);
        let features =
            tauri::async_runtime::spawn_blocking(move || -> Result<Arc<Vec<TrackFeatures>>> {
                persist_catalog_to_disk(&path, &next_for_bg)?;
                Ok(Arc::new(build_features(&next_for_bg)))
            })
            .await
            .map_err(|err| HushError::Other(err.to_string()))??;

        let mut guard = self
            .slot
            .lock()
            .map_err(|_| HushError::Other("Catalog cache lock poisoned.".into()))?;
        guard.cache = Arc::clone(&next);
        guard.features = features;
        Ok(next)
    }
}

/// Optional server-side similarity enrichment: asks `similar_songs` for 1–2
/// anchor tracks concurrently (best-effort; silently ignored on error or empty response).
pub async fn fetch_server_similar_boost(
    server: &dyn MusicServer,
    anchor_ids: &[String],
) -> HashSet<String> {
    let futures = anchor_ids
        .iter()
        .take(2)
        .map(|id| server.similar_songs(id, 30));
    let results = join_all(futures).await;
    let mut boosted = HashSet::new();
    for res in results {
        if let Ok(similar) = res {
            for song in similar {
                if !song.id.is_empty() {
                    boosted.insert(song.id);
                }
            }
        }
    }
    boosted
}

// ---------------------------------------------------------------------------
// Text / Metadata Normalization Helpers
// ---------------------------------------------------------------------------

/// Canonicalize a track title so alternate versions / leaks / live recordings
/// (e.g. `"Lucid Dreams (Live)"`, `"Song (v2) [Studio Session]"`,
/// `"Wasted (feat. Lil Uzi Vert)"`) collapse to the same key.
pub fn canonical_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    for ch in lower.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if paren_depth == 0 && bracket_depth == 0 => {
                if ch.is_alphanumeric() || ch.is_whitespace() {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
            }
            _ => {}
        }
    }
    // Strip trailing "feat ..." / "ft ..." if it wasn't wrapped in parentheses.
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    for marker in [" feat ", " ft ", " featuring ", " prod "] {
        if let Some(idx) = collapsed.find(marker) {
            let prefix = collapsed[..idx].trim();
            if !prefix.is_empty() {
                return prefix.to_string();
            }
        }
    }
    collapsed
}

/// Extract all normalized artist names associated with a song:
/// primary artist, multi-artist splits (`•`, `&`, `,`, `feat.`, `ft.`), and
/// featured artists mentioned inside the track title.
pub fn extract_artists(song: &Song) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    let mut push = |raw: &str| {
        let cleaned = raw.trim().to_lowercase();
        if cleaned.len() >= 2 && cleaned != "various artists" && seen.insert(cleaned.clone()) {
            result.push(cleaned);
        }
    };

    if let Some(artist) = song.artist.as_deref() {
        for part in split_people(artist) {
            push(&part);
        }
    }
    if let Some(album_artist) = song.album_artist.as_deref() {
        for part in split_people(album_artist) {
            push(&part);
        }
    }

    // Parse "(feat. X, Y)" / "[ft. X]" from title.
    let lower_title = song.title.to_lowercase();
    for marker in [
        "(feat.",
        "(ft.",
        "[feat.",
        "[ft.",
        "(featuring ",
        " feat. ",
        " ft. ",
    ] {
        if let Some(start) = lower_title.find(marker) {
            let rest = &lower_title[start + marker.len()..];
            let end = rest.find([')', ']']).unwrap_or(rest.len());
            for part in split_people(&rest[..end]) {
                push(&part);
            }
        }
    }

    result
}

/// Primary artist key used for proportional spacing and canonical title dedup.
pub fn primary_artist_key(song: &Song) -> String {
    if let Some(artist) = song.artist.as_deref() {
        if let Some(first) = split_people(artist).into_iter().next() {
            let trimmed = first.trim().to_lowercase();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    song.artist_id
        .as_deref()
        .unwrap_or("unknown")
        .trim()
        .to_lowercase()
}

/// Extract normalized contributor/producer/composer names from OpenSubsonic tags.
pub fn extract_contributors(song: &Song) -> Vec<String> {
    let primary = primary_artist_key(song);
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for c in &song.contributors {
        let role = c.role.to_lowercase();
        // Skip generic performer credit if it just repeats the primary artist.
        let is_performer = role == "performer" || role == "artist";
        for part in split_people(&c.artist.name) {
            let cleaned = part.trim().to_lowercase();
            if cleaned.len() < 3 {
                continue;
            }
            if is_performer && cleaned == primary {
                continue;
            }
            if seen.insert(cleaned.clone()) {
                result.push(cleaned);
            }
        }
    }
    result
}

/// Extract all normalized genres from both `song.genre` and OpenSubsonic `song.genres`.
pub fn extract_genres(song: &Song) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |raw: &str| {
        for part in raw.split(['/', ';', ',']) {
            let cleaned = part.trim().to_lowercase();
            if cleaned.len() >= 2
                && cleaned != "musik"
                && cleaned != "music"
                && seen.insert(cleaned.clone())
            {
                out.push(cleaned);
            }
        }
    };
    if let Some(g) = song.genre.as_deref() {
        add(g);
    }
    for g in &song.genres {
        add(&g.name);
    }
    out
}

fn split_people(raw: &str) -> Vec<String> {
    let normalized = raw
        .replace(" feat. ", ",")
        .replace(" feat ", ",")
        .replace(" ft. ", ",")
        .replace(" ft ", ",")
        .replace(" featuring ", ",")
        .replace(" with ", ",")
        .replace(" & ", ",")
        .replace(" • ", ",")
        .replace(['•', ';'], ",");
    normalized
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

// ---------------------------------------------------------------------------
// Precomputed Track Features & Taste Profile
// ---------------------------------------------------------------------------

pub(crate) struct TrackFeatures {
    idx: usize,
    primary_artist: String,
    artists: Vec<String>,
    genres: Vec<String>,
    contributors: Vec<String>,
    album_key: String,
    canon_key: (String, String),
    year: Option<u32>,
    track_gain: Option<f64>,
    starred: bool,
    server_plays: u32,
}

#[derive(Default)]
struct TrackHistory {
    plays: u32,
    skips: u32,
    last_played_at: u64,
    completion_sum: f64,
    completion_count: u32,
}

struct TasteProfile {
    has_history: bool,
    artist_affinity: HashMap<String, f64>,
    artist_share: HashMap<String, f64>,
    genre_affinity: HashMap<String, f64>,
    album_affinity: HashMap<String, f64>,
    contributor_affinity: HashMap<String, f64>,
    year_affinity: HashMap<u32, f64>,
    hour_artist_affinity: HashMap<String, f64>,
    hour_genre_affinity: HashMap<String, f64>,
    track_history: HashMap<String, TrackHistory>,
    /// Item-to-item co-occurrence (session + playlist).
    song_cooccur: HashMap<String, HashMap<String, f64>>,
    /// Artist-to-artist co-occurrence (session + collaborations).
    artist_cooccur: HashMap<String, HashMap<String, f64>>,
    /// Top anchor song IDs to compare similarity against.
    anchor_songs: Vec<(String, f64)>,
}

fn normalize_map(map: &mut HashMap<String, f64>) {
    let max = map.values().copied().fold(0.0_f64, f64::max);
    if max > 0.0 {
        for val in map.values_mut() {
            *val /= max;
        }
    }
}

fn normalize_u32_map(map: &mut HashMap<u32, f64>) {
    let max = map.values().copied().fold(0.0_f64, f64::max);
    if max > 0.0 {
        for val in map.values_mut() {
            *val /= max;
        }
    }
}

fn circular_hour_weight(event_hour: u32, target_hour: u32) -> f64 {
    let diff = event_hour.abs_diff(target_hour);
    let dist = diff.min(24 - diff) as f64;
    // Gaussian with sigma = 3.0 hours.
    (-0.5 * (dist / 3.0).powi(2)).exp()
}

fn build_features(cache: &CatalogCache) -> Vec<TrackFeatures> {
    cache
        .songs
        .iter()
        .enumerate()
        .map(|(idx, song)| {
            let primary_artist = primary_artist_key(song);
            let artists = extract_artists(song);
            let genres = extract_genres(song);
            let contributors = extract_contributors(song);
            let album_key = song
                .album_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| song.album.as_deref().unwrap_or("").trim().to_lowercase());
            let canon_key = (primary_artist.clone(), canonical_title(&song.title));
            let starred = song.starred.is_some()
                || cache.starred_song_ids.contains(&song.id)
                || song
                    .album_id
                    .as_deref()
                    .is_some_and(|id| cache.starred_album_ids.contains(id));
            TrackFeatures {
                idx,
                primary_artist,
                artists,
                genres,
                contributors,
                album_key,
                canon_key,
                year: song.year.filter(|&y| (1900..=2100).contains(&y)),
                track_gain: song.replay_gain.as_ref().and_then(|rg| rg.track_gain),
                starred,
                server_plays: song.play_count.unwrap_or(0),
            }
        })
        .collect()
}

fn build_taste_profile(
    cache: &CatalogCache,
    features: &[TrackFeatures],
    events: &[PlayEvent],
    local_hour: Option<u32>,
    now: u64,
) -> TasteProfile {
    let by_id: HashMap<&str, &TrackFeatures> = features
        .iter()
        .map(|f| (cache.songs[f.idx].id.as_str(), f))
        .collect();

    let mut artist_affinity: HashMap<String, f64> = HashMap::new();
    let mut artist_raw_ms: HashMap<String, f64> = HashMap::new();
    let mut genre_affinity: HashMap<String, f64> = HashMap::new();
    let mut album_affinity: HashMap<String, f64> = HashMap::new();
    let mut contributor_affinity: HashMap<String, f64> = HashMap::new();
    let mut year_affinity: HashMap<u32, f64> = HashMap::new();
    let mut hour_artist_affinity: HashMap<String, f64> = HashMap::new();
    let mut hour_genre_affinity: HashMap<String, f64> = HashMap::new();
    let mut track_history: HashMap<String, TrackHistory> = HashMap::new();
    let mut song_cooccur: HashMap<String, HashMap<String, f64>> = HashMap::new();
    let mut artist_cooccur: HashMap<String, HashMap<String, f64>> = HashMap::new();
    let mut song_recency_weight: HashMap<String, f64> = HashMap::new();

    // Sort events chronologically for session co-occurrence.
    let mut sorted_events: Vec<&PlayEvent> = events.iter().collect();
    sorted_events.sort_by_key(|e| e.at);

    let mut prev_good: Option<(&PlayEvent, String)> = None;
    let mut total_artist_weight = 0.0_f64;

    for ev in &sorted_events {
        let age_days = (now.saturating_sub(ev.at) as f64 / DAY_MS).max(0.0);
        // Blend fast-adapting recent taste (21d half-life) + long-term baseline (180d).
        let decay = 0.65 * (-age_days * (2.0_f64.ln() / 21.0)).exp()
            + 0.35 * (-age_days * (2.0_f64.ln() / 180.0)).exp();

        let completion = ev
            .duration_ms
            .filter(|&d| d > 0)
            .map(|d| (ev.played_ms as f64 / d as f64).clamp(0.0, 1.0));
        let is_skip = ev.played_ms < MIN_PLAY_MS
            || completion.is_some_and(|c| c < 0.25 && ev.played_ms < 45_000);

        let entry = track_history.entry(ev.song_id.clone()).or_default();
        if ev.at > entry.last_played_at {
            entry.last_played_at = ev.at;
        }
        if !ev.listen_together_guest {
            if let Some(c) = completion {
                entry.completion_sum += c;
                entry.completion_count += 1;
            }
        }
        if is_skip {
            // Host controls skips during Listen Together; don't penalize the guest's profile.
            if !ev.listen_together_guest {
                entry.skips += 1;
            }
            continue;
        }

        let guest_scale = if ev.listen_together_guest {
            LISTEN_TOGETHER_GUEST_WEIGHT
        } else {
            1.0
        };
        if !ev.listen_together_guest {
            entry.plays += 1;
        }
        let play_weight = decay * (0.7 + 0.3 * completion.unwrap_or(0.85)) * guest_scale;
        *song_recency_weight.entry(ev.song_id.clone()).or_insert(0.0) += play_weight;

        let feat = by_id.get(ev.song_id.as_str()).copied();
        let primary_artist = feat
            .map(|f| f.primary_artist.clone())
            .unwrap_or_else(|| ev.artist.trim().to_lowercase());

        if !primary_artist.is_empty() {
            *artist_affinity.entry(primary_artist.clone()).or_insert(0.0) += play_weight;
            *artist_raw_ms.entry(primary_artist.clone()).or_insert(0.0) += play_weight;
            total_artist_weight += play_weight;
        }

        if let Some(f) = feat {
            for a in &f.artists {
                if a != &primary_artist {
                    *artist_affinity.entry(a.clone()).or_insert(0.0) += play_weight * 0.45;
                }
            }
            for g in &f.genres {
                *genre_affinity.entry(g.clone()).or_insert(0.0) += play_weight;
            }
            if !f.album_key.is_empty() {
                *album_affinity.entry(f.album_key.clone()).or_insert(0.0) += play_weight;
            }
            for c in &f.contributors {
                *contributor_affinity.entry(c.clone()).or_insert(0.0) += play_weight;
            }
            if let Some(y) = f.year {
                *year_affinity.entry(y).or_insert(0.0) += play_weight;
            }
        } else {
            for g in ev.genre.split(['/', ';', ',']) {
                let cleaned = g.trim().to_lowercase();
                if cleaned.len() >= 2 && cleaned != "musik" {
                    *genre_affinity.entry(cleaned).or_insert(0.0) += play_weight;
                }
            }
            if !ev.album_id.is_empty() {
                *album_affinity.entry(ev.album_id.clone()).or_insert(0.0) += play_weight;
            }
        }

        if let Some(target_hour) = local_hour {
            let hw = circular_hour_weight(ev.hour, target_hour) * play_weight;
            if !primary_artist.is_empty() {
                *hour_artist_affinity
                    .entry(primary_artist.clone())
                    .or_insert(0.0) += hw;
            }
            if let Some(f) = feat {
                for g in &f.genres {
                    *hour_genre_affinity.entry(g.clone()).or_insert(0.0) += hw;
                }
            }
        }

        // Session co-occurrence with the previous completed solo/host listen.
        if !ev.listen_together_guest {
            if let Some((prev_ev, prev_artist)) = &prev_good {
                if ev.at.saturating_sub(prev_ev.at) <= SESSION_COOCCUR_WINDOW_MS
                    && prev_ev.song_id != ev.song_id
                {
                    let edge_w = play_weight;
                    *song_cooccur
                        .entry(prev_ev.song_id.clone())
                        .or_default()
                        .entry(ev.song_id.clone())
                        .or_insert(0.0) += edge_w;
                    *song_cooccur
                        .entry(ev.song_id.clone())
                        .or_default()
                        .entry(prev_ev.song_id.clone())
                        .or_insert(0.0) += edge_w;
                    if !prev_artist.is_empty()
                        && !primary_artist.is_empty()
                        && prev_artist != &primary_artist
                    {
                        *artist_cooccur
                            .entry(prev_artist.clone())
                            .or_default()
                            .entry(primary_artist.clone())
                            .or_insert(0.0) += edge_w;
                        *artist_cooccur
                            .entry(primary_artist.clone())
                            .or_default()
                            .entry(prev_artist.clone())
                            .or_insert(0.0) += edge_w;
                    }
                }
            }
            prev_good = Some((ev, primary_artist));
        }
    }

    let has_history = track_history.values().map(|h| h.plays).sum::<u32>() >= 5;

    // Incorporate server signals (starred songs/albums & server play counts).
    // When local history is sparse (cold start), these carry full weight;
    // when local history is rich, they still reinforce favorites.
    let server_signal_scale = if has_history { 0.45 } else { 1.0 };
    for f in features {
        let song = &cache.songs[f.idx];
        let mut boost = 0.0;
        if f.starred {
            boost += 2.2 * server_signal_scale;
        }
        if f.server_plays > 0 {
            boost += (1.0 + f.server_plays as f64).ln() * 0.9 * server_signal_scale;
        }
        if boost > 0.0 {
            *song_recency_weight.entry(song.id.clone()).or_insert(0.0) += boost * 0.5;
            *artist_affinity
                .entry(f.primary_artist.clone())
                .or_insert(0.0) += boost;
            *artist_raw_ms.entry(f.primary_artist.clone()).or_insert(0.0) += boost;
            total_artist_weight += boost;
            for g in &f.genres {
                *genre_affinity.entry(g.clone()).or_insert(0.0) += boost;
            }
            if !f.album_key.is_empty() {
                *album_affinity.entry(f.album_key.clone()).or_insert(0.0) += boost * 0.7;
            }
            for c in &f.contributors {
                *contributor_affinity.entry(c.clone()).or_insert(0.0) += boost * 0.8;
            }
            if let Some(y) = f.year {
                *year_affinity.entry(y).or_insert(0.0) += boost * 0.6;
            }
        }

        // Artist collaboration graph from multi-artist / featured credits.
        if f.artists.len() >= 2 {
            for i in 0..f.artists.len() {
                for j in (i + 1)..f.artists.len() {
                    let a = &f.artists[i];
                    let b = &f.artists[j];
                    *artist_cooccur
                        .entry(a.clone())
                        .or_default()
                        .entry(b.clone())
                        .or_insert(0.0) += 0.7;
                    *artist_cooccur
                        .entry(b.clone())
                        .or_default()
                        .entry(a.clone())
                        .or_insert(0.0) += 0.7;
                }
            }
        }
    }

    // Artist listening share (0..1) — used for proportional artist spacing!
    let mut artist_share: HashMap<String, f64> = HashMap::new();
    if total_artist_weight > 0.0 {
        for (artist, w) in &artist_raw_ms {
            artist_share.insert(artist.clone(), (*w / total_artist_weight).clamp(0.0, 1.0));
        }
    } else if !features.is_empty() {
        // Fallback to catalog share if no plays at all yet.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for f in features {
            *counts.entry(f.primary_artist.clone()).or_insert(0) += 1;
        }
        let total = features.len() as f64;
        for (artist, count) in counts {
            artist_share.insert(artist, count as f64 / total);
        }
    }

    normalize_map(&mut artist_affinity);
    normalize_map(&mut genre_affinity);
    normalize_map(&mut album_affinity);
    normalize_map(&mut contributor_affinity);
    normalize_u32_map(&mut year_affinity);
    normalize_map(&mut hour_artist_affinity);
    normalize_map(&mut hour_genre_affinity);

    // Top anchor songs for co-occurrence & server-similar lookup.
    let mut anchors: Vec<(String, f64)> = song_recency_weight.into_iter().collect();
    anchors.sort_by(|a, b| b.1.total_cmp(&a.1));
    anchors.truncate(12);
    let max_anchor = anchors.first().map(|a| a.1).unwrap_or(1.0).max(0.001);
    for (_, w) in &mut anchors {
        *w /= max_anchor;
    }

    TasteProfile {
        has_history,
        artist_affinity,
        artist_share,
        genre_affinity,
        album_affinity,
        contributor_affinity,
        year_affinity,
        hour_artist_affinity,
        hour_genre_affinity,
        track_history,
        song_cooccur,
        artist_cooccur,
        anchor_songs: anchors,
    }
}

/// Pick 1–2 good anchor song IDs to optionally query `similarSongs2` on the server.
pub fn pick_server_similar_seeds(
    cache: &CatalogCache,
    events: &[PlayEvent],
    ctx: &SessionContext,
) -> Vec<String> {
    let mut seeds = Vec::new();
    // Prefer recently liked or most recently played tracks in this session.
    for id in ctx.liked_song_ids.iter().rev() {
        if !seeds.contains(id) {
            seeds.push(id.clone());
        }
        if seeds.len() >= 2 {
            return seeds;
        }
    }
    for id in ctx.recent_song_ids.iter().rev() {
        if !ctx.skipped_song_ids.contains(id) && !seeds.contains(id) {
            seeds.push(id.clone());
        }
        if seeds.len() >= 2 {
            return seeds;
        }
    }
    // Otherwise pick the most recently completed solo/host listen from history.
    for ev in events.iter().rev() {
        if !ev.listen_together_guest
            && ev.played_ms >= MIN_PLAY_MS
            && !ev.song_id.is_empty()
            && !seeds.contains(&ev.song_id)
        {
            seeds.push(ev.song_id.clone());
        }
        if seeds.len() >= 2 {
            return seeds;
        }
    }
    // Cold start: starred song.
    for id in &cache.starred_song_ids {
        if !seeds.contains(id) {
            seeds.push(id.clone());
        }
        if seeds.len() >= 2 {
            break;
        }
    }
    seeds
}

struct SonicCluster {
    centroid: Vec<f32>,
    weight: f64,
}

struct LinearPreferenceProbe {
    weights: Vec<f32>,
    bias: f32,
}

impl LinearPreferenceProbe {
    fn predict_prob(&self, x: &[f32]) -> f64 {
        if x.len() != self.weights.len() {
            return 0.5;
        }
        let mut z = self.bias as f64;
        for (&w, &v) in self.weights.iter().zip(x.iter()) {
            z += w as f64 * v as f64;
        }
        1.0 / (1.0 + (-z.clamp(-12.0, 12.0)).exp())
    }
}

struct SonicTasteModel {
    clusters: Vec<SonicCluster>,
    probe: Option<LinearPreferenceProbe>,
    /// Confidence in [0, 1] scaled by positive/negative training evidence.
    probe_confidence: f64,
}

impl SonicTasteModel {
    #[allow(clippy::too_many_arguments)]
    fn build<V: AsRef<[f32]>>(
        cache: &CatalogCache,
        features: &[TrackFeatures],
        profile: &TasteProfile,
        active_anchors: &[(String, f64)],
        recent_song_ids: &[String],
        skipped_ids: &HashSet<&str>,
        liked_ids: &HashSet<&str>,
        embeddings: &HashMap<String, V>,
    ) -> Option<Self> {
        if embeddings.is_empty() {
            return None;
        }

        // Gather positive embedded tracks (anchors + liked + played/starred).
        let mut pos_weights: HashMap<&str, f64> = HashMap::new();
        for (id, w) in active_anchors {
            if embeddings.contains_key(id.as_str()) {
                *pos_weights.entry(id.as_str()).or_insert(0.0) += *w;
            }
        }
        for f in features {
            let song = &cache.songs[f.idx];
            if !embeddings.contains_key(&song.id) || skipped_ids.contains(song.id.as_str()) {
                continue;
            }
            let hist = profile.track_history.get(&song.id);
            let local_plays = hist.map(|h| h.plays).unwrap_or(0);
            let local_skips = hist.map(|h| h.skips).unwrap_or(0);
            if local_skips >= 2 && local_skips > local_plays {
                continue;
            }
            let mut w = 0.0;
            if liked_ids.contains(song.id.as_str()) {
                w += 2.0;
            }
            if f.starred {
                w += 1.5;
            }
            if local_plays > 0 {
                w += (0.7 + 0.4 * (1.0 + local_plays as f64).ln()).min(2.0);
            } else if f.server_plays >= 2 {
                w += 0.6;
            }
            if w > 0.0 {
                *pos_weights.entry(song.id.as_str()).or_insert(0.0) += w;
            }
        }

        let pos_samples: Vec<(&[f32], f64)> = pos_weights
            .iter()
            .filter_map(|(&id, &w)| embeddings.get(id).map(|v| (v.as_ref(), w)))
            .collect();
        if pos_samples.is_empty() {
            return None;
        }

        let mut clusters = fit_spherical_kmeans(&pos_samples);

        // Session mood locking: if the user has recent non-skipped or liked tracks
        // in the current session with embeddings, softly boost the mood cluster(s)
        // that match the current session vibe so the radio stays coherent instead of
        // ping-ponging across all 5 moods.
        let mut session_vecs: Vec<&[f32]> = Vec::new();
        for id in liked_ids.iter().take(3) {
            if let Some(v) = embeddings.get(*id) {
                session_vecs.push(v.as_ref());
            }
        }
        for id in recent_song_ids.iter().rev().take(3) {
            if !skipped_ids.contains(id.as_str()) {
                if let Some(v) = embeddings.get(id.as_str()) {
                    session_vecs.push(v.as_ref());
                }
            }
        }
        if !session_vecs.is_empty() && clusters.len() > 1 {
            let dim = session_vecs[0].len();
            let mut sess_centroid = vec![0.0_f32; dim];
            for v in &session_vecs {
                if v.len() == dim {
                    for (dst, &val) in sess_centroid.iter_mut().zip(v.iter()) {
                        *dst += val;
                    }
                }
            }
            let norm = sess_centroid.iter().map(|&x| x * x).sum::<f32>().sqrt();
            if norm > 1e-8 {
                for x in &mut sess_centroid {
                    *x /= norm;
                }
                for c in &mut clusters {
                    let s_match =
                        crate::embeddings::cosine_similarity(&c.centroid, &sess_centroid).max(0.0);
                    // Blend long-term cluster share with active session mood alignment.
                    c.weight = (c.weight * 0.55 + s_match * 0.45).clamp(0.0, 1.0);
                }
                let max_w = clusters
                    .iter()
                    .map(|c| c.weight)
                    .fold(0.0_f64, f64::max)
                    .max(1e-6);
                for c in &mut clusters {
                    c.weight = (c.weight / max_w).clamp(0.0, 1.0);
                }
            }
        }

        // Build labeled dataset for the class-balanced L2-regularized personal
        // preference probe. Always include a deterministic background sample of
        // low-affinity unplayed embedded tracks alongside explicit skips to prevent
        // exposure bias (where skips occur mainly in the user's most-played genre).
        let mut train: Vec<(&[f32], f64, f64)> = Vec::new();
        for &(vec, w) in &pos_samples {
            train.push((vec, 1.0, w.clamp(0.4, 2.5)));
        }

        let mut explicit_negs: Vec<(&[f32], f64)> = Vec::new();
        for f in features {
            let song = &cache.songs[f.idx];
            let Some(vec) = embeddings.get(&song.id) else {
                continue;
            };
            if skipped_ids.contains(song.id.as_str()) {
                explicit_negs.push((vec.as_ref(), 1.4));
                continue;
            }
            if let Some(hist) = profile.track_history.get(&song.id) {
                if hist.skips >= 2 && hist.skips > hist.plays && !f.starred {
                    explicit_negs.push((vec.as_ref(), 1.0));
                }
            }
        }

        // Gather unplayed, low-affinity embedded tracks across the library as
        // contrastive background negatives (PU-learning style).
        let mut bg_pool: Vec<&[f32]> = Vec::new();
        for f in features {
            let song = &cache.songs[f.idx];
            if pos_weights.contains_key(song.id.as_str())
                || skipped_ids.contains(song.id.as_str())
                || f.starred
                || f.server_plays > 0
            {
                continue;
            }
            if profile.track_history.contains_key(&song.id) {
                continue;
            }
            let Some(vec) = embeddings.get(&song.id) else {
                continue;
            };
            let a_aff = profile
                .artist_affinity
                .get(&f.primary_artist)
                .copied()
                .unwrap_or(0.0);
            if a_aff < 0.15 {
                bg_pool.push(vec.as_ref());
            }
        }

        let target_bg = pos_samples.len().clamp(10, 48).min(bg_pool.len());
        let mut bg_negs: Vec<&[f32]> = Vec::with_capacity(target_bg);
        if target_bg > 0 {
            let step = bg_pool.len() as f64 / target_bg as f64;
            for i in 0..target_bg {
                let idx = ((i as f64 * step).floor() as usize).min(bg_pool.len() - 1);
                bg_negs.push(bg_pool[idx]);
            }
        }

        // Balance explicit skips vs. background negatives: when explicit skips are
        // few, cap their share of negative mass so a handful of skips in the user's
        // favorite genre can't invert the entire genre negative.
        let bg_total_w = bg_negs.len() as f64 * 0.45;
        let explicit_raw_w: f64 = explicit_negs.iter().map(|&(_, w)| w).sum();
        let explicit_scale = if bg_total_w > 0.0 && explicit_raw_w > 0.0 {
            let max_explicit_share = (explicit_negs.len() as f64 / 20.0).clamp(0.25, 0.70);
            let max_explicit_w = bg_total_w * (max_explicit_share / (1.0 - max_explicit_share));
            (max_explicit_w / explicit_raw_w).min(1.0)
        } else {
            1.0
        };

        for (vec, w) in &explicit_negs {
            train.push((*vec, -1.0, *w * explicit_scale));
        }
        for vec in &bg_negs {
            train.push((*vec, -1.0, 0.45));
        }

        let total_negs = explicit_negs.len() + bg_negs.len();
        let probe = if pos_samples.len() >= 4 && total_negs >= 2 {
            fit_logistic_probe(&train)
        } else {
            None
        };
        let probe_confidence = (pos_samples.len() as f64 / 20.0).clamp(0.35, 1.0);

        Some(Self {
            clusters,
            probe,
            probe_confidence,
        })
    }

    fn cluster_similarity(&self, vec: &[f32]) -> f64 {
        self.clusters
            .iter()
            .map(|c| {
                let sim = crate::embeddings::cosine_similarity(&c.centroid, vec).max(0.0);
                sim * (0.68 + 0.32 * c.weight)
            })
            .fold(0.0_f64, f64::max)
    }

    fn preference_prob(&self, vec: &[f32]) -> Option<f64> {
        self.probe.as_ref().map(|p| p.predict_prob(vec))
    }
}

fn fit_spherical_kmeans(samples: &[(&[f32], f64)]) -> Vec<SonicCluster> {
    let dim = samples[0].0.len();
    let k = (samples.len() / 6).clamp(1, 5).min(samples.len());

    // Deterministic farthest-point initialization starting from highest-weight sample.
    let mut best_start = 0usize;
    for (i, &(_, w)) in samples.iter().enumerate() {
        if w > samples[best_start].1 {
            best_start = i;
        }
    }
    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(k);
    centroids.push(samples[best_start].0.to_vec());

    while centroids.len() < k {
        let mut farthest_idx = 0usize;
        let mut farthest_dist = f64::NEG_INFINITY;
        for (i, &(vec, _)) in samples.iter().enumerate() {
            let max_sim = centroids
                .iter()
                .map(|c| crate::embeddings::cosine_similarity(c, vec))
                .fold(f64::NEG_INFINITY, f64::max);
            let dist = 1.0 - max_sim;
            if dist > farthest_dist {
                farthest_dist = dist;
                farthest_idx = i;
            }
        }
        centroids.push(samples[farthest_idx].0.to_vec());
    }

    let mut cluster_weights = vec![0.0_f64; k];
    let mut cluster_counts = vec![0usize; k];
    for _iter in 0..8 {
        let mut sums = vec![vec![0.0_f32; dim]; k];
        cluster_weights.fill(0.0);
        cluster_counts.fill(0);
        for &(vec, w) in samples {
            let mut best_c = 0usize;
            let mut best_sim = f64::NEG_INFINITY;
            for (ci, c) in centroids.iter().enumerate() {
                let sim = crate::embeddings::cosine_similarity(c, vec);
                if sim > best_sim {
                    best_sim = sim;
                    best_c = ci;
                }
            }
            cluster_weights[best_c] += w;
            cluster_counts[best_c] += 1;
            let wf = w as f32;
            for (dst, &val) in sums[best_c].iter_mut().zip(vec.iter()) {
                *dst += val * wf;
            }
        }
        for ci in 0..k {
            if cluster_weights[ci] > 0.0 {
                let norm = sums[ci].iter().map(|&x| x * x).sum::<f32>().sqrt();
                if norm > 1e-8 {
                    for x in &mut sums[ci] {
                        *x /= norm;
                    }
                    centroids[ci] = std::mem::take(&mut sums[ci]);
                }
            }
        }
    }

    // Drop singleton outlier clusters when multiple clusters exist so a single
    // stray listen cannot hijack one of the mood centroids.
    let has_multi_member = cluster_counts.iter().any(|&c| c >= 2);
    let min_members = if k > 1 && has_multi_member { 2 } else { 1 };

    let max_w = cluster_weights
        .iter()
        .zip(cluster_counts.iter())
        .filter(|(_, &cnt)| cnt >= min_members)
        .map(|(&w, _)| w)
        .fold(0.0_f64, f64::max)
        .max(1e-6);

    centroids
        .into_iter()
        .zip(cluster_weights)
        .zip(cluster_counts)
        .filter(|((_, w), cnt)| *w > 0.0 && *cnt >= min_members)
        .map(|((centroid, w), _)| SonicCluster {
            centroid,
            weight: (w / max_w).clamp(0.0, 1.0),
        })
        .collect()
}

/// Fit a class-balanced L2-regularized logistic regression probe
/// (`P(like | embedding)`) in pure Rust via batch gradient descent.
fn fit_logistic_probe(train: &[(&[f32], f64, f64)]) -> Option<LinearPreferenceProbe> {
    let dim = train.first()?.0.len();
    if dim == 0 {
        return None;
    }

    // Class-balance positive and negative total weights (0.5 each) so a large
    // positive/negative imbalance doesn't push `bias` to predict ~90% for everything.
    let pos_w: f64 = train
        .iter()
        .filter(|&&(_, y, _)| y > 0.0)
        .map(|&(_, _, w)| w)
        .sum();
    let neg_w: f64 = train
        .iter()
        .filter(|&&(_, y, _)| y < 0.0)
        .map(|&(_, _, w)| w)
        .sum();
    if pos_w <= 0.0 || neg_w <= 0.0 {
        return None;
    }

    let mut weights = vec![0.0_f32; dim];
    let mut bias = 0.0_f32;
    let lambda = 0.03_f64;
    let lr = 1.2_f64;

    let mut grad_w = vec![0.0_f64; dim];
    for _epoch in 0..45 {
        grad_w.fill(0.0);
        let mut grad_b = 0.0_f64;

        for &(x, y, sample_w) in train {
            if x.len() != dim {
                continue;
            }
            let mut z = bias as f64;
            for (&w, &v) in weights.iter().zip(x.iter()) {
                z += w as f64 * v as f64;
            }
            // Derivative of log(1 + exp(-y * z)) w.r.t. z is -y * sigmoid(-y * z).
            let margin = (-y * z).clamp(-12.0, 12.0);
            let err = -y / (1.0 + (-margin).exp());
            let class_norm = if y > 0.0 {
                0.5 * (sample_w / pos_w)
            } else {
                0.5 * (sample_w / neg_w)
            };
            let coeff = class_norm * err;
            grad_b += coeff;
            for (g, &v) in grad_w.iter_mut().zip(x.iter()) {
                *g += coeff * v as f64;
            }
        }

        for (w, &g) in weights.iter_mut().zip(grad_w.iter()) {
            let step = g + lambda * (*w as f64);
            *w -= (lr * step) as f32;
        }
        bias -= (lr * grad_b) as f32;
    }

    Some(LinearPreferenceProbe { weights, bias })
}

// ---------------------------------------------------------------------------
// Core Recommendation Generator
// ---------------------------------------------------------------------------

pub fn generate_recommendations<V: AsRef<[f32]>>(
    cache: &CatalogCache,
    events: &[PlayEvent],
    ctx: &SessionContext,
    server_similar_ids: &HashSet<String>,
    embeddings: &HashMap<String, V>,
    now: u64,
) -> ForYouResponse {
    if cache.songs.is_empty() {
        return ForYouResponse {
            mode: ctx.mode,
            tracks: Vec::new(),
            catalog_size: 0,
            synced_at: cache.synced_at,
            subtitle: "Library is empty".to_string(),
        };
    }
    let features = build_features(cache);
    generate_recommendations_with_features(
        cache,
        &features,
        events,
        ctx,
        server_similar_ids,
        embeddings,
        now,
    )
}

pub(crate) fn generate_recommendations_with_features<V: AsRef<[f32]>>(
    cache: &CatalogCache,
    features: &[TrackFeatures],
    events: &[PlayEvent],
    ctx: &SessionContext,
    server_similar_ids: &HashSet<String>,
    embeddings: &HashMap<String, V>,
    now: u64,
) -> ForYouResponse {
    let limit = ctx.limit.unwrap_or(25).clamp(1, 60);
    if cache.songs.is_empty() {
        return ForYouResponse {
            mode: ctx.mode,
            tracks: Vec::new(),
            catalog_size: 0,
            synced_at: cache.synced_at,
            subtitle: "Library is empty".to_string(),
        };
    }

    let profile = build_taste_profile(cache, features, events, ctx.local_hour, now);
    let idx_by_id: HashMap<&str, usize> = cache
        .songs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();

    let exclude_ids: HashSet<&str> = ctx.exclude_song_ids.iter().map(|s| s.as_str()).collect();
    let skipped_ids: HashSet<&str> = ctx.skipped_song_ids.iter().map(|s| s.as_str()).collect();
    let liked_ids: HashSet<&str> = ctx.liked_song_ids.iter().map(|s| s.as_str()).collect();

    // Canonical titles already heard/queued in this session (avoid leak/live duplicates).
    let mut used_canon_keys: HashSet<(String, String)> = HashSet::new();
    for id in ctx
        .exclude_song_ids
        .iter()
        .chain(ctx.recent_song_ids.iter())
        .chain(ctx.skipped_song_ids.iter())
    {
        if let Some(&idx) = idx_by_id.get(id.as_str()) {
            used_canon_keys.insert(features[idx].canon_key.clone());
        }
    }

    // Live session steering maps from skips & likes.
    let mut skip_artist_penalty: HashMap<String, f64> = HashMap::new();
    let mut skip_album_penalty: HashMap<String, f64> = HashMap::new();
    let mut skip_genre_penalty: HashMap<String, f64> = HashMap::new();
    for id in &ctx.skipped_song_ids {
        if let Some(&idx) = idx_by_id.get(id.as_str()) {
            let f = &features[idx];
            *skip_artist_penalty
                .entry(f.primary_artist.clone())
                .or_insert(0.0) += 0.35;
            if !f.album_key.is_empty() {
                *skip_album_penalty.entry(f.album_key.clone()).or_insert(0.0) += 0.55;
            }
            for g in &f.genres {
                *skip_genre_penalty.entry(g.clone()).or_insert(0.0) += 0.18;
            }
        }
    }

    // Build active session anchors (liked tracks + recent non-skipped tracks + top history anchors).
    let mut active_anchors: Vec<(String, f64)> = Vec::new();
    for id in &ctx.liked_song_ids {
        active_anchors.push((id.clone(), 1.35));
    }
    for (i, id) in ctx.recent_song_ids.iter().rev().take(4).enumerate() {
        if !skipped_ids.contains(id.as_str()) {
            active_anchors.push((id.clone(), 0.9 - i as f64 * 0.15));
        }
    }
    for (id, w) in profile.anchor_songs.iter().take(6) {
        active_anchors.push((id.clone(), *w * 0.65));
    }

    // Also derive session-liked artists & contributors for immediate steering.
    let mut session_artist_boost: HashMap<String, f64> = HashMap::new();
    let mut session_contrib_boost: HashMap<String, f64> = HashMap::new();
    for (id, w) in &active_anchors {
        if let Some(&idx) = idx_by_id.get(id.as_str()) {
            let f = &features[idx];
            *session_artist_boost
                .entry(f.primary_artist.clone())
                .or_insert(0.0) += *w * 0.25;
            for c in &f.contributors {
                *session_contrib_boost.entry(c.clone()).or_insert(0.0) += *w * 0.35;
            }
        }
    }

    // Anchor-only playlist co-occurrence pass: O(P * N) instead of O(P * N^2).
    let mut playlist_cooccur: HashMap<&str, f64> = HashMap::new();
    let mut anchor_weights: HashMap<&str, f64> = HashMap::new();
    for (id, w) in &active_anchors {
        *anchor_weights.entry(id.as_str()).or_insert(0.0) += *w;
    }
    if !anchor_weights.is_empty() {
        for pl in &cache.playlists {
            let n = pl.song_ids.len();
            if !(2..=250).contains(&n) {
                continue;
            }
            let mut total_anchor_w = 0.0_f64;
            let mut present_anchors: Vec<(&str, f64)> = Vec::new();
            for sid in &pl.song_ids {
                if let Some(&aw) = anchor_weights.get(sid.as_str()) {
                    total_anchor_w += aw;
                    present_anchors.push((sid.as_str(), aw));
                }
            }
            if total_anchor_w == 0.0 {
                continue;
            }
            let w = 1.5 / (n as f64).sqrt();
            for sid in &pl.song_ids {
                let self_w: f64 = present_anchors
                    .iter()
                    .filter(|&&(aid, _)| aid == sid.as_str())
                    .map(|&(_, aw)| aw)
                    .sum();
                let contrib = (total_anchor_w - self_w) * w;
                if contrib > 0.0 {
                    *playlist_cooccur.entry(sid.as_str()).or_insert(0.0) += contrib;
                }
            }
        }
    }

    // Build multi-cluster sonic moods + L2-regularized personal preference probe
    // from cached Discogs-EffNet audio embeddings.
    let sonic_model = SonicTasteModel::build(
        cache,
        features,
        &profile,
        &active_anchors,
        &ctx.recent_song_ids,
        &skipped_ids,
        &liked_ids,
        embeddings,
    );

    // Compute baseline cluster similarity across embedded candidates once and
    // cache per-track similarity so the main scoring pass doesn't recompute it.
    let mut cached_sonic_sim: Vec<f64> = if sonic_model.is_some() {
        vec![f64::NAN; features.len()]
    } else {
        Vec::new()
    };
    let sonic_baseline: f64 = if let Some(model) = &sonic_model {
        let mut sum = 0.0_f64;
        let mut count = 0usize;
        for f in features {
            let song = &cache.songs[f.idx];
            if exclude_ids.contains(song.id.as_str()) || skipped_ids.contains(song.id.as_str()) {
                continue;
            }
            if let Some(vec) = embeddings.get(&song.id) {
                let sim = model.cluster_similarity(vec.as_ref());
                cached_sonic_sim[f.idx] = sim;
                sum += sim;
                count += 1;
            }
        }
        if count >= 4 {
            (sum / count as f64).clamp(0.35, 0.95)
        } else {
            0.60
        }
    } else {
        0.60
    };

    // Score every eligible candidate track in the library.
    struct ScoredCandidate {
        idx: usize,
        base_score: f64,
        reason: String,
    }

    let mut candidates: Vec<ScoredCandidate> = Vec::with_capacity(features.len());
    for f in features {
        let song = &cache.songs[f.idx];
        if exclude_ids.contains(song.id.as_str()) || skipped_ids.contains(song.id.as_str()) {
            continue;
        }
        if used_canon_keys.contains(&f.canon_key) {
            continue;
        }

        let hist = profile.track_history.get(&song.id);
        let local_plays = hist.map(|h| h.plays).unwrap_or(0);
        let local_skips = hist.map(|h| h.skips).unwrap_or(0);
        let total_plays = local_plays + f.server_plays;
        let days_since_played = hist
            .filter(|h| h.last_played_at > 0)
            .map(|h| now.saturating_sub(h.last_played_at) as f64 / DAY_MS);

        // Component signals (each roughly 0.0 .. 1.0):
        let artist_aff = f
            .artists
            .iter()
            .filter_map(|a| profile.artist_affinity.get(a))
            .copied()
            .fold(0.0_f64, f64::max);

        let genre_aff = if f.genres.is_empty() {
            0.0
        } else {
            f.genres
                .iter()
                .filter_map(|g| profile.genre_affinity.get(g))
                .sum::<f64>()
                / f.genres.len() as f64
        };

        let album_aff = profile
            .album_affinity
            .get(&f.album_key)
            .copied()
            .unwrap_or(0.0);

        let contrib_aff = f
            .contributors
            .iter()
            .map(|c| {
                let base = profile.contributor_affinity.get(c).copied().unwrap_or(0.0);
                let sess = session_contrib_boost.get(c).copied().unwrap_or(0.0);
                (base + sess).min(1.2)
            })
            .fold(0.0_f64, f64::max);

        let year_aff = f
            .year
            .map(|y| {
                // Smooth over ±2 years so nearby eras reinforce each other.
                let mut best = 0.0_f64;
                for dy in -2i32..=2 {
                    let target = (y as i32 + dy) as u32;
                    if let Some(&v) = profile.year_affinity.get(&target) {
                        let w = v * (1.0 - (dy.abs() as f64) * 0.22);
                        if w > best {
                            best = w;
                        }
                    }
                }
                best
            })
            .unwrap_or(0.0);

        let hour_aff = {
            let ha = profile
                .hour_artist_affinity
                .get(&f.primary_artist)
                .copied()
                .unwrap_or(0.0);
            let hg = if f.genres.is_empty() {
                0.0
            } else {
                f.genres
                    .iter()
                    .filter_map(|g| profile.hour_genre_affinity.get(g))
                    .sum::<f64>()
                    / f.genres.len() as f64
            };
            (ha * 0.55 + hg * 0.45).min(1.0)
        };

        // Co-occurrence score against active anchors (songs, playlists & artists).
        let mut cooccur_score = playlist_cooccur
            .get(song.id.as_str())
            .copied()
            .unwrap_or(0.0);
        for (anchor_id, anchor_w) in &active_anchors {
            if let Some(edges) = profile.song_cooccur.get(anchor_id) {
                if let Some(&edge_w) = edges.get(&song.id) {
                    cooccur_score += edge_w * anchor_w;
                }
            }
            if let Some(&a_idx) = idx_by_id.get(anchor_id.as_str()) {
                let anchor_artist = &features[a_idx].primary_artist;
                if let Some(edges) = profile.artist_cooccur.get(anchor_artist) {
                    for a in &f.artists {
                        if let Some(&edge_w) = edges.get(a) {
                            cooccur_score += edge_w * anchor_w * 0.45;
                        }
                    }
                }
            }
        }
        let cooccur_norm = (1.0 - (-cooccur_score * 0.45).exp()).clamp(0.0, 1.0);

        let server_sim = if server_similar_ids.contains(&song.id) {
            1.0
        } else {
            0.0
        };

        let sparse_tags_boost = if f.genres.is_empty() && f.contributors.is_empty() {
            1.25
        } else if f.genres.is_empty() || f.contributors.is_empty() {
            1.10
        } else {
            1.0
        };

        let (sonic_sim, sonic_delta, sonic_prob) = match (&sonic_model, embeddings.get(&song.id)) {
            (Some(model), Some(vec)) => {
                let sim = cached_sonic_sim
                    .get(f.idx)
                    .copied()
                    .filter(|v| !v.is_nan())
                    .unwrap_or_else(|| model.cluster_similarity(vec.as_ref()));
                let cluster_delta = (sim - sonic_baseline).clamp(-0.35, 0.35);
                let prob = model.preference_prob(vec.as_ref());
                let raw_delta = if let Some(p) = prob {
                    let probe_delta = ((p - 0.5) * 0.70).clamp(-0.35, 0.35);
                    let probe_w = 0.45 * model.probe_confidence;
                    (1.0 - probe_w) * cluster_delta + probe_w * probe_delta
                } else {
                    cluster_delta
                };
                (
                    sim,
                    (raw_delta * sparse_tags_boost).clamp(-0.40, 0.40),
                    prob,
                )
            }
            _ => (0.0, 0.0, None),
        };

        let starred_score = if f.starred || liked_ids.contains(song.id.as_str()) {
            1.0
        } else {
            0.0
        };

        let familiarity = if total_plays == 0 {
            0.0
        } else {
            ((1.0 + total_plays as f64).ln() / 3.2).clamp(0.0, 1.0)
        };

        let novelty = if total_plays == 0 {
            1.0
        } else if total_plays <= 2 {
            0.55
        } else {
            0.0
        };

        // Rediscovery: loved before (plays >= 2 or starred), untouched for 21+ days.
        let rediscovery = match days_since_played {
            Some(days) if days >= 21.0 && (total_plays >= 2 || f.starred) => {
                ((days - 21.0) / 90.0).clamp(0.25, 1.0)
                    * (0.5 + 0.5 * familiarity.max(starred_score))
            }
            None if f.server_plays >= 3 || (f.starred && local_plays == 0) => 0.65,
            _ => 0.0,
        };

        // Fatigue penalty if played very recently (< 36 hours).
        let fatigue_penalty = match days_since_played {
            Some(days) if days < 0.25 => 0.95,
            Some(days) if days < 1.5 => 0.45 * (1.0 - days / 1.5),
            _ => 0.0,
        };

        // Chronic skip penalty: a single "not right now" skip only adds a mild
        // dip, while repeated skips (>= 3 with high skip ratio) penalize strongly.
        let skip_ratio_penalty = if local_skips > 0 {
            let ratio = local_skips as f64 / (local_plays + local_skips) as f64;
            if local_skips >= 3 && ratio >= 0.60 {
                ratio * 0.65
            } else if local_skips >= 2 && ratio >= 0.50 {
                ratio * 0.30
            } else {
                ratio * 0.14
            }
        } else {
            0.0
        };

        // Live session steering penalties/boosts.
        let session_skip_pen = skip_artist_penalty
            .get(&f.primary_artist)
            .copied()
            .unwrap_or(0.0)
            .min(0.9)
            + skip_album_penalty
                .get(&f.album_key)
                .copied()
                .unwrap_or(0.0)
                .min(0.8)
            + f.genres
                .iter()
                .filter_map(|g| skip_genre_penalty.get(g))
                .sum::<f64>()
                .min(0.45);
        let session_boost = session_artist_boost
            .get(&f.primary_artist)
            .copied()
            .unwrap_or(0.0)
            .min(0.35);

        // Mode-specific scoring formula.
        let mut score = match ctx.mode {
            ForYouMode::ForYou => {
                0.30 * artist_aff
                    + 0.16 * genre_aff
                    + 0.10 * album_aff
                    + 0.14 * contrib_aff
                    + 0.06 * year_aff
                    + 0.14 * hour_aff
                    + 0.26 * cooccur_norm
                    + 0.24 * server_sim
                    + 0.65 * sonic_delta
                    + 0.18 * starred_score
                    + 0.12 * familiarity
                    + 0.14 * novelty * (0.35 + 0.65 * artist_aff.max(genre_aff).max(contrib_aff))
                    + 0.18 * rediscovery
                    + session_boost
            }
            ForYouMode::Familiar => {
                0.42 * artist_aff
                    + 0.14 * genre_aff
                    + 0.14 * album_aff
                    + 0.12 * contrib_aff
                    + 0.12 * hour_aff
                    + 0.30 * cooccur_norm
                    + 0.18 * server_sim
                    + 0.75 * sonic_delta
                    + 0.32 * starred_score
                    + 0.30 * familiarity
                    + 0.08 * rediscovery
                    + session_boost * 1.2
            }
            ForYouMode::Discovery => {
                // Boost unheard/low-play tracks, especially those linked by genre,
                // producer, collaborator, or similarSongs2 — plus underrepresented artists!
                let artist_share = profile
                    .artist_share
                    .get(&f.primary_artist)
                    .copied()
                    .unwrap_or(0.0);
                let underrep_bonus = (1.0 - (artist_share * 2.5).min(0.85)) * 0.22;
                0.48 * novelty
                    + 0.24 * server_sim
                    + 0.55 * sonic_delta
                    + 0.22 * contrib_aff
                    + 0.20 * genre_aff
                    + 0.18 * cooccur_norm
                    + 0.14 * artist_aff * (0.4 + 0.6 * novelty)
                    + 0.10 * year_aff
                    + 0.08 * hour_aff
                    + underrep_bonus
                    - 0.25 * familiarity
            }
            ForYouMode::Rediscover => {
                0.55 * rediscovery
                    + 0.24 * artist_aff
                    + 0.50 * sonic_delta
                    + 0.16 * starred_score
                    + 0.16 * familiarity
                    + 0.14 * album_aff
                    + 0.12 * cooccur_norm
                    + 0.10 * genre_aff
                    + 0.08 * contrib_aff
            }
        };

        score -= fatigue_penalty + skip_ratio_penalty + session_skip_pen;

        // Pick the clearest human-readable reason for this track.
        let reason = explain_pick(
            ctx.mode,
            song,
            &ExplainSignals {
                rediscovery,
                novelty,
                cooccur: cooccur_norm,
                server_sim,
                sonic_sim,
                sonic_prob,
                contrib_aff,
                starred: starred_score > 0.0,
                artist_aff,
                hour_aff,
                local_hour: ctx.local_hour,
                total_plays,
            },
        );

        candidates.push(ScoredCandidate {
            idx: f.idx,
            base_score: score,
            reason,
        });
    }

    // Pre-sort and keep a generous pool (top 300) for fast greedy flow sequencing.
    candidates.sort_by(|a, b| b.base_score.total_cmp(&a.base_score));
    candidates.truncate(300.max(limit * 6));

    // Seeded PRNG for controlled exploration so refreshes feel fresh.
    let mut rng = SplitMix64::new(
        ctx.seed_offset
            .unwrap_or(now / 1000)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (ctx.mode as u64 + 1)
            ^ (cache.songs.len() as u64),
    );

    // Track recently played/picked items for DJ spacing & transition flow.
    let mut history_window: Vec<usize> = ctx
        .recent_song_ids
        .iter()
        .rev()
        .take(6)
        .filter_map(|id| idx_by_id.get(id.as_str()).copied())
        .collect();
    history_window.reverse();

    let mut picked: Vec<RecommendedTrack> = Vec::with_capacity(limit);
    let mut picked_indices: HashSet<usize> = HashSet::new();
    let mut picked_canon: HashSet<(String, String)> = used_canon_keys;

    let jitter_scale = match ctx.mode {
        ForYouMode::ForYou => 0.14,
        ForYouMode::Familiar => 0.10,
        ForYouMode::Discovery => 0.22,
        ForYouMode::Rediscover => 0.15,
    };

    for _step in 0..limit {
        let prev_feat = history_window.last().map(|&idx| &features[idx]);
        let mut best_pos: Option<usize> = None;
        let mut best_val = f64::NEG_INFINITY;

        for (pos, cand) in candidates.iter().enumerate() {
            if picked_indices.contains(&cand.idx) {
                continue;
            }
            let f = &features[cand.idx];
            if picked_canon.contains(&f.canon_key) {
                continue;
            }

            let mut val = cand.base_score;

            // 1. Proportional artist spacing (respects dominant favorite artists!).
            let artist_share = profile
                .artist_share
                .get(&f.primary_artist)
                .copied()
                .unwrap_or(0.05)
                .clamp(0.02, 0.55);
            let mut artist_pen = 0.0_f64;
            let mut album_pen = 0.0_f64;
            let window_len = history_window.len();
            for (back_i, &h_idx) in history_window.iter().rev().take(5).enumerate() {
                let hf = &features[h_idx];
                let dist = back_i + 1; // 1 = immediately previous track.
                if hf.primary_artist == f.primary_artist {
                    let base_pen = match ctx.mode {
                        // Familiar: allows back-to-back dominant artists, only nudges after 2+ in a row.
                        ForYouMode::Familiar => {
                            if dist == 1 {
                                0.14 * (1.0 - artist_share * 1.1).max(0.15)
                            } else {
                                0.06 / dist as f64
                            }
                        }
                        // For You: dominant artists (e.g. 30% share) get a gentle nudge,
                        // minor artists get normal spacing.
                        ForYouMode::ForYou => {
                            let share_scale = (1.0 - artist_share * 1.15).max(0.25);
                            (0.42 / dist as f64) * share_scale
                        }
                        // Discovery: wider artist variety.
                        ForYouMode::Discovery => 0.72 / dist as f64,
                        ForYouMode::Rediscover => {
                            let share_scale = (1.0 - artist_share * 0.9).max(0.35);
                            (0.48 / dist as f64) * share_scale
                        }
                    };
                    artist_pen += base_pen;
                }
                if !f.album_key.is_empty() && hf.album_key == f.album_key {
                    album_pen += if dist == 1 { 0.45 } else { 0.15 / dist as f64 };
                }
            }
            // Extra check: avoid 3 in a row of the exact same artist even in Familiar mode.
            if window_len >= 2 {
                let last1 = &features[history_window[window_len - 1]];
                let last2 = &features[history_window[window_len - 2]];
                if last1.primary_artist == f.primary_artist
                    && last2.primary_artist == f.primary_artist
                {
                    artist_pen += 0.35;
                }
            }
            val -= artist_pen + album_pen;

            // 2. Transition flow from previous track (genre, producer, collab, era, loudness, sonic embedding).
            if let Some(prev) = prev_feat {
                let prev_id = &cache.songs[prev.idx].id;
                let cand_id = &cache.songs[f.idx].id;
                val += transition_flow(
                    prev,
                    f,
                    &profile,
                    embeddings.get(prev_id).map(|v| v.as_ref()),
                    embeddings.get(cand_id).map(|v| v.as_ref()),
                );
            }

            // 3. Controlled jitter for variety across refreshes.
            val += rng.next_f64() * jitter_scale;

            if val > best_val {
                best_val = val;
                best_pos = Some(pos);
            }
        }

        let Some(pos) = best_pos else {
            break;
        };
        let chosen = &candidates[pos];
        let f = &features[chosen.idx];
        picked_indices.insert(chosen.idx);
        picked_canon.insert(f.canon_key.clone());
        history_window.push(chosen.idx);
        picked.push(RecommendedTrack {
            song: cache.songs[chosen.idx].clone(),
            reason: chosen.reason.clone(),
            score: (best_val * 100.0).round() / 100.0,
        });
    }

    let subtitle = build_subtitle(
        ctx.mode,
        cache.songs.len(),
        profile.has_history,
        ctx.local_hour,
    );

    ForYouResponse {
        mode: ctx.mode,
        tracks: picked,
        catalog_size: cache.songs.len(),
        synced_at: cache.synced_at,
        subtitle,
    }
}

/// Select a high-coverage batch of unembedded songs for cold-start / debug
/// pre-embedding:
///
/// 1. Up to half the budget from top unembedded `For You` + `Discovery`
///    candidates (tracks the recommender already wants to surface next).
/// 2. The remainder via stratified sampling: 1 representative track per
///    unrepresented album (skipping < 60s intros/skits), spread across
///    ReplayGain loudness (`track_gain`) so quiet and loud eras are both covered.
pub fn select_smart_unplayed_sample(
    cache: &CatalogCache,
    events: &[PlayEvent],
    already_embedded: &HashSet<String>,
    allowed_ids: Option<&HashSet<String>>,
    limit: usize,
    now: u64,
) -> Vec<Song> {
    if limit == 0 || cache.songs.is_empty() {
        return Vec::new();
    }

    let is_eligible = |song: &Song| -> bool {
        if song.id.is_empty() || already_embedded.contains(&song.id) {
            return false;
        }
        if let Some(allowed) = allowed_ids {
            if !allowed.contains(&song.id) {
                return false;
            }
        }
        true
    };

    let mut chosen: Vec<Song> = Vec::with_capacity(limit);
    let mut chosen_ids: HashSet<String> = HashSet::new();
    let mut covered_albums: HashSet<String> = HashSet::new();

    for song in &cache.songs {
        if already_embedded.contains(&song.id) {
            if let Some(alb) = song.album_id.as_deref().filter(|s| !s.is_empty()) {
                covered_albums.insert(alb.to_string());
            }
        }
    }

    // Part 1: Top unembedded candidates from For You + Discovery (up to 50% of budget).
    let rec_budget = limit / 2;
    if rec_budget > 0 {
        let features = build_features(cache);
        let exclude: Vec<String> = already_embedded.iter().cloned().collect();
        let empty_set = HashSet::new();
        let empty_emb: HashMap<String, Vec<f32>> = HashMap::new();
        for mode in [ForYouMode::ForYou, ForYouMode::Discovery] {
            let ctx = SessionContext {
                mode,
                limit: Some(rec_budget.max(15)),
                exclude_song_ids: exclude.clone(),
                seed_offset: Some(now / 1000),
                ..Default::default()
            };
            let res = generate_recommendations_with_features(
                cache, &features, events, &ctx, &empty_set, &empty_emb, now,
            );
            for item in res.tracks {
                if chosen.len() >= rec_budget {
                    break;
                }
                if is_eligible(&item.song) && chosen_ids.insert(item.song.id.clone()) {
                    if let Some(alb) = item.song.album_id.as_deref().filter(|s| !s.is_empty()) {
                        covered_albums.insert(alb.to_string());
                    }
                    chosen.push(item.song);
                }
            }
        }
    }

    // Part 2: Stratified album + loudness-diverse sampling across the rest of the library.
    let mut pool: Vec<&Song> = cache
        .songs
        .iter()
        .filter(|s| is_eligible(s) && !chosen_ids.contains(&s.id))
        .collect();

    pool.sort_by(|a, b| {
        let a_skit = a.duration.is_some_and(|d| d < 60);
        let b_skit = b.duration.is_some_and(|d| d < 60);
        let a_cov = a
            .album_id
            .as_deref()
            .is_some_and(|id| covered_albums.contains(id));
        let b_cov = b
            .album_id
            .as_deref()
            .is_some_and(|id| covered_albums.contains(id));
        let a_gain = a
            .replay_gain
            .as_ref()
            .and_then(|rg| rg.track_gain)
            .unwrap_or(-8.0);
        let b_gain = b
            .replay_gain
            .as_ref()
            .and_then(|rg| rg.track_gain)
            .unwrap_or(-8.0);
        a_skit
            .cmp(&b_skit)
            .then_with(|| a_cov.cmp(&b_cov))
            .then_with(|| a_gain.total_cmp(&b_gain))
    });

    let mut unrepresented_by_album: Vec<&Song> = Vec::new();
    let mut seen_albums_pass: HashSet<String> = HashSet::new();
    for &song in &pool {
        let alb = song
            .album_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| song.id.clone());
        if !covered_albums.contains(&alb) && seen_albums_pass.insert(alb) {
            unrepresented_by_album.push(song);
        }
    }

    let remaining = limit.saturating_sub(chosen.len());
    if !unrepresented_by_album.is_empty() && remaining > 0 {
        let take_n = remaining.min(unrepresented_by_album.len());
        let step = unrepresented_by_album.len() as f64 / take_n as f64;
        for i in 0..take_n {
            let idx = ((i as f64 * step).floor() as usize).min(unrepresented_by_album.len() - 1);
            let song = unrepresented_by_album[idx];
            if chosen_ids.insert(song.id.clone()) {
                chosen.push(song.clone());
            }
        }
    }

    let remaining = limit.saturating_sub(chosen.len());
    if remaining > 0 {
        let leftovers: Vec<&Song> = pool
            .into_iter()
            .filter(|s| !chosen_ids.contains(&s.id))
            .collect();
        if !leftovers.is_empty() {
            let take_n = remaining.min(leftovers.len());
            let step = leftovers.len() as f64 / take_n as f64;
            for i in 0..take_n {
                let idx = ((i as f64 * step).floor() as usize).min(leftovers.len() - 1);
                let song = leftovers[idx];
                if chosen_ids.insert(song.id.clone()) {
                    chosen.push(song.clone());
                }
            }
        }
    }

    chosen
}

fn transition_flow(
    prev: &TrackFeatures,
    cand: &TrackFeatures,
    profile: &TasteProfile,
    prev_emb: Option<&[f32]>,
    cand_emb: Option<&[f32]>,
) -> f64 {
    let mut flow = 0.0_f64;

    // Centered sonic embedding flow: smooth transitions get boosted, clashes get
    // penalized, and pairs where either track is unembedded stay neutral (0.0).
    if let (Some(a), Some(b)) = (prev_emb, cand_emb) {
        let sim = crate::embeddings::cosine_similarity(a, b);
        flow += ((sim - 0.65) * 0.40).clamp(-0.18, 0.22);
    }

    // Loudness / energy smoothness via ReplayGain trackGain (free acoustic proxy).
    if let (Some(g1), Some(g2)) = (prev.track_gain, cand.track_gain) {
        let diff_db = (g1 - g2).abs();
        if diff_db <= 3.0 {
            flow += 0.06;
        } else if diff_db >= 8.0 {
            flow -= 0.05;
        }
    }

    // Genre coherence: prevents jarring jumps (e.g. Rage Rap -> Skyrim OST).
    if !prev.genres.is_empty() && !cand.genres.is_empty() {
        let shared = prev
            .genres
            .iter()
            .filter(|g| cand.genres.contains(g))
            .count();
        if shared > 0 {
            flow += 0.14;
        } else {
            flow -= 0.08;
        }
    }

    // Shared producer / contributor credit.
    if !prev.contributors.is_empty()
        && !cand.contributors.is_empty()
        && prev
            .contributors
            .iter()
            .any(|c| cand.contributors.contains(c))
    {
        flow += 0.12;
    }

    // Artist collaboration or session co-occurrence edge.
    if prev.primary_artist != cand.primary_artist {
        if let Some(edges) = profile.artist_cooccur.get(&prev.primary_artist) {
            if let Some(&w) = edges.get(&cand.primary_artist) {
                flow += (w * 0.08).min(0.16);
            }
        }
    }

    // Era proximity (±5 years).
    if let (Some(y1), Some(y2)) = (prev.year, cand.year) {
        let diff = y1.abs_diff(y2);
        if diff <= 4 {
            flow += 0.06 * (1.0 - diff as f64 / 5.0);
        }
    }

    flow
}

struct ExplainSignals {
    rediscovery: f64,
    novelty: f64,
    cooccur: f64,
    server_sim: f64,
    sonic_sim: f64,
    sonic_prob: Option<f64>,
    contrib_aff: f64,
    starred: bool,
    artist_aff: f64,
    hour_aff: f64,
    local_hour: Option<u32>,
    total_plays: u32,
}

fn explain_pick(mode: ForYouMode, song: &Song, s: &ExplainSignals) -> String {
    let artist = song.artist.as_deref().unwrap_or("this artist");
    if mode == ForYouMode::Rediscover && s.rediscovery >= 0.25 {
        return "Rediscovery".to_string();
    }
    if s.rediscovery >= 0.55 {
        return "Haven't played in a while".to_string();
    }
    if s.cooccur >= 0.45 {
        return "Often played together".to_string();
    }
    if s.sonic_prob.is_some_and(|p| p >= 0.70) {
        return "Matches your sonic taste".to_string();
    }
    if s.sonic_sim >= 0.72 {
        return "Sonically similar".to_string();
    }
    if s.novelty >= 0.9 && s.artist_aff >= 0.35 {
        return format!("Deep cut by {artist}");
    }
    if s.novelty >= 0.9 && s.contrib_aff >= 0.35 {
        return "Shared producer · unheard".to_string();
    }
    if s.novelty >= 0.9 && s.server_sim > 0.0 {
        return "Similar · fresh pick".to_string();
    }
    if s.novelty >= 0.9 {
        return "Fresh in your library".to_string();
    }
    if s.starred {
        return "From your liked songs".to_string();
    }
    if s.contrib_aff >= 0.55 {
        return "Matches your favorite producers".to_string();
    }
    if s.hour_aff >= 0.65 {
        if let Some(h) = s.local_hour {
            return match h {
                5..=11 => "Morning vibe".to_string(),
                12..=17 => "Afternoon rotation".to_string(),
                18..=22 => "Evening vibe".to_string(),
                _ => "Late-night vibe".to_string(),
            };
        }
    }
    if s.server_sim > 0.0 {
        return "Similar to your rotation".to_string();
    }
    if s.artist_aff >= 0.5 && s.total_plays > 0 {
        return format!("In your {artist} rotation");
    }
    if s.artist_aff >= 0.35 {
        return format!("Because you listen to {artist}");
    }
    "Matches your taste".to_string()
}

fn build_subtitle(
    mode: ForYouMode,
    catalog_size: usize,
    has_history: bool,
    local_hour: Option<u32>,
) -> String {
    let time_hint = local_hour.map(|h| match h {
        5..=11 => "morning vibe",
        12..=17 => "afternoon mix",
        18..=22 => "evening vibe",
        _ => "late-night vibe",
    });

    match mode {
        ForYouMode::ForYou => {
            if let Some(hint) = time_hint {
                if has_history {
                    return format!("Tuned to your listening · {hint}");
                }
            }
            format!("Personalized mix from {catalog_size} tracks")
        }
        ForYouMode::Familiar => "Your top artists, liked tracks, and comfort rotation".to_string(),
        ForYouMode::Discovery => "Deep cuts, unheard tracks, and wider exploration".to_string(),
        ForYouMode::Rediscover => "Favorites you haven't spun in a while".to_string(),
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::types::{Contributor, ContributorArtist, GenreRef};

    #[allow(clippy::too_many_arguments)]
    fn make_song(
        id: &str,
        title: &str,
        artist: &str,
        album: &str,
        genre: &str,
        year: u32,
        play_count: u32,
        producers: &[&str],
    ) -> Song {
        Song {
            id: id.to_string(),
            title: title.to_string(),
            artist: Some(artist.to_string()),
            album: Some(album.to_string()),
            album_id: Some(format!("alb-{album}")),
            artist_id: Some(format!("art-{artist}")),
            genre: Some(genre.to_string()),
            genres: vec![GenreRef {
                name: genre.to_string(),
            }],
            year: Some(year),
            play_count: Some(play_count),
            contributors: producers
                .iter()
                .map(|p| Contributor {
                    role: "composer".to_string(),
                    sub_role: None,
                    artist: ContributorArtist {
                        id: None,
                        name: (*p).to_string(),
                    },
                })
                .collect(),
            ..Default::default()
        }
    }

    fn make_event(
        song_id: &str,
        title: &str,
        artist: &str,
        genre: &str,
        at: u64,
        played_ms: u64,
    ) -> PlayEvent {
        PlayEvent {
            song_id: song_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            album: "Album".to_string(),
            album_id: "alb-Album".to_string(),
            artist_id: format!("art-{artist}"),
            cover_art: String::new(),
            genre: genre.to_string(),
            played_ms,
            duration_ms: Some(180_000),
            listen_together_guest: false,
            at,
            year: 2026,
            month: 12,
            day: 1,
            hour: 21,
            weekday: 2,
        }
    }

    #[test]
    fn canonical_title_collapses_leaks_and_live_versions() {
        assert_eq!(canonical_title("Lucid Dreams (Live)"), "lucid dreams");
        assert_eq!(
            canonical_title("All Girls Are The Same [Studio Session v2]"),
            "all girls are the same"
        );
        assert_eq!(canonical_title("Wasted (feat. Lil Uzi Vert)"), "wasted");
        assert_eq!(canonical_title("Lean Wit Me feat. Someone"), "lean wit me");
    }

    #[test]
    fn extract_artists_parses_multi_artist_and_features() {
        let mut s = make_song(
            "1",
            "Wasted (feat. Lil Uzi Vert)",
            "Juice WRLD & G Herbo",
            "A",
            "Rap",
            2018,
            0,
            &[],
        );
        let artists = extract_artists(&s);
        assert!(artists.contains(&"juice wrld".to_string()));
        assert!(artists.contains(&"g herbo".to_string()));
        assert!(artists.contains(&"lil uzi vert".to_string()));

        s.artist = Some("BEYOND BORDERs • Hatsune Miku • slayr".to_string());
        let artists2 = extract_artists(&s);
        assert!(artists2.contains(&"slayr".to_string()));
        assert!(artists2.contains(&"hatsune miku".to_string()));
    }

    #[test]
    fn deduplicates_alternate_versions_in_same_session() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song(
                    "s1",
                    "Lucid Dreams",
                    "Juice WRLD",
                    "GBGR",
                    "Rap",
                    2018,
                    10,
                    &["Nick Mira"],
                ),
                make_song(
                    "s2",
                    "Lucid Dreams (Live)",
                    "Juice WRLD",
                    "Live",
                    "Rap",
                    2018,
                    5,
                    &["Nick Mira"],
                ),
                make_song(
                    "s3",
                    "Lean Wit Me",
                    "Juice WRLD",
                    "GBGR",
                    "Rap",
                    2018,
                    8,
                    &["Nick Mira"],
                ),
            ],
            ..Default::default()
        };
        let ctx = SessionContext {
            mode: ForYouMode::Familiar,
            limit: Some(10),
            seed_offset: Some(42),
            ..Default::default()
        };
        let res = generate_recommendations::<Vec<f32>>(
            &cache,
            &[],
            &ctx,
            &HashSet::new(),
            &HashMap::new(),
            now,
        );
        let lucid_count = res
            .tracks
            .iter()
            .filter(|t| canonical_title(&t.song.title) == "lucid dreams")
            .count();
        assert_eq!(lucid_count, 1);
        assert_eq!(res.tracks.len(), 2);
    }

    #[test]
    fn discovery_mode_prefers_unplayed_tracks_over_heavily_played_ones() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song(
                    "played1",
                    "Hit Song",
                    "Juice WRLD",
                    "A1",
                    "Rap",
                    2018,
                    40,
                    &["Nick Mira"],
                ),
                make_song(
                    "unheard1",
                    "Hidden Leak",
                    "Juice WRLD",
                    "Leaks",
                    "Rap",
                    2019,
                    0,
                    &["Nick Mira"],
                ),
                make_song(
                    "unheard2",
                    "Fresh Cut",
                    "Lil Tecca",
                    "Dopamine",
                    "Rap",
                    2024,
                    0,
                    &["Nick Mira"],
                ),
            ],
            ..Default::default()
        };
        let events = vec![
            make_event(
                "played1",
                "Hit Song",
                "Juice WRLD",
                "Rap",
                now - 3_600_000,
                180_000,
            ),
            make_event(
                "played1",
                "Hit Song",
                "Juice WRLD",
                "Rap",
                now - 7_200_000,
                180_000,
            ),
        ];
        let ctx = SessionContext {
            mode: ForYouMode::Discovery,
            limit: Some(3),
            seed_offset: Some(7),
            ..Default::default()
        };
        let res = generate_recommendations::<Vec<f32>>(
            &cache,
            &events,
            &ctx,
            &HashSet::new(),
            &HashMap::new(),
            now,
        );
        assert_eq!(res.tracks.len(), 3);
        // The heavily played track should be ranked last in Discovery mode.
        assert_eq!(res.tracks.last().unwrap().song.id, "played1");
    }

    #[test]
    fn skipping_an_artist_steers_session_away_from_that_artist() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song(
                    "skip1",
                    "Track 1",
                    "Jeremy Soule",
                    "Skyrim",
                    "Soundtrack",
                    2011,
                    5,
                    &[],
                ),
                make_song(
                    "skip2",
                    "Track 2",
                    "Jeremy Soule",
                    "Skyrim",
                    "Soundtrack",
                    2011,
                    5,
                    &[],
                ),
                make_song(
                    "keep1",
                    "Vibe Track",
                    "Lil Uzi Vert",
                    "EA",
                    "Rap",
                    2020,
                    5,
                    &[],
                ),
            ],
            ..Default::default()
        };
        let ctx = SessionContext {
            mode: ForYouMode::ForYou,
            limit: Some(2),
            skipped_song_ids: vec!["skip1".to_string()],
            seed_offset: Some(1),
            ..Default::default()
        };
        let res = generate_recommendations::<Vec<f32>>(
            &cache,
            &[],
            &ctx,
            &HashSet::new(),
            &HashMap::new(),
            now,
        );
        assert_eq!(res.tracks[0].song.id, "keep1");
    }

    #[test]
    fn listen_together_guest_sessions_weigh_much_lower_than_solo_plays() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song(
                    "solo1",
                    "My Track",
                    "Juice WRLD",
                    "GBGR",
                    "Rap",
                    2018,
                    0,
                    &[],
                ),
                make_song(
                    "solo2",
                    "My Other Track",
                    "Juice WRLD",
                    "DRFL",
                    "Rap",
                    2019,
                    0,
                    &[],
                ),
                make_song(
                    "guest1",
                    "Host Track",
                    "Ben E. King",
                    "Soul1",
                    "Soul",
                    1961,
                    0,
                    &[],
                ),
                make_song(
                    "guest2",
                    "Host Other Track",
                    "Ben E. King",
                    "Soul2",
                    "Soul",
                    1962,
                    0,
                    &[],
                ),
            ],
            ..Default::default()
        };
        let mut events = vec![
            make_event(
                "solo1",
                "My Track",
                "Juice WRLD",
                "Rap",
                now - 3 * 86_400_000,
                180_000,
            ),
            make_event(
                "solo1",
                "My Track",
                "Juice WRLD",
                "Rap",
                now - 2 * 86_400_000,
                180_000,
            ),
        ];
        // Even with 4 guest listens of another artist, solo taste should still dominate.
        for i in 0..4 {
            let mut ev = make_event(
                "guest1",
                "Host Track",
                "Ben E. King",
                "Soul",
                now - (4 - i) * 86_400_000,
                180_000,
            );
            ev.listen_together_guest = true;
            events.push(ev);
        }
        let ctx = SessionContext {
            mode: ForYouMode::Familiar,
            limit: Some(2),
            exclude_song_ids: vec!["solo1".to_string(), "guest1".to_string()],
            seed_offset: Some(11),
            ..Default::default()
        };
        let res = generate_recommendations::<Vec<f32>>(
            &cache,
            &events,
            &ctx,
            &HashSet::new(),
            &HashMap::new(),
            now,
        );
        assert_eq!(res.tracks[0].song.id, "solo2");
    }

    #[test]
    fn centered_embeddings_boost_matches_penalize_clashes_and_keep_unembedded_neutral() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song("anchor", "Anchor", "Artist A", "A1", "Rap", 2020, 5, &[]),
                make_song("emb_match", "Match", "Artist B", "B1", "Rap", 2020, 5, &[]),
                make_song(
                    "unembedded",
                    "Neutral",
                    "Artist C",
                    "C1",
                    "Rap",
                    2020,
                    5,
                    &[],
                ),
                make_song("emb_clash", "Clash", "Artist D", "D1", "Rap", 2020, 5, &[]),
            ],
            ..Default::default()
        };
        let mut embeddings = HashMap::new();
        embeddings.insert("anchor".to_string(), vec![1.0, 0.0, 0.0, 0.0]);
        embeddings.insert("emb_match".to_string(), vec![0.98, 0.2, 0.0, 0.0]);
        embeddings.insert("emb_clash".to_string(), vec![0.0, 1.0, 0.0, 0.0]);
        let ctx = SessionContext {
            mode: ForYouMode::ForYou,
            limit: Some(3),
            exclude_song_ids: vec!["anchor".to_string()],
            liked_song_ids: vec!["anchor".to_string()],
            seed_offset: Some(1),
            ..Default::default()
        };
        let res = generate_recommendations(&cache, &[], &ctx, &HashSet::new(), &embeddings, now);
        let ids: Vec<&str> = res.tracks.iter().map(|t| t.song.id.as_str()).collect();
        assert_eq!(ids, vec!["emb_match", "unembedded", "emb_clash"]);
    }

    #[test]
    fn smart_unplayed_sample_covers_unrepresented_albums_and_respects_filter() {
        let now = 1_800_000_000_000u64;
        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs: vec![
                make_song("a1", "Track 1", "Artist A", "Alb1", "Rap", 2020, 0, &[]),
                make_song("a2", "Track 2", "Artist A", "Alb1", "Rap", 2020, 0, &[]),
                make_song("b1", "Track 3", "Artist B", "Alb2", "Soul", 1970, 0, &[]),
                make_song(
                    "c1",
                    "Track 4",
                    "Artist C",
                    "Alb3",
                    "Electronic",
                    2025,
                    0,
                    &[],
                ),
            ],
            ..Default::default()
        };
        let already: HashSet<String> = ["a1".to_string()].into_iter().collect();
        let allowed: HashSet<String> = ["a2".to_string(), "b1".to_string(), "c1".to_string()]
            .into_iter()
            .collect();
        let picked = select_smart_unplayed_sample(&cache, &[], &already, Some(&allowed), 2, now);
        assert_eq!(picked.len(), 2);
        assert!(picked.iter().all(|s| s.id != "a1"));
        assert!(picked.iter().all(|s| allowed.contains(&s.id)));
    }

    #[test]
    fn multi_cluster_taste_handles_bimodal_preferences_without_averaging_blur() {
        let now = 1_800_000_000_000u64;
        // 6 trap-like liked songs on axis 0 + 6 soul-like liked songs on axis 1 -> 2 distinct clusters!
        let mut songs = Vec::new();
        let mut embeddings = HashMap::new();
        let mut liked = Vec::new();
        for i in 0..6 {
            let id = format!("trap_{i}");
            songs.push(make_song(&id, &id, "A", "AlbA", "Rap", 2020, 5, &[]));
            embeddings.insert(id.clone(), vec![1.0, 0.0, 0.0, 0.0]);
            liked.push(id);
        }
        for i in 0..6 {
            let id = format!("soul_{i}");
            songs.push(make_song(&id, &id, "B", "AlbB", "Soul", 1965, 5, &[]));
            embeddings.insert(id.clone(), vec![0.0, 1.0, 0.0, 0.0]);
            liked.push(id);
        }
        // Candidates: one matches trap cluster, one matches soul cluster, one is orthogonal noise.
        songs.push(make_song(
            "cand_trap",
            "CT",
            "C",
            "AlbC",
            "Pop",
            2020,
            0,
            &[],
        ));
        embeddings.insert("cand_trap".to_string(), vec![0.99, 0.14, 0.0, 0.0]);
        songs.push(make_song(
            "cand_soul",
            "CS",
            "D",
            "AlbD",
            "Pop",
            2020,
            0,
            &[],
        ));
        embeddings.insert("cand_soul".to_string(), vec![0.14, 0.99, 0.0, 0.0]);
        songs.push(make_song(
            "cand_other",
            "CO",
            "E",
            "AlbE",
            "Pop",
            2020,
            0,
            &[],
        ));
        embeddings.insert("cand_other".to_string(), vec![0.0, 0.0, 1.0, 0.0]);

        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs,
            ..Default::default()
        };
        let ctx = SessionContext {
            mode: ForYouMode::ForYou,
            limit: Some(3),
            exclude_song_ids: liked.clone(),
            liked_song_ids: liked,
            seed_offset: Some(3),
            ..Default::default()
        };
        let res = generate_recommendations(&cache, &[], &ctx, &HashSet::new(), &embeddings, now);
        assert_eq!(res.tracks.last().unwrap().song.id, "cand_other");
    }

    #[test]
    fn personal_preference_probe_learns_liked_vs_skipped_sonic_dimensions() {
        let pos_v = [1.0_f32, 0.0, 0.0, 0.0];
        let neg_v = [0.0_f32, 1.0, 0.0, 0.0];
        let train = vec![
            (pos_v.as_slice(), 1.0, 1.5),
            (pos_v.as_slice(), 1.0, 1.5),
            (pos_v.as_slice(), 1.0, 1.5),
            (pos_v.as_slice(), 1.0, 1.5),
            (neg_v.as_slice(), -1.0, 1.5),
            (neg_v.as_slice(), -1.0, 1.5),
            (neg_v.as_slice(), -1.0, 1.5),
        ];
        let probe = fit_logistic_probe(&train).expect("probe should fit");
        let p_like = probe.predict_prob(&[0.95, 0.05, 0.0, 0.0]);
        let p_skip = probe.predict_prob(&[0.05, 0.95, 0.0, 0.0]);
        assert!(p_like > 0.65, "expected p_like > 0.65, got {p_like}");
        assert!(p_skip < 0.35, "expected p_skip < 0.35, got {p_skip}");
    }

    #[test]
    fn session_mood_locking_favors_active_session_cluster() {
        let now = 1_800_000_000_000u64;
        let mut songs = Vec::new();
        let mut embeddings = HashMap::new();
        let mut events = Vec::new();
        for i in 0..6 {
            let id = format!("trap_{i}");
            songs.push(make_song(&id, &id, "Artist A", "AlbA", "Rap", 2020, 5, &[]));
            embeddings.insert(id.clone(), vec![1.0, 0.0, 0.0, 0.0]);
            events.push(make_event(
                &id,
                &id,
                "Artist A",
                "Rap",
                now - 86_400_000 * 5,
                180_000,
            ));
        }
        for i in 0..6 {
            let id = format!("soul_{i}");
            songs.push(make_song(
                &id,
                &id,
                "Artist B",
                "AlbB",
                "Soul",
                1965,
                5,
                &[],
            ));
            embeddings.insert(id.clone(), vec![0.0, 1.0, 0.0, 0.0]);
            events.push(make_event(
                &id,
                &id,
                "Artist B",
                "Soul",
                now - 86_400_000 * 5,
                180_000,
            ));
        }
        songs.push(make_song(
            "cand_trap",
            "CT",
            "Artist C",
            "AlbC",
            "Pop",
            2020,
            0,
            &[],
        ));
        embeddings.insert("cand_trap".to_string(), vec![0.99, 0.14, 0.0, 0.0]);
        songs.push(make_song(
            "cand_soul",
            "CS",
            "Artist D",
            "AlbD",
            "Pop",
            2020,
            0,
            &[],
        ));
        embeddings.insert("cand_soul".to_string(), vec![0.14, 0.99, 0.0, 0.0]);

        let cache = CatalogCache {
            server_key: "test".to_string(),
            synced_at: now,
            songs,
            ..Default::default()
        };
        let mut exclude: Vec<String> = (0..6).map(|i| format!("trap_{i}")).collect();
        exclude.extend((0..6).map(|i| format!("soul_{i}")));
        let ctx = SessionContext {
            mode: ForYouMode::ForYou,
            limit: Some(2),
            exclude_song_ids: exclude,
            recent_song_ids: vec!["soul_0".to_string(), "soul_1".to_string()],
            seed_offset: Some(1),
            ..Default::default()
        };
        let res =
            generate_recommendations(&cache, &events, &ctx, &HashSet::new(), &embeddings, now);
        assert_eq!(res.tracks[0].song.id, "cand_soul");
    }
}
