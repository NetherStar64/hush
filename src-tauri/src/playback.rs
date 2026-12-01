use crate::config::Settings;
use crate::error::{HushError, Result};
use crate::player::{Command, PlayerHandle, TrackInfo};
use crate::server;

/// Build a credential-free `hushimg://` URL for a Subsonic cover art id.
/// The custom URI scheme handler in `lib.rs` fetches the image in Rust using
/// the configured credentials so secrets never reach the WebView.
pub fn cover_proxy_url(cover_id: &str, size: u32) -> String {
    let mut encoded = String::with_capacity(cover_id.len() * 2);
    for byte in cover_id.as_bytes() {
        encoded.push_str(&format!("{byte:02x}"));
    }
    if cfg!(windows) {
        format!("http://hushimg.localhost/cover/{size}/{encoded}")
    } else {
        format!("hushimg://localhost/cover/{size}/{encoded}")
    }
}

/// Decode a hex-encoded cover art id produced by `cover_proxy_url`.
pub fn decode_cover_id(hex: &str) -> Option<String> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || hex.len() > 1024 {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for chunk in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(chunk).ok()?;
        bytes.push(u8::from_str_radix(s, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

/// Resolve a track to an authenticated stream URL and hand it to the player.
/// Shared by the `player_load` command, the preload path and the Listen
/// Together guest path.
pub fn load_track(
    player: &PlayerHandle,
    settings: &Settings,
    http: &reqwest::Client,
    track: TrackInfo,
    start_position: f64,
    local_url: Option<String>,
) -> Result<()> {
    load_track_with_play(
        player,
        settings,
        http,
        track,
        start_position,
        true,
        local_url,
    )
}

pub fn load_track_with_play(
    player: &PlayerHandle,
    settings: &Settings,
    http: &reqwest::Client,
    mut track: TrackInfo,
    start_position: f64,
    play: bool,
    local_url: Option<String>,
) -> Result<()> {
    let client = server::build(settings, http.clone()).ok();
    let url = match local_url {
        Some(url) => url,
        None => client
            .as_ref()
            .map(|client| client.stream_url(&track.id))
            .ok_or(HushError::NotConfigured)?,
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not build a stream URL for this track.".into(),
        ));
    }

    if let Some(client) = client.as_ref() {
        if let Some(cover) = track.cover_art.clone() {
            track.cover_url = Some(cover_proxy_url(&cover, 600));
            track.cover_source_url = Some(client.cover_url(&cover, 600));
        }
        track.server = Some(settings.display_server_name());
    }

    player.send(Command::Load {
        url,
        track,
        start_position,
        play,
    });
    Ok(())
}

/// Resolve the next track and hand it to the player for a gapless/fade switch.
/// Unlike `load_track`, this never starts playback; failures are silent because
/// preloading is best-effort.
pub fn preload_track(
    player: &PlayerHandle,
    settings: &Settings,
    http: &reqwest::Client,
    mut track: TrackInfo,
    local_url: Option<String>,
) -> Result<()> {
    let client = server::build(settings, http.clone()).ok();
    let url = match local_url {
        Some(url) => url,
        None => match client.as_ref() {
            Some(client) => client.stream_url(&track.id),
            None => return Ok(()),
        },
    };
    if url.is_empty() {
        return Ok(());
    }

    if let Some(client) = client.as_ref() {
        if let Some(cover) = track.cover_art.clone() {
            track.cover_url = Some(cover_proxy_url(&cover, 600));
            track.cover_source_url = Some(client.cover_url(&cover, 600));
        }
        track.server = Some(settings.display_server_name());
    }

    player.send(Command::Preload { url, track });
    Ok(())
}
