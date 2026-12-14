use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Lenient numeric deserializers: different Subsonic-compatible servers emit
/// numbers as either JSON numbers or strings.
fn json_to_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)),
        Value::String(s) => s
            .trim()
            .parse::<u64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.max(0.0) as u64)),
        _ => None,
    }
}

fn json_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn opt_u32<'de, D>(deserializer: D) -> std::result::Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(v.as_ref().and_then(json_to_u64).map(|n| n as u32))
}

pub fn opt_u64<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(v.as_ref().and_then(json_to_u64))
}

pub fn opt_f64<'de, D>(deserializer: D) -> std::result::Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(v.as_ref().and_then(json_to_f64))
}

/// Lenient string-ish deserializer. Some servers emit explicit flags as
/// booleans or numbers instead of the OpenSubsonic "explicit"/"clean" string.
pub fn opt_string_lossy<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(v.and_then(|value| match value {
        Value::String(s) => Some(s),
        Value::Bool(true) => Some("explicit".to_string()),
        Value::Bool(false) => Some("clean".to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplayGainTags {
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub track_gain: Option<f64>,
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub album_gain: Option<f64>,
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub track_peak: Option<f64>,
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub album_peak: Option<f64>,
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub base_gain: Option<f64>,
    #[serde(
        default,
        deserialize_with = "opt_f64",
        skip_serializing_if = "Option::is_none"
    )]
    pub fallback_gain: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContributorArtist {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Contributor {
    #[serde(default)]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_role: Option<String>,
    #[serde(default)]
    pub artist: ContributorArtist,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordLabel {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GenreRef {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ItemDate {
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub year: Option<u32>,
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub month: Option<u32>,
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub day: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscTitle {
    #[serde(default)]
    pub disc: u32,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub duration: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub track: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub disc_number: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub year: Option<u32>,
    #[serde(default)]
    pub genre: Option<String>,
    /// OpenSubsonic multi-genre list (`[{ "name": "Hip-Hop" }, ...]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<GenreRef>,
    #[serde(default)]
    pub suffix: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub bit_rate: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub bit_depth: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub sampling_rate: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub channel_count: Option<u32>,
    #[serde(default, deserialize_with = "opt_u64")]
    pub size: Option<u64>,
    #[serde(default)]
    pub starred: Option<String>,
    /// OpenSubsonic user rating: 1-5 stars (absent when unrated).
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_rating: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub play_count: Option<u32>,
    /// OpenSubsonic/Navidrome explicit content status: "explicit", "clean" or "".
    #[serde(default, deserialize_with = "opt_string_lossy")]
    pub explicit_status: Option<String>,
    /// OpenSubsonic ReplayGain tags (track/album gain & peak).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_gain: Option<ReplayGainTags>,
    /// OpenSubsonic contributor credits (producer, mastering, mixer, engineer, etc.).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributors: Vec<Contributor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_composer: Option<String>,
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub bpm: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_brainz_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isrc: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Frontend-assigned identity for one occurrence in the play queue. It is
    /// omitted for normal server payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub song_count: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub duration: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub year: Option<u32>,
    #[serde(default)]
    pub genre: Option<String>,
    /// OpenSubsonic multi-genre list (`[{ "name": "Hip-Hop" }, ...]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<GenreRef>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub starred: Option<String>,
    /// OpenSubsonic user rating: 1-5 stars (absent when unrated).
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_rating: Option<u32>,
    /// OpenSubsonic/Navidrome explicit content status for the album.
    #[serde(default, deserialize_with = "opt_string_lossy")]
    pub explicit_status: Option<String>,
    /// Release edition / remaster label (e.g. "2011 Remaster", "Deluxe Edition").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub release_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_labels: Vec<RecordLabel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_brainz_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<ItemDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_release_date: Option<ItemDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_compilation: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disc_titles: Vec<DiscTitle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moods: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Genre {
    #[serde(default)]
    pub value: String,
    #[serde(default, deserialize_with = "opt_u32")]
    pub song_count: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub album_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "opt_u32")]
    pub album_count: Option<u32>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub artist_image_url: Option<String>,
    #[serde(default)]
    pub starred: Option<String>,
    /// OpenSubsonic user rating: 1-5 stars (absent when unrated).
    #[serde(
        default,
        deserialize_with = "opt_u32",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_rating: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDetail {
    pub album: Album,
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistDetail {
    pub artist: Artist,
    pub albums: Vec<Album>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub song_count: Option<u32>,
    #[serde(default, deserialize_with = "opt_u32")]
    pub duration: Option<u32>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub changed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    #[serde(default)]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub albums: Vec<Album>,
    #[serde(default)]
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LyricsSource {
    #[default]
    None,
    Local,
    LyricsPlus,
    LrcRed,
    Lrclib,
    Server,
}

/// Which provider `get_lyrics` should consult.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LyricsProvider {
    /// Word-synced LyricsPlus / lrc.red, then synced Server, then LRCLIB.
    #[default]
    Auto,
    Local,
    LyricsPlus,
    LrcRed,
    Server,
    Lrclib,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    #[serde(default)]
    pub plain: Option<String>,
    #[serde(default)]
    pub synced: Option<Vec<LyricLine>>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    /// Where the lyrics came from: hush's editable layer or a provider.
    #[serde(default)]
    pub source: LyricsSource,
    /// Optional attribution URL linking back to the lyrics source (e.g. lrc.red).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// Optional songwriter credits supplied by providers like LyricsPlus or lrc.red.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_writers: Option<Vec<String>>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LyricSyllable {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_background: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// Line start time in milliseconds.
    pub start_ms: u64,
    /// Optional line end time in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    pub text: String,
    /// Optional word/syllable-level timing segments for lead vocals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syllables: Option<Vec<LyricSyllable>>,
    /// Optional background vocal / adlib syllables associated with this line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Vec<LyricSyllable>>,
    /// Secondary speaker alignment (rendered right-aligned in duet layouts).
    #[serde(default, skip_serializing_if = "is_false")]
    pub opposite_aligned: bool,
    /// True when the entire line is a standalone background/adlib vocal.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_background: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_opensubsonic_song_mastering_metadata() {
        let json = r#"{
            "id": "s1",
            "title": "Time",
            "artist": "Pink Floyd",
            "bitDepth": 24,
            "samplingRate": 96000,
            "channelCount": 2,
            "bpm": "120",
            "musicBrainzId": "abc-123",
            "isrc": ["GBAYE0300001"],
            "replayGain": {
                "trackGain": -7.42,
                "albumGain": -8.10,
                "trackPeak": "0.9885",
                "albumPeak": 1.0
            },
            "contributors": [
                {
                    "role": "producer",
                    "artist": { "id": "ar1", "name": "Pink Floyd" }
                },
                {
                    "role": "engineer",
                    "subRole": "mastering",
                    "artist": { "name": "Doug Sax" }
                }
            ]
        }"#;

        let song: Song = serde_json::from_str(json).expect("song");
        assert_eq!(song.bit_depth, Some(24));
        assert_eq!(song.sampling_rate, Some(96000));
        assert_eq!(song.channel_count, Some(2));
        assert_eq!(song.bpm, Some(120));
        assert_eq!(song.music_brainz_id.as_deref(), Some("abc-123"));
        assert_eq!(song.isrc, vec!["GBAYE0300001"]);

        let rg = song.replay_gain.expect("replayGain");
        assert_eq!(rg.track_gain, Some(-7.42));
        assert_eq!(rg.album_gain, Some(-8.10));
        assert_eq!(rg.track_peak, Some(0.9885));
        assert_eq!(rg.album_peak, Some(1.0));

        assert_eq!(song.contributors.len(), 2);
        assert_eq!(song.contributors[1].sub_role.as_deref(), Some("mastering"));
        assert_eq!(song.contributors[1].artist.name, "Doug Sax");
    }

    #[test]
    fn deserializes_opensubsonic_album_release_metadata() {
        let json = r#"{
            "id": "al1",
            "name": "The Dark Side of the Moon",
            "version": "2011 Remaster",
            "releaseTypes": ["album", "remaster"],
            "recordLabels": [{ "name": "Harvest" }, { "name": "EMI" }],
            "catalogNumber": "SHVL 804",
            "musicBrainzId": "mb-album-1",
            "releaseDate": { "year": 2011, "month": 9, "day": 26 },
            "originalReleaseDate": { "year": 1973, "month": 3, "day": 1 },
            "discTitles": [{ "disc": 1, "title": "Original Album" }]
        }"#;

        let album: Album = serde_json::from_str(json).expect("album");
        assert_eq!(album.version.as_deref(), Some("2011 Remaster"));
        assert_eq!(album.release_types, vec!["album", "remaster"]);
        assert_eq!(album.record_labels.len(), 2);
        assert_eq!(album.catalog_number.as_deref(), Some("SHVL 804"));
        assert_eq!(album.original_release_date.unwrap().year, Some(1973));
        assert_eq!(album.disc_titles[0].title, "Original Album");
    }
}
