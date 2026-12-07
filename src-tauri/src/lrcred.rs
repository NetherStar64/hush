//! lrc.red lyrics provider (https://lrc.red).
//!
//! Fetches word- and syllable-synced TTML (with `.lrc` fallback) from the
//! public lrc.red API.
//!
//! Per the lrc.red API terms of use (https://lrc.red/api):
//! - Every request sends a descriptive `User-Agent` naming hush with a project
//!   link and contact email.
//! - Returned `Lyrics` include `source: LyricsSource::LrcRed` and a `source_url`
//!   pointing back to the track page on lrc.red so the UI can credit and link
//!   to lrc.red wherever its data is shown.
//! - Concurrency is bounded, results (including genuine misses) are cached in
//!   memory for the session, and HTTP 429 responses trigger a cooldown backoff.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::lrclib::LyricsMeta;
use crate::lyrics;
use crate::server::types::{Lyrics, LyricsSource};
use crate::ttml;

const BASE_URL: &str = "https://lrc.red";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CACHE_ENTRIES: usize = 512;
const DEFAULT_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(60);
const MIN_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(5);
const MAX_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(300);

/// Descriptive User-Agent per https://lrc.red/api terms of use:
/// app name/version, project link, and contact email.
const USER_AGENT: &str = concat!(
    "hush/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/highimnoah/hush; 63533734+NetherStar64@users.noreply.github.com)"
);

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<SearchHit>,
}

#[derive(Debug, Deserialize, Clone)]
struct SearchHit {
    #[serde(default)]
    isrc: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Debug)]
enum FetchOutcome {
    Hit(Lyrics),
    Miss,
    /// Transient error or rate limit — do not cache as a permanent miss.
    Transient,
}

#[derive(Clone)]
pub struct LrcRed {
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, Option<Lyrics>>>>,
    permits: Arc<tokio::sync::Semaphore>,
    backoff_until: Arc<Mutex<Option<Instant>>>,
}

impl LrcRed {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            cache: Arc::new(Mutex::new(HashMap::new())),
            permits: Arc::new(tokio::sync::Semaphore::new(2)),
            backoff_until: Arc::new(Mutex::new(None)),
        }
    }

    /// Instant in-memory cache check (no network I/O).
    pub fn get_cached(&self, meta: &LyricsMeta) -> Option<Lyrics> {
        let key = cache_key(meta);
        self.cache
            .lock()
            .ok()
            .and_then(|map| map.get(&key).cloned())
            .flatten()
    }

    pub async fn fetch(&self, meta: &LyricsMeta) -> Option<Lyrics> {
        let has_isrc = meta
            .isrc
            .as_deref()
            .is_some_and(|list| list.iter().any(|raw| normalize_isrc(raw).is_some()));
        let has_title = meta
            .title
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_isrc && !has_title {
            return None;
        }

        let key = cache_key(meta);
        if let Some(cached) = self
            .cache
            .lock()
            .ok()
            .and_then(|map| map.get(&key).cloned())
        {
            return cached;
        }

        if self.is_backing_off() {
            return None;
        }

        let Ok(_permit) = self.permits.acquire().await else {
            return None;
        };

        // Re-check cache after acquiring permit in case another caller just filled it.
        if let Some(cached) = self
            .cache
            .lock()
            .ok()
            .and_then(|map| map.get(&key).cloned())
        {
            return cached;
        }
        if self.is_backing_off() {
            return None;
        }

        match self.lookup(meta).await {
            FetchOutcome::Hit(lyrics) => {
                self.remember(key, Some(lyrics.clone()));
                Some(lyrics)
            }
            FetchOutcome::Miss => {
                self.remember(key, None);
                None
            }
            FetchOutcome::Transient => None,
        }
    }

    fn remember(&self, key: String, value: Option<Lyrics>) {
        if let Ok(mut map) = self.cache.lock() {
            if map.len() >= MAX_CACHE_ENTRIES {
                map.clear();
            }
            map.insert(key, value);
        }
    }

    fn is_backing_off(&self) -> bool {
        let Ok(mut guard) = self.backoff_until.lock() else {
            return false;
        };
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
        }
        false
    }

    fn record_rate_limit(&self, retry_after: Option<&reqwest::header::HeaderValue>) {
        let secs = retry_after
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_RATE_LIMIT_BACKOFF)
            .clamp(MIN_RATE_LIMIT_BACKOFF, MAX_RATE_LIMIT_BACKOFF);
        if let Ok(mut guard) = self.backoff_until.lock() {
            *guard = Some(Instant::now() + secs);
        }
    }

    async fn lookup(&self, meta: &LyricsMeta) -> FetchOutcome {
        // 1. Direct ISRC fast path (1 request when present in lrc.red catalog).
        if let Some(isrcs) = meta.isrc.as_deref() {
            for raw in isrcs {
                let Some(isrc) = normalize_isrc(raw) else {
                    continue;
                };
                match self
                    .fetch_by_isrc(
                        &isrc,
                        meta.title.clone(),
                        meta.artist.clone(),
                        meta.album.clone(),
                    )
                    .await
                {
                    FetchOutcome::Hit(lyrics) => return FetchOutcome::Hit(lyrics),
                    FetchOutcome::Transient => return FetchOutcome::Transient,
                    FetchOutcome::Miss => continue,
                }
            }
        }

        // 2. Search fallback using title + artist.
        let Some(title) = meta
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return FetchOutcome::Miss;
        };
        let artist = meta
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let query = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{artist} {title}")
        };

        let hits = match self.search(&query).await {
            Ok(hits) => hits,
            Err(SearchError::Transient) => return FetchOutcome::Transient,
            Err(SearchError::Miss) => return FetchOutcome::Miss,
        };

        let Some(best) = pick_best_hit(&hits, meta) else {
            return FetchOutcome::Miss;
        };
        let Some(isrc) = normalize_isrc(&best.isrc) else {
            return FetchOutcome::Miss;
        };

        self.fetch_by_isrc(
            &isrc,
            nonempty(&best.title).or_else(|| meta.title.clone()),
            nonempty(&best.artist).or_else(|| meta.artist.clone()),
            best.album
                .as_deref()
                .and_then(nonempty)
                .or_else(|| meta.album.clone()),
        )
        .await
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchHit>, SearchError> {
        let response = match self
            .http
            .get(format!("{BASE_URL}/search.json"))
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .query(&[("q", query)])
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return Err(SearchError::Transient),
        };

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.record_rate_limit(response.headers().get(reqwest::header::RETRY_AFTER));
            return Err(SearchError::Transient);
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(SearchError::Miss);
        }
        if status.is_server_error() {
            return Err(SearchError::Transient);
        }
        if !status.is_success() {
            return Err(SearchError::Miss);
        }

        match response.json::<SearchResponse>().await {
            Ok(payload) => Ok(payload.hits),
            Err(_) => Err(SearchError::Miss),
        }
    }

    async fn fetch_by_isrc(
        &self,
        isrc: &str,
        title: Option<String>,
        artist: Option<String>,
        album: Option<String>,
    ) -> FetchOutcome {
        let page_url = track_page_url(isrc);

        // Prefer TTML for full word/syllable timing, duet agents, background vocals,
        // and songwriter credits.
        match self.get_text(&format!("{BASE_URL}/s/{isrc}.ttml")).await {
            TextOutcome::Ok(xml) => {
                if let Some(lyrics) = parse_ttml_lyrics(
                    &xml,
                    &page_url,
                    title.clone(),
                    artist.clone(),
                    album.clone(),
                ) {
                    return FetchOutcome::Hit(lyrics);
                }
            }
            TextOutcome::NotFound => return FetchOutcome::Miss,
            TextOutcome::Transient => return FetchOutcome::Transient,
        }

        // Fall back to LRC if TTML existed but failed to parse.
        match self.get_text(&format!("{BASE_URL}/s/{isrc}.lrc")).await {
            TextOutcome::Ok(lrc_text) => {
                if let Some(lyrics) = parse_lrc_lyrics(&lrc_text, &page_url, title, artist, album) {
                    return FetchOutcome::Hit(lyrics);
                }
                FetchOutcome::Miss
            }
            TextOutcome::NotFound => FetchOutcome::Miss,
            TextOutcome::Transient => FetchOutcome::Transient,
        }
    }

    async fn get_text(&self, url: &str) -> TextOutcome {
        let response = match self
            .http
            .get(url)
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return TextOutcome::Transient,
        };

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.record_rate_limit(response.headers().get(reqwest::header::RETRY_AFTER));
            return TextOutcome::Transient;
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return TextOutcome::NotFound;
        }
        if status.is_server_error() {
            return TextOutcome::Transient;
        }
        if !status.is_success() {
            return TextOutcome::NotFound;
        }

        match response.text().await {
            Ok(text) => TextOutcome::Ok(text),
            Err(_) => TextOutcome::Transient,
        }
    }
}

enum SearchError {
    Miss,
    Transient,
}

enum TextOutcome {
    Ok(String),
    NotFound,
    Transient,
}

fn track_page_url(isrc: &str) -> String {
    format!("{BASE_URL}/s/{isrc}")
}

fn parse_ttml_lyrics(
    xml: &str,
    page_url: &str,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
) -> Option<Lyrics> {
    let mut parsed = ttml::parse(xml)?;
    parsed.source = LyricsSource::LrcRed;
    parsed.source_url = Some(page_url.to_string());
    if parsed.title.is_none() {
        parsed.title = title;
    }
    if parsed.artist.is_none() {
        parsed.artist = artist;
    }
    if parsed.album.is_none() {
        parsed.album = album;
    }
    Some(parsed)
}

fn parse_lrc_lyrics(
    lrc_text: &str,
    page_url: &str,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
) -> Option<Lyrics> {
    let parsed = lyrics::parse(lrc_text);
    if !parsed.has_synced && parsed.plain.is_none() {
        return None;
    }
    let mut out = lyrics::to_lyrics(&parsed, LyricsSource::LrcRed);
    out.source_url = Some(page_url.to_string());
    if out.title.is_none() {
        out.title = title;
    }
    if out.artist.is_none() {
        out.artist = artist;
    }
    if out.album.is_none() {
        out.album = album;
    }
    Some(out)
}

fn normalize_isrc(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && *ch != '-')
        .map(|ch| ch.to_ascii_uppercase())
        .collect();
    if cleaned.len() == 12 && cleaned.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        Some(cleaned)
    } else {
        None
    }
}

fn cache_key(meta: &LyricsMeta) -> String {
    let isrc = meta
        .isrc
        .as_deref()
        .and_then(|list| list.iter().find_map(|raw| normalize_isrc(raw)))
        .unwrap_or_default();
    format!(
        "{}|{}|{}|{}|{}",
        isrc,
        meta.title
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        meta.artist
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        meta.album
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        meta.duration
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| d.round() as u64)
            .unwrap_or(0)
    )
}

fn pick_best_hit<'a>(hits: &'a [SearchHit], meta: &LyricsMeta) -> Option<&'a SearchHit> {
    let target_title = meta.title.as_deref().map(normalize).unwrap_or_default();
    let target_artist = meta.artist.as_deref().map(normalize).unwrap_or_default();
    let target_album = meta.album.as_deref().map(normalize).unwrap_or_default();
    let target_duration = meta
        .duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);

    let mut best: Option<(i32, f64, &'a SearchHit)> = None;

    for hit in hits {
        if normalize_isrc(&hit.isrc).is_none() {
            continue;
        }

        let hit_title = normalize(&hit.title);
        let hit_artist = normalize(&hit.artist);
        let hit_album = hit.album.as_deref().map(normalize).unwrap_or_default();

        let title_score = if target_title.is_empty() {
            0
        } else if hit_title == target_title {
            10
        } else if hit_title.contains(&target_title) || target_title.contains(&hit_title) {
            6
        } else if token_overlap(&hit_title, &target_title) >= 0.5 {
            3
        } else {
            -10
        };

        // Do not accept a hit whose title does not match at all.
        if !target_title.is_empty() && title_score < 0 {
            continue;
        }

        let artist_score = if target_artist.is_empty() {
            0
        } else if hit_artist == target_artist {
            8
        } else if hit_artist.contains(&target_artist) || target_artist.contains(&hit_artist) {
            4
        } else if token_overlap(&hit_artist, &target_artist) >= 0.5 {
            2
        } else {
            -8
        };

        if !target_artist.is_empty() && artist_score < 0 {
            continue;
        }

        let album_score = if target_album.is_empty() || hit_album.is_empty() {
            0
        } else if hit_album == target_album {
            3
        } else if hit_album.contains(&target_album) || target_album.contains(&hit_album) {
            1
        } else {
            0
        };

        let (duration_score, delta) = if target_duration > 0.0 {
            let d = hit
                .duration
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| (v - target_duration).abs())
                .unwrap_or(f64::MAX);
            let s = if d <= 3.0 {
                8
            } else if d <= 8.0 {
                4
            } else if d <= 15.0 {
                1
            } else if d <= 30.0 {
                -2
            } else {
                -6
            };
            (s, d)
        } else {
            (0, 0.0)
        };

        let score = title_score + artist_score + album_score + duration_score;
        if score < 2 {
            continue;
        }

        let better = match best {
            None => true,
            Some((best_score, best_delta, _)) => {
                score > best_score || (score == best_score && delta < best_delta)
            }
        };
        if better {
            best = Some((score, delta, hit));
        }
    }

    best.map(|(_, _, hit)| hit)
}

fn token_overlap(a: &str, b: &str) -> f64 {
    let a_tokens: HashSet<&str> = a.split_whitespace().collect();
    let b_tokens: HashSet<&str> = b.split_whitespace().collect();
    if a_tokens.is_empty() || b_tokens.is_empty() {
        return 0.0;
    }
    let shared = a_tokens.intersection(&b_tokens).count();
    let denom = a_tokens.len().min(b_tokens.len());
    shared as f64 / denom as f64
}

fn nonempty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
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

    #[test]
    fn normalizes_valid_isrc_and_rejects_invalid() {
        assert_eq!(
            normalize_isrc("gb-um7-10-29604").as_deref(),
            Some("GBUM71029604")
        );
        assert_eq!(
            normalize_isrc(" GBAYE9200070 ").as_deref(),
            Some("GBAYE9200070")
        );
        assert!(normalize_isrc("too-short").is_none());
        assert!(normalize_isrc("GBUM71029604/../../etc").is_none());
    }

    #[test]
    fn picks_best_search_hit_by_duration_and_album() {
        let hits: Vec<SearchHit> = serde_json::from_str(
            r#"[
                {
                    "isrc": "GBUM71805979",
                    "title": "Bohemian Rhapsody (Live Aid)",
                    "artist": "Queen",
                    "album": "Bohemian Rhapsody (The Original Soundtrack)",
                    "duration": 147.84
                },
                {
                    "isrc": "GBUM71029604",
                    "title": "Bohemian Rhapsody (Remastered 2011)",
                    "artist": "Queen",
                    "album": "A Night at the Opera",
                    "duration": 356.52
                },
                {
                    "isrc": "GBCEG0100046",
                    "title": "Bohemian Rhapsody (Live)",
                    "artist": "Queen",
                    "album": "Live Killers",
                    "duration": 352.04
                }
            ]"#,
        )
        .expect("valid hits");

        let meta = LyricsMeta {
            title: Some("Bohemian Rhapsody".into()),
            artist: Some("Queen".into()),
            album: Some("A Night at the Opera".into()),
            duration: Some(355.0),
            isrc: None,
        };

        let best = pick_best_hit(&hits, &meta).expect("best hit");
        assert_eq!(best.isrc, "GBUM71029604");
    }

    #[test]
    fn rejects_unrelated_search_hits() {
        let hits = vec![SearchHit {
            isrc: "USRC17607839".into(),
            title: "Completely Different Song".into(),
            artist: "Other Artist".into(),
            album: Some("Other Album".into()),
            duration: Some(200.0),
        }];
        let meta = LyricsMeta {
            title: Some("Creep".into()),
            artist: Some("Radiohead".into()),
            album: Some("Pablo Honey".into()),
            duration: Some(238.0),
            isrc: None,
        };
        assert!(pick_best_hit(&hits, &meta).is_none());
    }

    #[test]
    fn parses_lrcred_ttml_with_source_and_url() {
        let sample = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:lrc="http://lrc.red/lyric-ttml-internal" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" lrc:timing="Word" xml:lang="en"><head><metadata><sourceMetadata xmlns="http://lrc.red/lyric-ttml-internal"><songwriters><songwriter>Freddie Mercury</songwriter></songwriters></sourceMetadata></metadata></head><body dur="5:54.320"><div begin="0.000" end="10.000" lrc:songPart="Intro"><p begin="0.000" end="2.906" lrc:key="L1" ttm:agent="v1"><span begin="0.000" end="0.458">Is</span> <span begin="0.458" end="0.806">this</span> <span begin="0.806" end="1.224">the</span> <span begin="1.224" end="2.057">real</span> <span begin="2.057" end="2.906">life?</span></p><p begin="3.725" end="6.373" lrc:key="L2" ttm:agent="v1"><span begin="3.725" end="4.140">Is</span> <span begin="4.140" end="4.526">this</span> <span begin="4.526" end="4.891">just</span> <span begin="4.891" end="5.274">fan</span><span begin="5.274" end="5.527">ta</span><span begin="5.527" end="6.373">sy?</span></p></div></body></tt>"#;

        let lyrics = parse_ttml_lyrics(
            sample,
            "https://lrc.red/s/GBUM71029604",
            Some("Bohemian Rhapsody".into()),
            Some("Queen".into()),
            Some("A Night at the Opera".into()),
        )
        .expect("parsed TTML");

        assert_eq!(lyrics.source, LyricsSource::LrcRed);
        assert_eq!(
            lyrics.source_url.as_deref(),
            Some("https://lrc.red/s/GBUM71029604")
        );
        assert_eq!(
            lyrics.song_writers.as_deref(),
            Some(&["Freddie Mercury".to_string()][..])
        );
        let lines = lyrics.synced.expect("synced lines");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Is this the real life?");
        assert_eq!(lines[1].text, "Is this just fantasy?");
        let syls = lines[1].syllables.as_ref().expect("syllables");
        assert_eq!(syls.len(), 6);
        assert_eq!(syls[3].text, "fan");
        assert_eq!(syls[4].text, "ta");
        assert_eq!(syls[5].text, "sy?");
    }

    /// Hits the real lrc.red API. Run with `cargo test lrcred -- --ignored`.
    #[test]
    #[ignore]
    fn fetches_from_lrcred() {
        let client = reqwest::Client::new();
        let lrcred = LrcRed::new(client);
        let meta = LyricsMeta {
            title: Some("Bohemian Rhapsody".into()),
            artist: Some("Queen".into()),
            album: Some("A Night at the Opera".into()),
            duration: Some(356.5),
            isrc: Some(vec!["GBUM71029604".into()]),
        };
        let lyrics = tauri::async_runtime::block_on(lrcred.fetch(&meta)).expect("lrc.red lyrics");
        assert_eq!(lyrics.source, LyricsSource::LrcRed);
        assert_eq!(
            lyrics.source_url.as_deref(),
            Some("https://lrc.red/s/GBUM71029604")
        );
        assert!(lyrics.synced.is_some());
    }
}
