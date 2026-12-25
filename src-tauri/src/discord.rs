use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};

use crate::config::Settings;

#[derive(Clone, Debug, Default)]
pub struct DiscordConfig {
    pub enabled: bool,
    pub client_id: String,
    pub details: String,
    pub state: String,
    pub large_image: String,
    pub timestamps: bool,
    pub use_cover: bool,
    /// Optional public HTTPS relay endpoint (`…/cover`) used to publish a
    /// credential-free copy of the current cover art for Discord.
    pub cover_proxy: Option<String>,
    /// Optional shared bearer token sent when uploading covers to `hush-sync`.
    pub relay_token: Option<String>,
}

impl From<&Settings> for DiscordConfig {
    fn from(settings: &Settings) -> Self {
        let relay_token =
            Some(settings.session_relay_token.trim().to_string()).filter(|v| !v.is_empty());
        Self {
            enabled: settings.discord_enabled,
            client_id: settings.discord_client_id.trim().to_string(),
            details: settings.discord_details.clone(),
            state: settings.discord_state.clone(),
            large_image: settings.discord_large_image.clone(),
            timestamps: settings.discord_timestamps,
            use_cover: settings.discord_use_cover,
            cover_proxy: cover_proxy_endpoint(&settings.session_relay_url),
            relay_token,
        }
    }
}

/// Build the public cover-proxy endpoint from the Listen Together relay URL.
/// Only TLS (`wss://`) relays are usable: Discord must be able to fetch the
/// image over the public internet, and the relay must not be a local address.
fn cover_proxy_endpoint(relay: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(relay.trim()).ok()?;
    if url.scheme() != "wss" {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let bare_host = host.trim_matches(['[', ']']);
    if bare_host == "localhost" {
        return None;
    }
    if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
        if ip.is_loopback() || ip.is_unspecified() {
            return None;
        }
    }
    url.set_scheme("https").ok()?;
    let path = url.path().trim_end_matches('/');
    url.set_path(&format!("{path}/cover"));
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

#[derive(Clone, Debug, Default)]
pub struct PresenceData {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub server: String,
    pub format: String,
    pub bitrate: Option<u32>,
    pub cover_url: Option<String>,
    pub elapsed: u64,
    pub duration: u64,
}

enum DiscordCommand {
    Configure(DiscordConfig),
    SetPresence(PresenceData),
    Clear,
    CoverResolved {
        source: String,
        proxy: String,
        resolved: Option<String>,
    },
}

#[derive(Clone)]
pub struct DiscordHandle {
    tx: Sender<DiscordCommand>,
}

impl DiscordHandle {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let tx_for_thread = tx.clone();
        let _ = std::thread::Builder::new()
            .name("hush-discord".to_string())
            .spawn(move || run(rx, tx_for_thread));
        Self { tx }
    }

    pub fn configure(&self, config: DiscordConfig) {
        let _ = self.tx.send(DiscordCommand::Configure(config));
    }

    pub fn set_presence(&self, data: PresenceData) {
        let _ = self.tx.send(DiscordCommand::SetPresence(data));
    }

    pub fn clear(&self) {
        let _ = self.tx.send(DiscordCommand::Clear);
    }
}

struct ClientState {
    tx: Sender<DiscordCommand>,
    http: Option<reqwest::Client>,
    config: DiscordConfig,
    client: Option<DiscordIpcClient>,
    presence: Option<PresenceData>,
    last_attempt: Option<Instant>,
    /// Cover source URL → public relay URL.
    cover_cache: HashMap<String, Option<String>>,
    cover_in_flight: HashSet<String>,
}

fn run(rx: Receiver<DiscordCommand>, tx: Sender<DiscordCommand>) {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok();
    let mut state = ClientState {
        tx,
        http,
        config: DiscordConfig::default(),
        client: None,
        presence: None,
        last_attempt: None,
        cover_cache: HashMap::new(),
        cover_in_flight: HashSet::new(),
    };

    loop {
        // Only poll while disconnected and retrying an active presence update.
        let needs_retry =
            state.client.is_none() && state.config.enabled && state.presence.is_some();
        let next = if needs_retry {
            rx.recv_timeout(Duration::from_secs(5))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        match next {
            Ok(DiscordCommand::Configure(config)) => {
                if state.config.client_id != config.client_id {
                    if let Some(mut client) = state.client.take() {
                        let _ = client.clear_activity();
                        let _ = client.close();
                    }
                    state.last_attempt = None;
                }
                if state.config.cover_proxy != config.cover_proxy
                    || state.config.relay_token != config.relay_token
                {
                    state.cover_cache.clear();
                    state.cover_in_flight.clear();
                }
                state.config = config;
                sync(&mut state);
            }
            Ok(DiscordCommand::SetPresence(data)) => {
                state.presence = Some(data);
                sync(&mut state);
            }
            Ok(DiscordCommand::Clear) => {
                state.presence = None;
                sync(&mut state);
            }
            Ok(DiscordCommand::CoverResolved {
                source,
                proxy,
                resolved,
            }) => {
                if state.config.cover_proxy.as_deref() != Some(proxy.as_str()) {
                    continue;
                }
                state.cover_in_flight.remove(&source);
                if let Some(url) = resolved {
                    if state.cover_cache.len() >= 64 {
                        state.cover_cache.clear();
                    }
                    state.cover_cache.insert(source.clone(), Some(url));
                    let matches_current =
                        state.presence.as_ref().and_then(|p| p.cover_url.as_deref())
                            == Some(source.as_str());
                    if matches_current {
                        sync(&mut state);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Only retry connecting on timeout; when already connected,
                // resending `build_activity` with a stale `elapsed` shifts the
                // Discord progress bar backwards every 2 seconds.
                if state.client.is_none() && state.config.enabled && state.presence.is_some() {
                    sync(&mut state);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(mut client) = state.client.take() {
        let _ = client.clear_activity();
        let _ = client.close();
    }
}

fn sync(state: &mut ClientState) {
    let wants_presence = state.config.enabled && state.presence.is_some();

    if !wants_presence {
        if let Some(mut client) = state.client.take() {
            let _ = client.clear_activity();
            let _ = client.close();
        }
        return;
    }

    if !ensure_client(state) {
        return;
    }

    let Some(presence) = state.presence.clone() else {
        return;
    };
    let presence = resolve_cover(state, presence);
    let activity = build_activity(&state.config, &presence);

    let failed = match state.client.as_mut() {
        Some(client) => client.set_activity(activity).is_err(),
        None => true,
    };

    if failed {
        if let Some(mut client) = state.client.take() {
            let _ = client.close();
        }
    }
}

fn ensure_client(state: &mut ClientState) -> bool {
    if state.client.is_some() {
        return true;
    }
    if state.config.client_id.is_empty() {
        return false;
    }

    // Throttle reconnect attempts so a closed Discord client doesn't cause a
    // busy loop.
    if let Some(last) = state.last_attempt {
        if last.elapsed() < Duration::from_secs(5) {
            return false;
        }
    }
    state.last_attempt = Some(Instant::now());

    let mut client = DiscordIpcClient::new(state.config.client_id.clone());
    if client.connect().is_ok() {
        state.client = Some(client);
        true
    } else {
        false
    }
}

/// Replace a credentialed music-server cover URL with a public relay URL.
/// The relay receives only the image bytes, so Navidrome credentials never
/// appear in Discord's presence payload.
fn resolve_cover(state: &mut ClientState, mut data: PresenceData) -> PresenceData {
    if !state.config.use_cover {
        return data;
    }
    let Some(source) = data.cover_url.clone() else {
        return data;
    };
    if is_safe_public_cover_url(&source) {
        return data;
    }
    if let Some(cached) = state.cover_cache.get(&source) {
        data.cover_url = cached.clone();
        return data;
    }

    let Some(proxy) = state.config.cover_proxy.clone() else {
        data.cover_url = None;
        return data;
    };

    if let Some(http) = state.http.clone() {
        if state.cover_in_flight.insert(source.clone()) {
            let tx = state.tx.clone();
            let relay_token = state.config.relay_token.clone();
            tauri::async_runtime::spawn(async move {
                let resolved =
                    match publish_cover(&http, &source, &proxy, relay_token.as_deref()).await {
                        Ok(url) => Some(url),
                        Err(err) => {
                            log::warn!("discord cover proxy failed: {err}");
                            None
                        }
                    };
                let _ = tx.send(DiscordCommand::CoverResolved {
                    source,
                    proxy,
                    resolved,
                });
            });
        }
    }
    data.cover_url = None;
    data
}

async fn publish_cover(
    client: &reqwest::Client,
    source: &str,
    proxy: &str,
    relay_token: Option<&str>,
) -> Result<String, String> {
    let response = client
        .get(source)
        .send()
        .await
        .map_err(|err| err.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("cover fetch failed: {}", response.status()));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_string();
    let bytes = response.bytes().await.map_err(|err| err.to_string())?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("cover has an unsupported size".to_string());
    }

    let mut upload_req = client
        .post(proxy)
        .header(reqwest::header::CONTENT_TYPE, content_type)
        .body(bytes);
    if let Some(token) = relay_token.map(str::trim).filter(|t| !t.is_empty()) {
        let path = reqwest::Url::parse(proxy)
            .map(|parsed| parsed.path().to_string())
            .unwrap_or_else(|_| "/cover".to_string());
        let ts = hush_session_protocol::unix_timestamp_secs();
        let sig = hush_session_protocol::sign_request(token, ts, "POST", &path);
        upload_req = upload_req
            .header(hush_session_protocol::AUTH_TIMESTAMP_HEADER, ts.to_string())
            .header(hush_session_protocol::AUTH_SIGNATURE_HEADER, sig);
    }
    let upload = upload_req.send().await.map_err(|err| err.to_string())?;
    if !upload.status().is_success() {
        return Err(format!("cover upload failed: {}", upload.status()));
    }
    let payload: serde_json::Value = upload.json().await.map_err(|err| err.to_string())?;
    let token = payload
        .get("token")
        .and_then(|value| value.as_str())
        .filter(|t| {
            t.len() == 32
                && t.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(|| "relay did not return a valid cover token".to_string())?;
    Ok(format!("{}/{}", proxy.trim_end_matches('/'), token))
}

fn build_activity(config: &DiscordConfig, data: &PresenceData) -> activity::Activity<'static> {
    let details = render(&config.details, data);
    let state = render(&config.state, data);

    let mut activity = activity::Activity::new().activity_type(activity::ActivityType::Listening);

    if !details.trim().is_empty() {
        activity = activity.details(details);
    }
    if !state.trim().is_empty() {
        activity = activity.state(state);
    }

    // Prefer the live cover URL (public, unauthenticated HTTPS only) when
    // enabled; otherwise fall back to the configured static asset key.
    // Never forward URLs containing credentials (e.g. Subsonic `u`/`p`/`t`/`s`
    // query parameters or URL userinfo) to Discord Rich Presence.
    let cover = if config.use_cover {
        data.cover_url
            .as_deref()
            .filter(|url| is_safe_public_cover_url(url))
            .map(|url| url.to_string())
    } else {
        None
    };
    let large_image = cover.unwrap_or_else(|| config.large_image.clone());

    if !large_image.trim().is_empty() {
        let large_text = if data.album.trim().is_empty() {
            if data.title.trim().is_empty() {
                "hush".to_string()
            } else {
                data.title.clone()
            }
        } else {
            data.album.clone()
        };
        let large_text: String = large_text.chars().take(128).collect();
        activity = activity.assets(
            activity::Assets::new()
                .large_image(large_image)
                .large_text(large_text),
        );
    }

    // A start *and* end timestamp makes Discord render a progress timeline.
    if config.timestamps && data.duration > 0 {
        let now = unix_now();
        let elapsed = data.elapsed.min(data.duration) as i64;
        let start = now - elapsed;
        let end = start + data.duration as i64;
        activity = activity.timestamps(activity::Timestamps::new().start(start).end(end));
    }

    activity
}

fn render(template: &str, data: &PresenceData) -> String {
    let bitrate = data
        .bitrate
        .map(|rate| format!("{rate} kbps"))
        .unwrap_or_default();

    let replacements = [
        ("{app}", "hush".to_string()),
        ("{title}", data.title.clone()),
        ("{artist}", data.artist.clone()),
        ("{albumArtist}", data.album_artist.clone()),
        ("{albumartist}", data.album_artist.clone()),
        ("{album}", data.album.clone()),
        ("{server}", data.server.clone()),
        ("{format}", data.format.clone()),
        ("{bitrate}", bitrate),
        ("{elapsed}", format_time(data.elapsed)),
        ("{duration}", format_time(data.duration)),
    ];

    let mut output = template.to_string();
    for (token, value) in replacements {
        output = output.replace(token, &value);
    }

    // Discord caps details/state at 128 characters.
    output.chars().take(128).collect()
}

fn format_time(total_seconds: u64) -> String {
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Returns `true` only if `raw` is an `https://` URL that carries no embedded
/// credentials (no userinfo and no auth query parameters such as Subsonic's
/// `u`, `p`, `t`, `s`). Discord Rich Presence exposes `large_image` publicly,
/// so authenticated server URLs must never be sent.
fn is_safe_public_cover_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    for (key, _) in parsed.query_pairs() {
        let lower = key.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "u" | "p"
                | "t"
                | "s"
                | "user"
                | "username"
                | "pass"
                | "password"
                | "token"
                | "salt"
                | "auth"
                | "apikey"
                | "api_key"
                | "access_token"
        ) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{cover_proxy_endpoint, is_safe_public_cover_url};

    #[test]
    fn rejects_subsonic_credentialed_cover_urls() {
        assert!(!is_safe_public_cover_url(
            "https://music.example.com/rest/getCoverArt?id=al-1&u=alice&t=deadbeef&s=abc123&v=1.16.1&c=hush&f=json"
        ));
        assert!(!is_safe_public_cover_url(
            "https://music.example.com/rest/getCoverArt?id=al-1&u=alice&p=secret"
        ));
        assert!(!is_safe_public_cover_url(
            "https://alice:secret@music.example.com/cover.jpg"
        ));
        assert!(!is_safe_public_cover_url(
            "http://cdn.example.com/cover.jpg"
        ));
    }

    #[test]
    fn allows_public_https_cover_urls() {
        assert!(is_safe_public_cover_url(
            "https://cdn.example.com/covers/album-123.jpg?size=500"
        ));
    }

    #[test]
    fn builds_cover_proxy_only_for_public_tls_relays() {
        assert_eq!(
            cover_proxy_endpoint("wss://sync.example.com").as_deref(),
            Some("https://sync.example.com/cover")
        );
        assert_eq!(
            cover_proxy_endpoint("wss://sync.example.com/relay/").as_deref(),
            Some("https://sync.example.com/relay/cover")
        );
        assert!(cover_proxy_endpoint("ws://sync.example.com").is_none());
        assert!(cover_proxy_endpoint("wss://127.0.0.1:8787").is_none());
        assert!(cover_proxy_endpoint("wss://localhost:8787").is_none());
    }
}
