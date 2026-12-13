//! LRCLIB lyrics provider (https://lrclib.net).
//!
//! LRCLIB is a free, community-maintained lyrics database with a public JSON
//! API. It matches by track metadata rather than by music-server track id, so
//! callers pass the metadata they already have. Results are cached in memory
//! for the session (including misses) and never written to the editable local
//! lyrics layer — that stays user-owned.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::lyrics;
use crate::server::types::{Lyrics, LyricsSource};

const API: &str = "https://lrclib.net/api";
const TIMEOUT: Duration = Duration::from_secs(4);
const MAX_CACHE: usize = 2_000;
const USER_AGENT: &str = concat!(
    "hush/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/highimnoah/hush)"
);

/// Metadata used to look a track up. Field names match the frontend `Song`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsMeta {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub isrc: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    album_name: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

enum LookupOutcome {
    Found(Lyrics),
    NotFound,
    TransientError,
}

fn is_transient_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

/// Session cache for LRCLIB lookups. `None` records a definitive miss so a track
/// is only queried once per run; transient network/5xx errors are not cached.
pub struct Lrclib {
    http: reqwest::Client,
    cache: Mutex<HashMap<String, Option<Lyrics>>>,
    inflight: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Politeness limit: a lyrics search can render many rows at once.
    permits: tokio::sync::Semaphore,
}

impl Lrclib {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            cache: Mutex::new(HashMap::new()),
            inflight: tokio::sync::Mutex::new(HashMap::new()),
            permits: tokio::sync::Semaphore::new(3),
        }
    }

    pub async fn lyrics(&self, track_id: &str, meta: &LyricsMeta) -> Option<Lyrics> {
        if track_id.is_empty() {
            return None;
        }
        if let Ok(cache) = self.cache.lock() {
            if let Some(hit) = cache.get(track_id) {
                return hit.clone();
            }
        }

        let gate = {
            let mut map = self.inflight.lock().await;
            map.entry(track_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _gate_guard = gate.lock().await;

        if let Some(hit) = self
            .cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(track_id).cloned())
        {
            drop(_gate_guard);
            self.release_inflight(track_id, &gate).await;
            return hit;
        }

        let Ok(_permit) = self.permits.acquire().await else {
            drop(_gate_guard);
            self.release_inflight(track_id, &gate).await;
            return None;
        };

        let outcome = self.lookup(meta).await;
        let result = match outcome {
            LookupOutcome::Found(lyrics) => {
                if let Ok(mut cache) = self.cache.lock() {
                    if cache.len() >= MAX_CACHE {
                        cache.clear();
                    }
                    cache.insert(track_id.to_string(), Some(lyrics.clone()));
                }
                Some(lyrics)
            }
            LookupOutcome::NotFound => {
                if let Ok(mut cache) = self.cache.lock() {
                    if cache.len() >= MAX_CACHE {
                        cache.clear();
                    }
                    cache.insert(track_id.to_string(), None);
                }
                None
            }
            LookupOutcome::TransientError => None,
        };

        drop(_permit);
        drop(_gate_guard);
        self.release_inflight(track_id, &gate).await;
        result
    }

    async fn release_inflight(&self, key: &str, gate: &Arc<tokio::sync::Mutex<()>>) {
        let mut map = self.inflight.lock().await;
        if map.get(key).is_some_and(|entry| Arc::ptr_eq(entry, gate))
            && Arc::strong_count(gate) == 2
        {
            map.remove(key);
        }
    }

    async fn lookup(&self, meta: &LyricsMeta) -> LookupOutcome {
        let Some(title) = meta
            .title
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return LookupOutcome::NotFound;
        };
        let artist = meta
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("");
        let album = meta
            .album
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let duration = meta.duration.filter(|value| *value > 0.0);

        let mut had_transient = false;

        // The signature endpoint needs artist, album and duration. Track names
        // alone are ambiguous, so only use it when the metadata is complete.
        let mut fallback: Option<Lyrics> = None;
        if !artist.is_empty() {
            if let (Some(album), Some(duration)) = (album, duration) {
                let params = [
                    ("track_name", title.to_string()),
                    ("artist_name", artist.to_string()),
                    ("album_name", album.to_string()),
                    ("duration", format!("{duration:.0}")),
                ];
                match self.get(&params).await {
                    Ok(Some(record)) => {
                        if let Some(lyrics) = record_to_lyrics(record) {
                            if lyrics.synced.is_some() {
                                return LookupOutcome::Found(lyrics);
                            }
                            fallback = Some(lyrics);
                        }
                    }
                    Ok(None) => {}
                    Err(()) => had_transient = true,
                }
            }
        }

        let mut params = vec![("track_name", title.to_string())];
        if !artist.is_empty() {
            params.push(("artist_name", artist.to_string()));
        }
        match self.search(&params).await {
            Ok(records) => {
                if let Some(best) = pick_best(records, meta) {
                    // A different release sometimes carries the synced version even
                    // when the exact signature only has plain lyrics.
                    if best.synced.is_some() || fallback.is_none() {
                        return LookupOutcome::Found(best);
                    }
                }
            }
            Err(()) => had_transient = true,
        }

        if let Some(lyrics) = fallback {
            LookupOutcome::Found(lyrics)
        } else if had_transient {
            LookupOutcome::TransientError
        } else {
            LookupOutcome::NotFound
        }
    }

    async fn get(&self, params: &[(&str, String)]) -> Result<Option<Record>, ()> {
        let response = self
            .http
            .get(format!("{API}/get"))
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .query(params)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| ())?;
        let status = response.status();
        if status.is_success() {
            let record = response.json::<Record>().await.map_err(|_| ())?;
            Ok(Some(record))
        } else if is_transient_status(status) {
            Err(())
        } else {
            Ok(None)
        }
    }

    async fn search(&self, params: &[(&str, String)]) -> Result<Vec<Record>, ()> {
        let response = self
            .http
            .get(format!("{API}/search"))
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .query(params)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| ())?;
        let status = response.status();
        if status.is_success() {
            let records = response.json::<Vec<Record>>().await.map_err(|_| ())?;
            Ok(records)
        } else if is_transient_status(status) {
            Err(())
        } else {
            Ok(Vec::new())
        }
    }
}

fn pick_best(records: Vec<Record>, meta: &LyricsMeta) -> Option<Lyrics> {
    let target_duration = meta.duration.unwrap_or(0.0);
    let target_artist = meta.artist.as_deref().map(normalize).unwrap_or_default();
    let target_album = meta.album.as_deref().map(normalize).unwrap_or_default();

    let mut candidates = records
        .into_iter()
        .filter(|record| !record.instrumental)
        .filter(|record| record.synced_lyrics.is_some() || record.plain_lyrics.is_some())
        .map(|record| {
            let mut score = 0i32;
            if record.synced_lyrics.is_some() {
                score += 10;
            }
            if !target_artist.is_empty() {
                if normalize(&record.artist_name) == target_artist {
                    score += 4;
                } else if normalize(&record.artist_name).contains(&target_artist) {
                    score += 1;
                } else {
                    score -= 4;
                }
            }
            if !target_album.is_empty() && normalize(&record.album_name) == target_album {
                score += 1;
            }
            let delta = if target_duration > 0.0 {
                let d = record
                    .duration
                    .filter(|value| *value > 0.0)
                    .map(|value| (value - target_duration).abs())
                    .unwrap_or(f64::MAX);
                score += if d <= 3.0 {
                    6
                } else if d <= 8.0 {
                    3
                } else if d <= 20.0 {
                    1
                } else {
                    -3
                };
                d
            } else {
                0.0
            };
            (score, delta, record)
        })
        .collect::<Vec<_>>();

    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });

    candidates
        .into_iter()
        .next()
        .and_then(|(_, _, record)| record_to_lyrics(record))
}

fn record_to_lyrics(record: Record) -> Option<Lyrics> {
    if record.instrumental {
        return None;
    }

    let parsed = record
        .synced_lyrics
        .as_deref()
        .map(lyrics::parse)
        .filter(|parsed| parsed.has_synced);
    let synced = parsed.as_ref().and_then(|parsed| parsed.synced.clone());
    let plain = record
        .plain_lyrics
        .filter(|text| !text.trim().is_empty())
        .or_else(|| parsed.as_ref().and_then(|parsed| parsed.plain.clone()));

    if synced.is_none() && plain.is_none() {
        return None;
    }

    Some(Lyrics {
        plain,
        synced,
        title: nonempty(record.track_name),
        artist: nonempty(record.artist_name),
        album: nonempty(record.album_name),
        source: LyricsSource::Lrclib,
        source_url: None,
        song_writers: None,
    })
}

fn nonempty(value: String) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(json: &str) -> Record {
        serde_json::from_str(json).expect("valid LRCLIB record")
    }

    #[test]
    fn parses_synced_record() {
        let record = record(
            r#"{
                "trackName": "Example",
                "artistName": "Artist",
                "albumName": "Album",
                "duration": 120.0,
                "instrumental": false,
                "plainLyrics": "First line\nSecond line",
                "syncedLyrics": "[00:01.00] First line\n[00:05.50] Second line"
            }"#,
        );
        let lyrics = record_to_lyrics(record).expect("lyrics");
        assert_eq!(lyrics.source, LyricsSource::Lrclib);
        assert_eq!(lyrics.title.as_deref(), Some("Example"));
        let synced = lyrics.synced.expect("synced lines");
        assert_eq!(synced.len(), 2);
        assert_eq!(synced[0].start_ms, 1_000);
        assert_eq!(synced[1].start_ms, 5_500);
        assert_eq!(synced[1].text, "Second line");
    }

    #[test]
    fn ignores_instrumentals() {
        let record = record(
            r#"{
                "trackName": "Example",
                "artistName": "Artist",
                "instrumental": true,
                "plainLyrics": null,
                "syncedLyrics": null
            }"#,
        );
        assert!(record_to_lyrics(record).is_none());
    }

    #[test]
    fn prefers_synced_and_matching_duration() {
        let meta = LyricsMeta {
            title: Some("Example".into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            duration: Some(120.0),
            isrc: None,
        };
        let records = vec![
            record(
                r#"{"trackName":"Example","artistName":"Artist","albumName":"Album",
                    "duration":121.0,"plainLyrics":"line","syncedLyrics":null}"#,
            ),
            record(
                r#"{"trackName":"Example","artistName":"Artist","albumName":"Album",
                    "duration":119.0,"plainLyrics":"line","syncedLyrics":"[00:01.00] line"}"#,
            ),
            record(
                r#"{"trackName":"Example","artistName":"Other","albumName":"Album",
                    "duration":120.0,"plainLyrics":"line","syncedLyrics":"[00:01.00] line"}"#,
            ),
        ];
        let lyrics = pick_best(records, &meta).expect("lyrics");
        assert!(lyrics.synced.is_some());
        assert_eq!(lyrics.artist.as_deref(), Some("Artist"));
    }

    /// Hits the real API. Run with `cargo test lrclib -- --ignored`.
    #[test]
    #[ignore]
    fn fetches_from_lrclib() {
        let client = reqwest::Client::new();
        let lrclib = Lrclib::new(client);
        let meta = LyricsMeta {
            title: Some("Wild".into()),
            artist: Some("Juice WRLD".into()),
            album: Some("Outsiders (Sessions)".into()),
            duration: Some(140.0),
            isrc: None,
        };
        let lyrics = tauri::async_runtime::block_on(lrclib.lyrics("test-track", &meta));
        let lyrics = lyrics.expect("LRCLIB lyrics");
        assert_eq!(lyrics.source, LyricsSource::Lrclib);
        assert!(lyrics.synced.is_some() || lyrics.plain.is_some());
    }
}
