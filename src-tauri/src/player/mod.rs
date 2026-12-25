pub mod engine;
pub mod spectrogram;
pub mod waveform;

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use self::waveform::WaveformHandle;
use crate::config::{EqConfig, ReplayGainMode, TransitionMode};
use crate::discord::DiscordHandle;
use crate::mpris::MprisHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// Metadata for the currently loaded track. The frontend supplies most fields;
/// Rust enriches it with a resolved cover URL and server display name.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    /// Internal authenticated Subsonic cover URL used by Discord cover proxy.
    /// Never serialized to the WebView or external IPC.
    #[serde(skip)]
    pub cover_source_url: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub bit_rate: Option<u32>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub sampling_rate: Option<u32>,
    #[serde(default)]
    pub channel_count: Option<u32>,
    /// OpenSubsonic/Navidrome explicit content status ("explicit" | "clean" | "").
    #[serde(default)]
    pub explicit_status: Option<String>,
    /// Optional ISRC identifiers for lyrics/metadata matching (e.g. lrc.red).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isrc: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    pub status: PlaybackStatus,
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub muted: bool,
    pub replaygain: ReplayGainMode,
    pub buffering: bool,
    pub track: Option<TrackInfo>,
}

pub use engine::list_audio_devices;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub enum Command {
    Load {
        url: String,
        track: TrackInfo,
        start_position: f64,
        play: bool,
    },
    Play,
    Pause,
    Stop,
    Seek(f64),
    SeekBy(f64),
    SetRate(f64),
    SetVolume(f64),
    SetMute(bool),
    SetReplayGain(ReplayGainMode),
    SetReplayGainAutoAlbum(bool),
    SetPreamp(f64),
    SetEq(EqConfig),
    SetAudioDevice(Option<String>),
    Preload {
        url: String,
        track: TrackInfo,
    },
    ClearPreload,
    SetLevelsEnabled(bool),
    SetSpectrumEnabled(bool),
    SetUiVisible(bool),
    SetTransition(TransitionMode, f64),
    FadeOut {
        seconds: f64,
        pause_after: bool,
    },
    /// Ask the engine for the pipeline's exact position (used for lyric tap-sync).
    QueryPosition(Sender<f64>),
}

#[derive(Clone)]
pub struct PlayerHandle {
    tx: Sender<Command>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
}

impl PlayerHandle {
    pub fn sender(&self) -> Sender<Command> {
        self.tx.clone()
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Exact playback position in seconds, queried from the GStreamer pipeline.
    /// Falls back to the periodically-updated snapshot if the engine is busy.
    pub fn position_now(&self) -> f64 {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Command::QueryPosition(tx)).is_err() {
            return self.snapshot().position;
        }
        rx.recv_timeout(std::time::Duration::from_millis(250))
            .unwrap_or_else(|_| self.snapshot().position)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        app: tauri::AppHandle,
        discord: DiscordHandle,
        mpris: MprisHandle,
        waveforms: WaveformHandle,
        volume: f64,
        muted: bool,
        replaygain: ReplayGainMode,
        preamp: f64,
        transition_mode: TransitionMode,
        fade_seconds: f64,
        spectrum_boost: f64,
        audio_device: Option<String>,
        eq: EqConfig,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(PlayerSnapshot {
            volume: volume.clamp(0.0, 1.0),
            muted,
            replaygain,
            ..Default::default()
        }));
        let snapshot_for_thread = snapshot.clone();

        let _ = std::thread::Builder::new()
            .name("hush-gstreamer".to_string())
            .spawn(move || {
                engine::run(
                    app,
                    rx,
                    snapshot_for_thread,
                    discord,
                    mpris,
                    waveforms,
                    volume,
                    muted,
                    replaygain,
                    preamp,
                    transition_mode,
                    fade_seconds,
                    spectrum_boost,
                    audio_device,
                    eq,
                );
            });

        Self { tx, snapshot }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, PlayerHandle, PlayerSnapshot, TrackInfo};
    use crate::config::Settings;
    use crate::server::subsonic::SubsonicClient;
    use crate::server::MusicServer;
    use std::sync::{mpsc, Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

    /// The player bar links to the album/artist pages, so the IDs must survive
    /// the frontend → Rust → `hush://track` round trip.
    #[test]
    fn track_info_keeps_album_and_artist_ids() {
        let json = r#"{
            "id": "track",
            "title": "Song",
            "artist": "Artist",
            "artistId": "artist-1",
            "album": "Album",
            "albumId": "album-1"
        }"#;
        let track: TrackInfo = serde_json::from_str(json).expect("track");
        assert_eq!(track.artist_id.as_deref(), Some("artist-1"));
        assert_eq!(track.album_id.as_deref(), Some("album-1"));

        let encoded = serde_json::to_string(&track).expect("serialize");
        assert!(encoded.contains("\"artistId\":\"artist-1\""));
        assert!(encoded.contains("\"albumId\":\"album-1\""));
    }

    #[test]
    fn track_info_ids_default_to_none() {
        let track: TrackInfo =
            serde_json::from_str(r#"{"id":"track","title":"Song"}"#).expect("track");
        assert!(track.album_id.is_none());
        assert!(track.artist_id.is_none());
    }

    #[tokio::test]
    async fn subsonic_artist_search_sends_paging_parameters() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let address = listener.local_addr().expect("mock server address");
        let response_body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","searchResult3":{"artist":[{"id":"artist-2","name":"Radiohead"}],"album":[],"song":[]}}}"#;
        let response_body = response_body.to_string();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept request");
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.expect("read request");
                assert_ne!(read, 0, "client closed before sending request headers");
                request.extend_from_slice(&buffer[..read]);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            String::from_utf8(request).expect("HTTP request is UTF-8")
        });

        let settings = Settings {
            server_url: format!("http://{address}/music"),
            username: "test".into(),
            token: "token".into(),
            salt: "salt".into(),
            ..Settings::default()
        };
        let client = SubsonicClient::new(&settings, reqwest::Client::new()).expect("client");
        let artists = client
            .artists_page("radiohead", 100, 100)
            .await
            .expect("artist page");
        let request = server.await.expect("mock server task");
        let request_target = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .expect("request target");
        let request_url = Url::parse(&format!("http://mock{request_target}")).expect("request URL");
        let query: std::collections::HashMap<_, _> =
            request_url.query_pairs().into_owned().collect();

        assert_eq!(request_url.path(), "/music/rest/search3");
        assert_eq!(query.get("query").map(String::as_str), Some("radiohead"));
        assert_eq!(query.get("artistCount").map(String::as_str), Some("100"));
        assert_eq!(query.get("artistOffset").map(String::as_str), Some("100"));
        assert_eq!(query.get("albumCount").map(String::as_str), Some("0"));
        assert_eq!(query.get("songCount").map(String::as_str), Some("0"));
        assert_eq!(
            artists.first().map(|artist| artist.name.as_str()),
            Some("Radiohead")
        );
    }

    #[tokio::test]
    async fn subsonic_song_flows_to_authenticated_player_load() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let address = listener.local_addr().expect("mock server address");
        let response_body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","song":{"id":"track/42","title":"Signal","artist":"Demo Artist","artistId":"artist/1","album":"First Album","albumId":"album/2","coverArt":"cover/3","duration":183,"suffix":"flac","bitRate":1411,"bitDepth":16,"samplingRate":44100,"channelCount":2}}}"#;
        let response_body = response_body.to_string();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept request");
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.expect("read request");
                assert_ne!(read, 0, "client closed before sending request headers");
                request.extend_from_slice(&buffer[..read]);
            }

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            String::from_utf8(request).expect("HTTP request is UTF-8")
        });

        let settings = Settings {
            server_url: format!("http://{address}/music"),
            username: "test user".into(),
            token: "token-hash".into(),
            salt: "test salt".into(),
            server_name: "Test library".into(),
            ..Settings::default()
        };
        let http = reqwest::Client::new();
        let server_client = SubsonicClient::new(&settings, http.clone()).expect("client config");
        let song = server_client.song("track/42").await.expect("get song");
        let request = server.await.expect("mock server task");
        let request_target = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .expect("request target");
        let request_url = Url::parse(&format!("http://mock{request_target}")).expect("request URL");

        assert_eq!(request_url.path(), "/music/rest/getSong");
        let query: std::collections::HashMap<_, _> =
            request_url.query_pairs().into_owned().collect();
        assert_eq!(query.get("u").map(String::as_str), Some("test user"));
        assert_eq!(query.get("t").map(String::as_str), Some("token-hash"));
        assert_eq!(query.get("s").map(String::as_str), Some("test salt"));
        assert_eq!(query.get("id").map(String::as_str), Some("track/42"));
        assert_eq!(song.title, "Signal");
        assert_eq!(song.artist_id.as_deref(), Some("artist/1"));

        let track = TrackInfo {
            id: song.id,
            title: song.title,
            artist: song.artist,
            artist_id: song.artist_id,
            album: song.album,
            album_id: song.album_id,
            cover_art: song.cover_art,
            duration: song.duration,
            format: song.suffix,
            bit_rate: song.bit_rate,
            bit_depth: song.bit_depth,
            sampling_rate: song.sampling_rate,
            channel_count: song.channel_count,
            ..TrackInfo::default()
        };
        let (tx, rx) = mpsc::channel();
        let player = PlayerHandle {
            tx,
            snapshot: Arc::new(Mutex::new(PlayerSnapshot::default())),
        };
        crate::playback::load_track(&player, &settings, &http, track, 0.0, None)
            .expect("enqueue playback load");

        let Command::Load {
            url,
            track,
            start_position,
            play,
        } = rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("load command")
        else {
            panic!("expected player load command");
        };
        let stream_url = Url::parse(&url).expect("stream URL");
        let stream_query: std::collections::HashMap<_, _> =
            stream_url.query_pairs().into_owned().collect();
        assert_eq!(stream_url.path(), "/music/rest/stream");
        assert_eq!(stream_query.get("id").map(String::as_str), Some("track/42"));
        assert_eq!(
            stream_query.get("t").map(String::as_str),
            Some("token-hash")
        );
        assert_eq!(track.title, "Signal");
        assert_eq!(track.server.as_deref(), Some("Test library"));
        assert!(track.cover_url.as_deref().is_some_and(|url| {
            url.contains("/cover/600/636f7665722f33")
                && (url.starts_with("hushimg://") || url.starts_with("http://hushimg.localhost/"))
        }));
        assert_eq!(start_position, 0.0);
        assert!(play);
    }
}
