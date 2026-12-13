//! Automatic word- and syllable-synced lyrics lookup via LyricsPlus
//! (open multi-source TTML/Apple Music/Musixmatch backend, no auth required).
//!
//! Provides per-syllable timing, duet/speaker alignment (`v1` vs `v2`), and
//! background vocal (adlib) separation for the ambient lyrics view.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::lrclib::LyricsMeta;
use crate::server::types::{LyricLine, LyricSyllable, Lyrics, LyricsSource};

const MIRRORS: &[&str] = &[
    "https://lyricsplus.binimum.org/v2/lyrics/get",
    "https://lyricsplus-seven.vercel.app/v2/lyrics/get",
];
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const HEDGE_DELAY: Duration = Duration::from_millis(1500);
const MAX_CONCURRENT_REQUESTS: usize = 4;
const MAX_CACHE_ENTRIES: usize = 128;

enum FetchOutcome {
    Found(Lyrics),
    NotFound,
    TransientError,
}

#[derive(Clone)]
pub struct LyricsPlus {
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, Option<Lyrics>>>>,
    inflight: Arc<AsyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    slots: Arc<Semaphore>,
}

impl LyricsPlus {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            cache: Arc::new(Mutex::new(HashMap::new())),
            inflight: Arc::new(AsyncMutex::new(HashMap::new())),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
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
        let title = meta.title.as_deref()?.trim();
        let artist = meta.artist.as_deref()?.trim();
        if title.is_empty() || artist.is_empty() {
            return None;
        }

        let key = cache_key(meta);
        if let Some(cached) = self.lookup_cache(&key) {
            return cached;
        }

        let gate = {
            let mut map = self.inflight.lock().await;
            map.entry(key.clone())
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        let _guard = gate.lock().await;

        if let Some(cached) = self.lookup_cache(&key) {
            self.release_inflight(&key, &gate).await;
            return cached;
        }

        let Ok(_permit) = self.slots.acquire().await else {
            self.release_inflight(&key, &gate).await;
            return None;
        };

        let outcome = self.query_mirrors(title, artist, meta).await;
        let result = match outcome {
            FetchOutcome::Found(lyrics) => {
                self.insert_cache(key.clone(), Some(lyrics.clone()));
                Some(lyrics)
            }
            FetchOutcome::NotFound => {
                self.insert_cache(key.clone(), None);
                None
            }
            FetchOutcome::TransientError => None,
        };

        self.release_inflight(&key, &gate).await;
        result
    }

    fn lookup_cache(&self, key: &str) -> Option<Option<Lyrics>> {
        self.cache.lock().ok().and_then(|map| map.get(key).cloned())
    }

    fn insert_cache(&self, key: String, value: Option<Lyrics>) {
        if let Ok(mut map) = self.cache.lock() {
            if map.len() >= MAX_CACHE_ENTRIES {
                map.clear();
            }
            map.insert(key, value);
        }
    }

    async fn release_inflight(&self, key: &str, gate: &Arc<AsyncMutex<()>>) {
        let mut map = self.inflight.lock().await;
        if map.get(key).is_some_and(|entry| Arc::ptr_eq(entry, gate))
            && Arc::strong_count(gate) == 2
        {
            map.remove(key);
        }
    }

    async fn query_one_mirror(&self, endpoint: &str, params: &[(&str, String)]) -> FetchOutcome {
        let response = match self
            .http
            .get(endpoint)
            .query(params)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return FetchOutcome::TransientError,
        };

        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return FetchOutcome::NotFound;
        }
        if !status.is_success() {
            return FetchOutcome::TransientError;
        }

        let Ok(payload) = response.json::<ApiResponse>().await else {
            return FetchOutcome::TransientError;
        };
        match parse_response(payload) {
            Some(lyrics) => FetchOutcome::Found(lyrics),
            None => FetchOutcome::NotFound,
        }
    }

    async fn query_mirrors(&self, title: &str, artist: &str, meta: &LyricsMeta) -> FetchOutcome {
        let mut params: Vec<(&str, String)> = vec![
            ("title", title.to_string()),
            ("artist", artist.to_string()),
            ("source", "apple,lyricsplus,musixmatch,spotify".to_string()),
        ];
        if let Some(album) = meta
            .album
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            params.push(("album", album.to_string()));
        }
        if let Some(duration) = meta.duration.filter(|d| d.is_finite() && *d > 0.0) {
            params.push(("duration", (duration.round() as u64).to_string()));
        }

        let mut saw_transient = false;

        if MIRRORS.len() == 2 {
            let primary = self.query_one_mirror(MIRRORS[0], &params);
            tokio::pin!(primary);

            tokio::select! {
                res = &mut primary => {
                    match res {
                        FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                        FetchOutcome::TransientError => saw_transient = true,
                        FetchOutcome::NotFound => {}
                    }
                    match self.query_one_mirror(MIRRORS[1], &params).await {
                        FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                        FetchOutcome::TransientError => saw_transient = true,
                        FetchOutcome::NotFound => {}
                    }
                }
                _ = tokio::time::sleep(HEDGE_DELAY) => {
                    let secondary = self.query_one_mirror(MIRRORS[1], &params);
                    tokio::pin!(secondary);

                    tokio::select! {
                        res = &mut primary => {
                            match res {
                                FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                                FetchOutcome::TransientError => saw_transient = true,
                                FetchOutcome::NotFound => {}
                            }
                            match secondary.await {
                                FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                                FetchOutcome::TransientError => saw_transient = true,
                                FetchOutcome::NotFound => {}
                            }
                        }
                        res = &mut secondary => {
                            match res {
                                FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                                FetchOutcome::TransientError => saw_transient = true,
                                FetchOutcome::NotFound => {}
                            }
                            match primary.await {
                                FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                                FetchOutcome::TransientError => saw_transient = true,
                                FetchOutcome::NotFound => {}
                            }
                        }
                    }
                }
            }
        } else {
            for endpoint in MIRRORS {
                match self.query_one_mirror(endpoint, &params).await {
                    FetchOutcome::Found(lyrics) => return FetchOutcome::Found(lyrics),
                    FetchOutcome::TransientError => saw_transient = true,
                    FetchOutcome::NotFound => {}
                }
            }
        }

        if saw_transient {
            FetchOutcome::TransientError
        } else {
            FetchOutcome::NotFound
        }
    }
}

#[derive(Debug, Deserialize)]
struct ApiResponse {
    #[serde(rename = "type", default)]
    sync_type: String,
    #[serde(default)]
    metadata: Option<ApiMetadata>,
    #[serde(default)]
    lyrics: Vec<ApiLine>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiMetadata {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    song_writers: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct ApiLine {
    #[serde(default)]
    time: u64,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    syllabus: Vec<ApiSyllable>,
    #[serde(default)]
    element: Option<ApiElement>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiSyllable {
    #[serde(default)]
    time: u64,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    is_background: bool,
}

#[derive(Debug, Deserialize)]
struct ApiElement {
    #[serde(default)]
    singer: Option<String>,
}

fn cache_key(meta: &LyricsMeta) -> String {
    format!(
        "{}|{}|{}|{}",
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

fn is_opposite_speaker(singer: Option<&str>) -> bool {
    let Some(singer) = singer.map(str::trim) else {
        return false;
    };
    let Some(num_str) = singer.strip_prefix('v') else {
        return false;
    };
    let Ok(num) = num_str.parse::<u32>() else {
        return false;
    };
    // Apple Music / TTML uses `v1` for the lead singer, `v2` (and other even
    // person indices < 1000) for the second singer, and `v1000` for group vocals.
    num > 0 && num < 1000 && num.is_multiple_of(2)
}

fn strip_outer_parens(syllables: &mut [LyricSyllable]) {
    for syl in syllables.iter_mut() {
        if syl.text.contains('(') || syl.text.contains(')') {
            syl.text = syl.text.replace(['(', ')'], "");
        }
    }
}

fn parse_response(payload: ApiResponse) -> Option<Lyrics> {
    if payload.lyrics.is_empty() {
        return None;
    }

    let is_static = payload.sync_type.eq_ignore_ascii_case("static");
    let meta = payload.metadata;

    if is_static {
        let plain: String = payload
            .lyrics
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n");
        let trimmed = plain.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        return Some(Lyrics {
            plain: Some(trimmed),
            synced: None,
            title: meta.as_ref().and_then(|m| m.title.clone()),
            artist: meta.as_ref().and_then(|m| m.artist.clone()),
            album: meta.as_ref().and_then(|m| m.album.clone()),
            source: LyricsSource::LyricsPlus,
            source_url: None,
            song_writers: meta
                .as_ref()
                .and_then(|m| m.song_writers.clone())
                .filter(|w| !w.is_empty()),
        });
    }

    let mut synced = Vec::with_capacity(payload.lyrics.len());
    let mut plain_lines = Vec::with_capacity(payload.lyrics.len());

    for line in payload.lyrics {
        let opposite_aligned =
            is_opposite_speaker(line.element.as_ref().and_then(|el| el.singer.as_deref()));
        let line_end = if line.duration > 0 {
            Some(line.time.saturating_add(line.duration))
        } else {
            None
        };

        let mut lead_syllables = Vec::new();
        let mut bg_syllables = Vec::new();
        let has_explicit_bg = line.syllabus.iter().any(|s| s.is_background);
        let mut paren_depth: i32 = 0;

        for s in line.syllabus {
            if s.text.is_empty() {
                continue;
            }
            let is_bg = if has_explicit_bg {
                s.is_background
            } else {
                let starts_paren = s.text.trim_start().starts_with('(');
                let in_paren = paren_depth > 0 || starts_paren;
                for ch in s.text.chars() {
                    if ch == '(' {
                        paren_depth += 1;
                    } else if ch == ')' && paren_depth > 0 {
                        paren_depth -= 1;
                    }
                }
                in_paren
            };

            let item = LyricSyllable {
                start_ms: s.time,
                end_ms: s.time.saturating_add(s.duration.max(1)),
                text: s.text,
                is_background: is_bg,
            };
            if is_bg {
                bg_syllables.push(item);
            } else {
                lead_syllables.push(item);
            }
        }

        if !bg_syllables.is_empty() {
            strip_outer_parens(&mut bg_syllables);
        }

        let (text, syllables, background, is_background) = if !lead_syllables.is_empty() {
            let lead_text: String = lead_syllables.iter().map(|s| s.text.as_str()).collect();
            let bg = if bg_syllables.is_empty() {
                None
            } else {
                Some(bg_syllables)
            };
            (
                lead_text.trim().to_string(),
                Some(lead_syllables),
                bg,
                false,
            )
        } else if !bg_syllables.is_empty() {
            let bg_text: String = bg_syllables.iter().map(|s| s.text.as_str()).collect();
            (bg_text.trim().to_string(), Some(bg_syllables), None, true)
        } else {
            (line.text.trim().to_string(), None, None, false)
        };

        if !text.is_empty() {
            plain_lines.push(text.clone());
        }

        synced.push(LyricLine {
            start_ms: line.time,
            end_ms: line_end,
            text,
            syllables,
            background,
            opposite_aligned,
            is_background,
        });
    }

    if synced.is_empty() {
        return None;
    }

    Some(Lyrics {
        plain: (!plain_lines.is_empty()).then(|| plain_lines.join("\n")),
        synced: Some(synced),
        title: meta.as_ref().and_then(|m| m.title.clone()),
        artist: meta.as_ref().and_then(|m| m.artist.clone()),
        album: meta.as_ref().and_then(|m| m.album.clone()),
        source: LyricsSource::LyricsPlus,
        source_url: None,
        song_writers: meta
            .as_ref()
            .and_then(|m| m.song_writers.clone())
            .filter(|w| !w.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_word_synced_duet_and_background_vocals() {
        let raw = r#"{
            "type": "Word",
            "metadata": {
                "title": "Test Song",
                "artist": "Singer A, Singer B",
                "album": "Test Album"
            },
            "lyrics": [
                {
                    "time": 1000,
                    "duration": 2000,
                    "text": "(Yeah)Hello world",
                    "syllabus": [
                        { "time": 1000, "duration": 400, "text": "(Yeah)", "isBackground": true },
                        { "time": 1400, "duration": 600, "text": "Hel" },
                        { "time": 2000, "duration": 400, "text": "lo " },
                        { "time": 2400, "duration": 600, "text": "world" }
                    ],
                    "element": { "singer": "v1" }
                },
                {
                    "time": 3200,
                    "duration": 1500,
                    "text": "Reply line",
                    "syllabus": [
                        { "time": 3200, "duration": 700, "text": "Reply " },
                        { "time": 3900, "duration": 800, "text": "line" }
                    ],
                    "element": { "singer": "v2" }
                },
                {
                    "time": 5000,
                    "duration": 800,
                    "text": "(Ooh)",
                    "syllabus": [
                        { "time": 5000, "duration": 800, "text": "(Ooh)", "isBackground": true }
                    ],
                    "element": { "singer": "v1000" }
                }
            ]
        }"#;

        let payload: ApiResponse = serde_json::from_str(raw).unwrap();
        let lyrics = parse_response(payload).unwrap();
        assert_eq!(lyrics.source, LyricsSource::LyricsPlus);
        let lines = lyrics.synced.unwrap();
        assert_eq!(lines.len(), 3);

        // Line 0: lead + background adlib stripped of outer parens, primary speaker
        assert_eq!(lines[0].text, "Hello world");
        assert!(!lines[0].opposite_aligned);
        assert!(!lines[0].is_background);
        assert_eq!(lines[0].syllables.as_ref().unwrap().len(), 3);
        let bg = lines[0].background.as_ref().unwrap();
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].text, "Yeah");

        // Line 1: secondary speaker (v2) is right-aligned
        assert!(lines[1].opposite_aligned);
        assert_eq!(lines[1].text, "Reply line");

        // Line 2: standalone background line, group vocals (v1000) not opposite-aligned
        assert!(lines[2].is_background);
        assert!(!lines[2].opposite_aligned);
        assert_eq!(lines[2].text, "Ooh");
    }

    #[test]
    fn splits_parenthesized_adlibs_without_explicit_flag() {
        let raw = r#"{
            "type": "Word",
            "lyrics": [
                {
                    "time": 12435,
                    "duration": 2560,
                    "text": "You didn't listen (I'm trippin', I'm trippin')",
                    "syllabus": [
                        { "time": 13628, "duration": 157, "text": "You " },
                        { "time": 13785, "duration": 321, "text": "didn't " },
                        { "time": 14106, "duration": 189, "text": "listen " },
                        { "time": 14295, "duration": 21, "text": "(I'm " },
                        { "time": 14316, "duration": 519, "text": "trippin', " },
                        { "time": 14835, "duration": 80, "text": "I'm " },
                        { "time": 14915, "duration": 80, "text": "trippin')" }
                    ],
                    "element": { "singer": "v1" }
                }
            ]
        }"#;

        let payload: ApiResponse = serde_json::from_str(raw).unwrap();
        let lyrics = parse_response(payload).unwrap();
        let lines = lyrics.synced.unwrap();
        assert_eq!(lines[0].text, "You didn't listen");
        let bg = lines[0].background.as_ref().unwrap();
        let bg_text: String = bg.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(bg_text, "I'm trippin', I'm trippin'");
    }
}
