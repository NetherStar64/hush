use super::*;

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn player_load(
    state: State<'_, AppState>,
    track: TrackInfo,
    start_position: Option<f64>,
) -> Result<()> {
    let settings = state.config.get();
    let local_url = state.offline.local_url(&track.id);
    crate::playback::load_track(
        &state.player,
        &settings,
        &state.http,
        track,
        start_position.unwrap_or(0.0),
        local_url,
    )
}

#[tauri::command]
pub fn player_play(state: State<'_, AppState>) {
    state.session.set_local_paused(false);
    state.player.send(Command::Play);
}

#[tauri::command]
pub fn player_pause(state: State<'_, AppState>) {
    state.session.set_local_paused(true);
    state.player.send(Command::Pause);
}

#[tauri::command]
pub fn player_stop(state: State<'_, AppState>) {
    state.player.send(Command::Stop);
}

#[tauri::command]
pub fn player_seek(state: State<'_, AppState>, position: f64) {
    state.player.send(Command::Seek(position));
}

#[tauri::command]
pub fn player_set_rate(state: State<'_, AppState>, rate: f64) {
    state.player.send(Command::SetRate(rate));
}

#[tauri::command]
pub fn player_set_volume(state: State<'_, AppState>, volume: f64) {
    state.player.send(Command::SetVolume(volume));
}

#[tauri::command]
pub fn player_set_mute(state: State<'_, AppState>, muted: bool) {
    state.player.send(Command::SetMute(muted));
}

#[tauri::command]
pub fn player_preload(state: State<'_, AppState>, track: TrackInfo) -> Result<()> {
    let settings = state.config.get();
    let local_url = state.offline.local_url(&track.id);
    crate::playback::preload_track(&state.player, &settings, &state.http, track, local_url)
}

#[tauri::command]
pub fn player_clear_preload(state: State<'_, AppState>) {
    state.player.send(Command::ClearPreload);
}

#[tauri::command]
pub fn player_set_levels_enabled(state: State<'_, AppState>, enabled: bool) {
    state.player.send(Command::SetLevelsEnabled(enabled));
}

#[tauri::command]
pub fn player_set_spectrum_enabled(state: State<'_, AppState>, enabled: bool) {
    state.player.send(Command::SetSpectrumEnabled(enabled));
}

fn any_window_visible(app: &AppHandle) -> bool {
    for label in ["main", "mini"] {
        if let Some(win) = app.get_webview_window(label) {
            let visible = win.is_visible().unwrap_or(false);
            let minimized = win.is_minimized().unwrap_or(false);
            if visible && !minimized {
                return true;
            }
        }
    }
    false
}

#[tauri::command]
pub fn player_set_ui_visible(app: AppHandle, state: State<'_, AppState>, visible: bool) {
    let effective = visible || any_window_visible(&app);
    state.player.send(Command::SetUiVisible(effective));
}

#[tauri::command]
pub fn player_set_transition(
    state: State<'_, AppState>,
    mode: crate::config::TransitionMode,
    seconds: f64,
) {
    state.player.send(Command::SetTransition(mode, seconds));
}

#[tauri::command]
pub fn player_fade_out(state: State<'_, AppState>, seconds: f64, pause_after: bool) {
    state.player.send(Command::FadeOut {
        seconds,
        pause_after,
    });
}

#[tauri::command]
pub async fn player_set_replaygain(
    state: State<'_, AppState>,
    mode: crate::config::ReplayGainMode,
) -> Result<()> {
    state.player.send(Command::SetReplayGain(mode));
    let config = state.config.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let mut settings = config.get();
        settings.replaygain = mode;
        let _ = config.set(settings);
    })
    .await;
    Ok(())
}

#[tauri::command]
pub fn player_set_eq(state: State<'_, AppState>, eq: crate::config::EqConfig) {
    state.player.send(Command::SetEq(eq));
}

#[tauri::command]
pub fn player_set_replaygain_auto_album(state: State<'_, AppState>, album: bool) {
    state.player.send(Command::SetReplayGainAutoAlbum(album));
}

#[tauri::command]
pub fn get_player_state(state: State<'_, AppState>) -> PlayerSnapshot {
    state.player.snapshot()
}

#[tauri::command]
pub fn get_current_track(state: State<'_, AppState>) -> Option<TrackInfo> {
    state.player.snapshot().track
}

#[tauri::command]
pub fn get_waveform(
    state: State<'_, AppState>,
    id: String,
) -> Option<crate::player::waveform::WaveformData> {
    state.waveforms.get(&id)
}

/// Analyse a track on demand (used by views that are not playing it, such as
/// the lyrics editor). Progress and the final result arrive on `hush://waveform`.
#[tauri::command]
pub fn ensure_waveform(
    state: State<'_, AppState>,
    id: String,
    duration: f64,
) -> Option<crate::player::waveform::WaveformData> {
    if id.is_empty() {
        return None;
    }
    let url = state.offline.local_url(&id).or_else(|| {
        build_server(&state)
            .ok()
            .map(|client| client.stream_url(&id))
    })?;
    if url.is_empty() {
        return None;
    }
    state.waveforms.ensure(id, url, duration.max(0.0))
}
