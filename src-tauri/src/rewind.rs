//! Local listening history and the annual "hush Rewind" recap.
//!
//! Every completed listen (or skipped track) is appended to a small NDJSON
//! file. The frontend sends the local calendar parts alongside the timestamp so
//! aggregation does not need a timezone database in Rust. Stats are computed on
//! demand for a selected year.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{HushError, Result};

/// A listen only counts as a "play" once this much actual playing time has
/// elapsed. Shorter listens still contribute to total minutes.
pub const MIN_PLAY_MS: u64 = 30_000;

/// Ignore accidental/instant track changes below this threshold.
const MIN_LISTEN_MS: u64 = 10_000;

/// Keep the history bounded. Real events are 400–500 bytes, so the cap is
/// roughly 40–50 MB in the worst case — plenty for several years of normal
/// listening while still bounding startup and aggregation cost.
const MAX_EVENTS: usize = 100_000;

const HISTORY_FILE: &str = "listening-history.jsonl";

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayEvent {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub artist_id: String,
    pub cover_art: String,
    pub genre: String,
    /// Actual playing time, excluding paused time.
    pub played_ms: u64,
    /// Optional track duration in milliseconds, used to estimate completion/skip ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// True when the user was listening as a guest in someone else's Listen Together session.
    #[serde(default, skip_serializing_if = "is_false")]
    pub listen_together_guest: bool,
    /// Unix timestamp in milliseconds when the listen ended.
    pub at: u64,
    /// Local calendar parts captured by the frontend at listen time.
    pub year: i32,
    /// 1–12.
    pub month: u32,
    /// 1–31.
    pub day: u32,
    /// 0–23.
    pub hour: u32,
    /// 0 = Sunday … 6 = Saturday.
    pub weekday: u32,
}

fn trim_in_place(value: &mut String) {
    let trimmed = value.trim();
    if trimmed.len() != value.len() {
        *value = trimmed.to_string();
    }
}

impl PlayEvent {
    fn sanitize(&mut self) {
        trim_in_place(&mut self.song_id);
        trim_in_place(&mut self.title);
        trim_in_place(&mut self.artist);
        trim_in_place(&mut self.album);
        trim_in_place(&mut self.album_id);
        trim_in_place(&mut self.artist_id);
        trim_in_place(&mut self.cover_art);
        trim_in_place(&mut self.genre);

        // Guard against bad or malicious payloads.
        self.played_ms = self.played_ms.min(24 * 60 * 60 * 1000);
        if self.at == 0 {
            self.at = now_ms();
        }

        let (year, month, day, hour, weekday) = local_parts_from_ms(self.at);
        if !(1970..=9999).contains(&self.year) {
            self.year = year;
        }
        if !(1..=12).contains(&self.month) {
            self.month = month;
        }
        if self.day < 1 || self.day > days_in_month(self.year, self.month) {
            self.day = day.min(days_in_month(self.year, self.month));
        }
        if self.hour > 23 {
            self.hour = hour;
        }
        if self.weekday > 6 {
            self.weekday = weekday;
        }
    }

    fn artist_key(&self) -> String {
        let name = self.artist.trim();
        if name.is_empty() {
            "unknown artist".to_string()
        } else {
            name.to_lowercase()
        }
    }

    fn display_artist(&self) -> String {
        let name = self.artist.trim();
        if name.is_empty() {
            "Unknown artist".to_string()
        } else {
            name.to_string()
        }
    }

    fn display_album(&self) -> String {
        let name = self.album.trim();
        if name.is_empty() {
            "Unknown album".to_string()
        } else {
            name.to_string()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub artist_id: String,
    pub cover_art: String,
    pub genre: String,
    pub plays: u32,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopArtist {
    pub name: String,
    pub id: String,
    pub cover_art: String,
    pub plays: u32,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopAlbum {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub cover_art: String,
    pub plays: u32,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopGenre {
    pub name: String,
    pub plays: u32,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusiestDay {
    /// `YYYY-MM-DD` in the listener's local calendar.
    pub date: String,
    pub ms: u64,
    pub plays: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rewind {
    pub year: i32,
    pub available_years: Vec<i32>,
    pub total_ms: u64,
    pub total_plays: u32,
    pub unique_tracks: u32,
    pub unique_artists: u32,
    pub unique_albums: u32,
    /// Artists heard for the first time ever during this year.
    pub new_artists: u32,
    /// Whether the history contains any listening before this year. Without a
    /// baseline, every artist would look "new".
    pub has_prior_history: bool,
    pub top_tracks: Vec<TopTrack>,
    pub top_artists: Vec<TopArtist>,
    pub top_albums: Vec<TopAlbum>,
    pub top_genres: Vec<TopGenre>,
    /// Sum of all genre assignments, used for accurate genre percentages when
    /// a track carries multiple tags.
    pub genre_total_ms: u64,
    /// Milliseconds per month, January first.
    pub months: Vec<u64>,
    /// Milliseconds per local hour, midnight first.
    pub hours: Vec<u64>,
    /// Milliseconds per weekday, Sunday first.
    pub weekdays: Vec<u64>,
    pub busiest_day: Option<BusiestDay>,
    pub longest_streak: u32,
    pub days_listened: u32,
    pub first_play_at: Option<u64>,
    pub last_play_at: Option<u64>,
}

/// Atomic-ish append-only history store.
pub struct RewindStore {
    path: PathBuf,
    events: Mutex<Arc<Vec<PlayEvent>>>,
    loaded: AtomicBool,
    ready_signal: (Mutex<bool>, Condvar),
}

fn load_events_from_disk(path: &std::path::Path) -> Vec<PlayEvent> {
    let mut events: Vec<PlayEvent> = std::fs::read_to_string(path)
        .map(|raw| {
            raw.lines()
                .filter_map(|line| serde_json::from_str::<PlayEvent>(line).ok())
                // Validate what came off disk: a hand-edited or partially
                // written line can still deserialize thanks to defaults.
                .map(|mut event| {
                    event.sanitize();
                    event
                })
                .filter(|event| event.played_ms >= MIN_LISTEN_MS && !event.title.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if events.len() > MAX_EVENTS {
        let drain = events.len() - MAX_EVENTS;
        events.drain(0..drain);
    }
    events
}

impl RewindStore {
    pub fn load(data_dir: PathBuf) -> Self {
        let path = data_dir.join(HISTORY_FILE);
        let events = load_events_from_disk(&path);
        Self {
            path,
            events: Mutex::new(Arc::new(events)),
            loaded: AtomicBool::new(true),
            ready_signal: (Mutex::new(true), Condvar::new()),
        }
    }

    /// Create a history store whose disk file is loaded asynchronously on a background thread.
    pub fn load_in_background(data_dir: PathBuf) -> Arc<Self> {
        let path = data_dir.join(HISTORY_FILE);
        let store = Arc::new(Self {
            path: path.clone(),
            events: Mutex::new(Arc::new(Vec::new())),
            loaded: AtomicBool::new(false),
            ready_signal: (Mutex::new(false), Condvar::new()),
        });
        let bg = Arc::clone(&store);
        std::thread::spawn(move || {
            let events = load_events_from_disk(&path);
            if let Ok(mut guard) = bg.events.lock() {
                *guard = Arc::new(events);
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

    pub fn snapshot(&self) -> Result<Arc<Vec<PlayEvent>>> {
        self.wait_ready();
        self.events
            .lock()
            .map(|guard| Arc::clone(&guard))
            .map_err(|_| HushError::Other("Listening history lock poisoned.".into()))
    }

    pub fn record(&self, mut event: PlayEvent) -> Result<()> {
        self.wait_ready();
        event.sanitize();
        if event.played_ms < MIN_LISTEN_MS || event.title.is_empty() {
            return Ok(());
        }

        let mut guard = self
            .events
            .lock()
            .map_err(|_| HushError::Other("Listening history lock poisoned.".into()))?;

        if guard.len() >= MAX_EVENTS {
            // Drop the oldest quarter in one rewrite so we do not pay the
            // compaction cost on every subsequent listen. Persist before
            // replacing the in-memory list so a failed write cannot lose data.
            let mut next = (**guard).clone();
            next.push(event);
            let keep = MAX_EVENTS - MAX_EVENTS / 4;
            let drain = next.len().saturating_sub(keep);
            if drain > 0 {
                next.drain(0..drain);
            }
            self.persist(&next)?;
            *guard = Arc::new(next);
        } else {
            self.append(&event)?;
            Arc::make_mut(&mut *guard).push(event);
        }

        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        self.wait_ready();
        let mut guard = self
            .events
            .lock()
            .map_err(|_| HushError::Other("Listening history lock poisoned.".into()))?;
        // Only clear memory once the file is actually gone, otherwise a
        // later append would resurrect the old history on next launch.
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        Arc::make_mut(&mut *guard).clear();
        Ok(())
    }

    fn append(&self, event: &PlayEvent) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let line = serde_json::to_string(event)?;
        // A crash can leave a truncated final line. Without this check the
        // next event would be concatenated onto it and both lines would be
        // discarded by `load`.
        let needs_newline = self.ends_without_newline()?;
        let mut file = self.open_append()?;
        if needs_newline {
            file.write_all(b"\n")?;
        }
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        Ok(())
    }

    fn open_append(&self) -> Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&self.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Tighten permissions on files created by older builds too.
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        Ok(file)
    }

    fn ends_without_newline(&self) -> Result<bool> {
        let Ok(metadata) = std::fs::metadata(&self.path) else {
            return Ok(false);
        };
        if metadata.len() == 0 {
            return Ok(false);
        }
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        Ok(last[0] != b'\n')
    }

    fn persist(&self, events: &[PlayEvent]) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for event in events {
            out.push_str(&serde_json::to_string(event)?);
            out.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
            file.write_all(out.as_bytes())?;
            file.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp, out)?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[derive(Default)]
struct TrackAcc {
    id: String,
    title: String,
    artist: String,
    album: String,
    album_id: String,
    artist_id: String,
    cover_art: String,
    genre: String,
    plays: u32,
    ms: u64,
}

#[derive(Default)]
struct ArtistAcc {
    name: String,
    id: String,
    cover_art: String,
    cover_ms: u64,
    plays: u32,
    ms: u64,
}

#[derive(Default)]
struct AlbumAcc {
    id: String,
    name: String,
    artist: String,
    cover_art: String,
    cover_ms: u64,
    plays: u32,
    ms: u64,
}

#[derive(Default)]
struct GenreAcc {
    name: String,
    plays: u32,
    ms: u64,
}

#[derive(Default)]
struct DayAcc {
    ms: u64,
    plays: u32,
}

fn is_play(event: &PlayEvent) -> bool {
    event.played_ms >= MIN_PLAY_MS
}

fn track_key(event: &PlayEvent) -> String {
    if !event.song_id.is_empty() {
        return format!("id:{}", event.song_id);
    }
    format!(
        "meta:{}|{}|{}",
        event.title.to_lowercase(),
        event.artist.to_lowercase(),
        event.album.to_lowercase()
    )
}

fn album_key(event: &PlayEvent) -> String {
    if !event.album_id.is_empty() {
        return format!("id:{}", event.album_id);
    }
    format!(
        "meta:{}|{}",
        event.album.to_lowercase(),
        event.artist.to_lowercase()
    )
}

fn genres_of(event: &PlayEvent) -> Vec<String> {
    event
        .genre
        .split([';', ',', '/'])
        .map(str::trim)
        .filter(|genre| !genre.is_empty())
        .map(|genre| genre.to_string())
        .collect()
}

/// Distinct years present in the history, newest first.
pub fn available_years(events: &[PlayEvent]) -> Vec<i32> {
    let mut years: Vec<i32> = events
        .iter()
        .map(|event| event.year)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    years.sort_unstable_by(|a, b| b.cmp(a));
    years
}

/// Build the recap for one calendar year.
pub fn aggregate(events: &[PlayEvent], year: i32) -> Rewind {
    let available = available_years(events);

    // Artists heard before the selected year, used for the "new artists" stat.
    let mut prior_artists: HashSet<String> = HashSet::new();
    let mut has_prior_history = false;
    for event in events.iter().filter(|event| event.year < year) {
        has_prior_history = true;
        prior_artists.insert(event.artist_key());
    }

    let mut stats = Rewind {
        year,
        available_years: available,
        has_prior_history,
        months: vec![0; 12],
        hours: vec![0; 24],
        weekdays: vec![0; 7],
        ..Default::default()
    };

    let mut tracks: HashMap<String, TrackAcc> = HashMap::new();
    let mut artists: HashMap<String, ArtistAcc> = HashMap::new();
    let mut albums: HashMap<String, AlbumAcc> = HashMap::new();
    let mut genres: HashMap<String, GenreAcc> = HashMap::new();
    let mut days: HashMap<i64, DayAcc> = HashMap::new();
    let mut unique_tracks: HashSet<String> = HashSet::new();
    let mut unique_albums: HashSet<String> = HashSet::new();

    for event in events.iter().filter(|event| event.year == year) {
        if event.played_ms == 0 {
            continue;
        }

        let play = is_play(event);
        stats.total_ms += event.played_ms;
        if play {
            stats.total_plays = stats.total_plays.saturating_add(1);
        }
        stats.first_play_at = Some(
            stats
                .first_play_at
                .map_or(event.at, |first| first.min(event.at)),
        );
        stats.last_play_at = Some(
            stats
                .last_play_at
                .map_or(event.at, |last| last.max(event.at)),
        );

        let month = event.month.clamp(1, 12) as usize - 1;
        stats.months[month] += event.played_ms;
        stats.hours[event.hour.min(23) as usize] += event.played_ms;
        stats.weekdays[event.weekday.min(6) as usize] += event.played_ms;

        let day = days_from_civil(event.year, event.month, event.day);
        let entry = days.entry(day).or_default();
        entry.ms += event.played_ms;
        if play {
            entry.plays = entry.plays.saturating_add(1);
        }

        unique_tracks.insert(track_key(event));
        unique_albums.insert(album_key(event));

        let track = tracks.entry(track_key(event)).or_default();
        if track.title.is_empty() {
            track.id = event.song_id.clone();
            track.title = event.title.clone();
            track.artist = event.display_artist();
            track.album = event.display_album();
            track.album_id = event.album_id.clone();
            track.artist_id = event.artist_id.clone();
            track.cover_art = event.cover_art.clone();
            track.genre = event.genre.clone();
        } else if track.cover_art.is_empty() {
            track.cover_art = event.cover_art.clone();
        }
        track.ms += event.played_ms;
        if play {
            track.plays = track.plays.saturating_add(1);
        }

        let artist = artists.entry(event.artist_key()).or_default();
        if artist.name.is_empty() {
            artist.name = event.display_artist();
        }
        if artist.id.is_empty() {
            artist.id = event.artist_id.clone();
        }
        if !event.cover_art.is_empty() && event.played_ms > artist.cover_ms {
            artist.cover_art = event.cover_art.clone();
            artist.cover_ms = event.played_ms;
        }
        artist.ms += event.played_ms;
        if play {
            artist.plays = artist.plays.saturating_add(1);
        }

        let album = albums.entry(album_key(event)).or_default();
        if album.name.is_empty() {
            album.id = event.album_id.clone();
            album.name = event.display_album();
            album.artist = event.display_artist();
            album.cover_art = event.cover_art.clone();
            album.cover_ms = event.played_ms;
        } else if !event.cover_art.is_empty() && event.played_ms > album.cover_ms {
            album.cover_art = event.cover_art.clone();
            album.cover_ms = event.played_ms;
        }
        album.ms += event.played_ms;
        if play {
            album.plays = album.plays.saturating_add(1);
        }

        for name in genres_of(event) {
            let genre = genres.entry(name.to_lowercase()).or_default();
            if genre.name.is_empty() {
                genre.name = name;
            }
            genre.ms += event.played_ms;
            stats.genre_total_ms += event.played_ms;
            if play {
                genre.plays = genre.plays.saturating_add(1);
            }
        }
    }

    stats.unique_tracks = unique_tracks.len() as u32;
    stats.unique_artists = artists.len() as u32;
    stats.unique_albums = unique_albums.len() as u32;
    stats.new_artists = artists
        .keys()
        .filter(|key| !prior_artists.contains(*key))
        .count() as u32;

    let mut track_list: Vec<TrackAcc> = tracks.into_values().collect();
    track_list.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then(b.ms.cmp(&a.ms))
            .then(a.title.cmp(&b.title))
    });
    stats.top_tracks = track_list
        .into_iter()
        .take(10)
        .map(|track| TopTrack {
            id: track.id,
            title: track.title,
            artist: track.artist,
            album: track.album,
            album_id: track.album_id,
            artist_id: track.artist_id,
            cover_art: track.cover_art,
            genre: track.genre,
            plays: track.plays,
            ms: track.ms,
        })
        .collect();

    let mut artist_list: Vec<ArtistAcc> = artists.into_values().collect();
    artist_list.sort_by(|a, b| {
        b.ms.cmp(&a.ms)
            .then(b.plays.cmp(&a.plays))
            .then(a.name.cmp(&b.name))
    });
    stats.top_artists = artist_list
        .into_iter()
        .take(10)
        .map(|artist| TopArtist {
            name: artist.name,
            id: artist.id,
            cover_art: artist.cover_art,
            plays: artist.plays,
            ms: artist.ms,
        })
        .collect();

    let mut album_list: Vec<AlbumAcc> = albums.into_values().collect();
    album_list.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then(b.ms.cmp(&a.ms))
            .then(a.name.cmp(&b.name))
    });
    stats.top_albums = album_list
        .into_iter()
        .take(10)
        .map(|album| TopAlbum {
            id: album.id,
            name: album.name,
            artist: album.artist,
            cover_art: album.cover_art,
            plays: album.plays,
            ms: album.ms,
        })
        .collect();

    let mut genre_list: Vec<GenreAcc> = genres.into_values().collect();
    genre_list.sort_by(|a, b| {
        b.ms.cmp(&a.ms)
            .then(b.plays.cmp(&a.plays))
            .then(a.name.cmp(&b.name))
    });
    stats.top_genres = genre_list
        .into_iter()
        .take(8)
        .map(|genre| TopGenre {
            name: genre.name,
            plays: genre.plays,
            ms: genre.ms,
        })
        .collect();

    // Busiest day and longest streak.
    let mut busiest: Option<(i64, &DayAcc)> = None;
    for (day, entry) in &days {
        if busiest.is_none_or(|(best_day, best)| {
            entry.ms > best.ms || (entry.ms == best.ms && *day < best_day)
        }) {
            busiest = Some((*day, entry));
        }
    }
    if let Some((day, entry)) = busiest {
        let (year, month, date) = civil_from_days(day);
        stats.busiest_day = Some(BusiestDay {
            date: format!("{year:04}-{month:02}-{date:02}"),
            ms: entry.ms,
            plays: entry.plays,
        });
    }

    let mut day_numbers: Vec<i64> = days.keys().copied().collect();
    day_numbers.sort_unstable();
    let mut longest = 0u32;
    let mut run = 0u32;
    let mut previous: Option<i64> = None;
    for day in day_numbers {
        if previous.is_some_and(|prev| day == prev + 1) {
            run = run.saturating_add(1);
        } else {
            run = 1;
        }
        longest = longest.max(run);
        previous = Some(day);
    }
    stats.longest_streak = longest;
    stats.days_listened = days.len() as u32;

    stats
}

pub fn current_year() -> i32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0) as i64;
    civil_from_days(secs.div_euclid(86_400)).0
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Local calendar parts for a timestamp. Rust has no timezone database here,
/// so this is UTC; the frontend normally supplies the real local parts.
fn local_parts_from_ms(ms: u64) -> (i32, u32, u32, u32, u32) {
    let days = (ms / 86_400_000) as i64;
    let (year, month, day) = civil_from_days(days);
    let hour = ((ms / 3_600_000) % 24) as u32;
    let weekday = weekday_from_days(days);
    (year, month, day, hour, weekday)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 31,
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn weekday_from_days(days: i64) -> u32 {
    // 1970-01-01 was a Thursday; 0 = Sunday.
    (((days + 4) % 7 + 7) % 7) as u32
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year } as i64;
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = (year - era * 400) as u64;
    let month_prime = if month > 2 { month - 3 } else { month + 9 } as u64;
    let day_of_year = (153 * month_prime + 2) / 5 + day as u64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era as i64 - 719_468
}

/// Inverse of `days_from_civil`.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn event(
        title: &str,
        artist: &str,
        album: &str,
        genre: &str,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        played_ms: u64,
    ) -> PlayEvent {
        PlayEvent {
            song_id: format!("{title}-{artist}"),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            album_id: format!("{album}-id"),
            artist_id: format!("{artist}-id"),
            cover_art: format!("{album}-cover"),
            genre: genre.to_string(),
            played_ms,
            duration_ms: None,
            listen_together_guest: false,
            at: days_from_civil(year, month, day) as u64 * 86_400_000 + hour as u64 * 3_600_000,
            year,
            month,
            day,
            hour,
            weekday: weekday_from_days(days_from_civil(year, month, day)),
        }
    }

    #[test]
    fn aggregates_totals_and_top_items() {
        let events = vec![
            event("A", "Artist 1", "Album 1", "Rock", 2025, 1, 2, 20, 180_000),
            event("A", "Artist 1", "Album 1", "Rock", 2025, 1, 3, 21, 180_000),
            event("B", "Artist 1", "Album 1", "Rock", 2025, 2, 1, 10, 60_000),
            event("C", "Artist 2", "Album 2", "Jazz", 2025, 3, 1, 10, 120_000),
            event("D", "Artist 2", "Album 2", "Jazz", 2025, 3, 1, 11, 5_000),
        ];
        let stats = aggregate(&events, 2025);

        assert_eq!(stats.total_ms, 545_000);
        // 5s listen is below the play threshold.
        assert_eq!(stats.total_plays, 4);
        assert_eq!(stats.unique_tracks, 4);
        assert_eq!(stats.unique_artists, 2);
        assert_eq!(stats.unique_albums, 2);
        assert_eq!(stats.top_tracks[0].title, "A");
        assert_eq!(stats.top_tracks[0].plays, 2);
        assert_eq!(stats.top_artists[0].name, "Artist 1");
        assert_eq!(stats.top_artists[0].plays, 3);
        assert_eq!(stats.top_albums[0].name, "Album 1");
        assert_eq!(stats.top_genres[0].name, "Rock");
        assert_eq!(stats.genre_total_ms, 545_000);
        assert_eq!(stats.months[0], 360_000);
        assert_eq!(stats.months[2], 125_000);
        assert_eq!(stats.hours[10], 180_000);
        assert_eq!(stats.days_listened, 4);
        assert_eq!(stats.busiest_day.as_ref().unwrap().date, "2025-01-02");
        assert_eq!(stats.longest_streak, 2);
    }

    #[test]
    fn top_artists_are_ranked_by_listen_time_before_play_count() {
        let events = vec![
            event(
                "Short 1",
                "Artist 37",
                "Album",
                "Pop",
                2025,
                1,
                1,
                10,
                12 * 60_000 + 20_000,
            ),
            event(
                "Short 2",
                "Artist 37",
                "Album",
                "Pop",
                2025,
                1,
                2,
                10,
                12 * 60_000 + 20_000,
            ),
            event(
                "Short 3",
                "Artist 37",
                "Album",
                "Pop",
                2025,
                1,
                3,
                10,
                12 * 60_000 + 20_000,
            ),
            event(
                "Long",
                "Artist 39",
                "Album",
                "Pop",
                2025,
                1,
                4,
                10,
                39 * 60_000,
            ),
        ];

        let stats = aggregate(&events, 2025);

        assert_eq!(stats.top_artists[0].name, "Artist 39");
        assert_eq!(stats.top_artists[0].ms, 39 * 60_000);
        assert_eq!(stats.top_artists[1].name, "Artist 37");
        assert_eq!(stats.top_artists[1].ms, 37 * 60_000);
    }

    #[test]
    fn filters_by_year_and_reports_available_years() {
        let events = vec![
            event("A", "Artist", "Album", "Pop", 2024, 12, 31, 23, 60_000),
            event("B", "Artist", "Album", "Pop", 2025, 1, 1, 0, 60_000),
        ];
        let stats = aggregate(&events, 2025);
        assert_eq!(stats.total_ms, 60_000);
        assert_eq!(stats.available_years, vec![2025, 2024]);
        assert_eq!(stats.top_tracks.len(), 1);
        assert_eq!(stats.top_tracks[0].title, "B");
    }

    #[test]
    fn counts_artists_heard_for_the_first_time() {
        let events = vec![
            event("Old", "Veteran", "Album", "Pop", 2024, 5, 1, 12, 60_000),
            event("New", "Newcomer", "Album", "Pop", 2025, 5, 1, 12, 60_000),
            event("Again", "Veteran", "Album", "Pop", 2025, 5, 2, 12, 60_000),
        ];
        let stats = aggregate(&events, 2025);
        assert_eq!(stats.unique_artists, 2);
        assert_eq!(stats.new_artists, 1);
        assert!(stats.has_prior_history);
    }

    #[test]
    fn first_year_has_no_baseline_for_new_artists() {
        let events = vec![event("A", "Artist", "Album", "Pop", 2025, 1, 1, 12, 60_000)];
        let stats = aggregate(&events, 2025);
        assert!(!stats.has_prior_history);
        assert_eq!(stats.new_artists, 1);
    }

    #[test]
    fn splits_multi_value_genres() {
        let events = vec![event(
            "A",
            "Artist",
            "Album",
            "Rock; Indie, Shoegaze",
            2025,
            1,
            1,
            12,
            60_000,
        )];
        let stats = aggregate(&events, 2025);
        let mut names: Vec<&str> = stats
            .top_genres
            .iter()
            .map(|genre| genre.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, vec!["Indie", "Rock", "Shoegaze"]);
    }

    #[test]
    fn streak_spans_month_boundary() {
        let events = vec![
            event("A", "Artist", "Album", "Pop", 2025, 1, 30, 12, 60_000),
            event("A", "Artist", "Album", "Pop", 2025, 1, 31, 12, 60_000),
            event("A", "Artist", "Album", "Pop", 2025, 2, 1, 12, 60_000),
            event("A", "Artist", "Album", "Pop", 2025, 2, 3, 12, 60_000),
        ];
        let stats = aggregate(&events, 2025);
        assert_eq!(stats.longest_streak, 3);
    }

    #[test]
    fn empty_history_returns_zeroed_stats() {
        let stats = aggregate(&[], 2025);
        assert_eq!(stats.year, 2025);
        assert_eq!(stats.total_ms, 0);
        assert_eq!(stats.total_plays, 0);
        assert!(stats.top_tracks.is_empty());
        assert!(stats.busiest_day.is_none());
        assert!(!stats.has_prior_history);
        assert_eq!(stats.months.len(), 12);
        assert_eq!(stats.hours.len(), 24);
        assert_eq!(stats.weekdays.len(), 7);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("hush-rewind-{name}-{}-{stamp}", std::process::id()))
    }

    #[test]
    fn store_appends_loads_and_clears() {
        let dir = temp_dir("store");
        let store = RewindStore::load(dir.clone());
        store
            .record(event("A", "Artist", "Album", "Pop", 2025, 1, 2, 20, 60_000))
            .unwrap();
        // Too short to be worth recording.
        store
            .record(event(
                "Skip", "Artist", "Album", "Pop", 2025, 1, 2, 20, 5_000,
            ))
            .unwrap();

        let reloaded = RewindStore::load(dir.clone());
        let snapshot = reloaded.snapshot().unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].title, "A");

        reloaded.clear().unwrap();
        assert!(reloaded.snapshot().unwrap().is_empty());
        assert!(!dir.join(HISTORY_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_recovers_from_missing_trailing_newline() {
        let dir = temp_dir("partial");
        std::fs::create_dir_all(&dir).unwrap();
        let first = serde_json::to_string(&event(
            "A", "Artist", "Album", "Pop", 2025, 1, 2, 20, 60_000,
        ))
        .unwrap();
        // Simulate a crash after writing a complete JSON object but before
        // its trailing newline.
        std::fs::write(dir.join(HISTORY_FILE), first).unwrap();

        let store = RewindStore::load(dir.clone());
        store
            .record(event("B", "Artist", "Album", "Pop", 2025, 1, 2, 21, 60_000))
            .unwrap();

        let reloaded = RewindStore::load(dir.clone());
        let snapshot = reloaded.snapshot().unwrap();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].title, "A");
        assert_eq!(snapshot[1].title, "B");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_skips_corrupt_lines() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let good = serde_json::to_string(&event(
            "A", "Artist", "Album", "Pop", 2025, 1, 2, 20, 60_000,
        ))
        .unwrap();
        std::fs::write(
            dir.join(HISTORY_FILE),
            format!("{good}\n{{not json}}\n{good}\n"),
        )
        .unwrap();

        let store = RewindStore::load(dir.clone());
        assert_eq!(store.snapshot().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn civil_date_round_trips() {
        for (year, month, day) in [
            (1970, 1, 1),
            (2000, 2, 29),
            (2024, 12, 31),
            (2025, 1, 1),
            (2026, 7, 4),
        ] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil_from_days(days), (year, month, day));
        }
    }
}
