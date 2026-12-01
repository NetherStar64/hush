use crate::config::Settings;
use crate::error::{HushError, Result};
use crate::player::{Command, PlayerHandle, TrackInfo};
use crate::server;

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
            track.cover_url = Some(client.cover_url(&cover, 600));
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
            track.cover_url = Some(client.cover_url(&cover, 600));
        }
        track.server = Some(settings.display_server_name());
    }

    player.send(Command::Preload { url, track });
    Ok(())
}
