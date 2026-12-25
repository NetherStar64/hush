use super::*;

// ---------------------------------------------------------------------------
// Resumable player session
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_player_session(
    state: State<'_, AppState>,
) -> Option<crate::session_state::PersistedPlayerState> {
    state.session_store.get()
}

#[tauri::command]
pub async fn save_player_session(
    state: State<'_, AppState>,
    session: crate::session_state::PersistedPlayerState,
) -> Result<()> {
    let store = state.session_store.clone();
    tauri::async_runtime::spawn_blocking(move || store.set(session))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn clear_player_session(state: State<'_, AppState>) -> Result<()> {
    let store = state.session_store.clone();
    tauri::async_runtime::spawn_blocking(move || store.clear())
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

// ---------------------------------------------------------------------------
// Listen together
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn session_create(state: State<'_, AppState>, is_private: Option<bool>) {
    state.session.create(is_private.unwrap_or(false));
}

#[tauri::command]
pub fn session_join(state: State<'_, AppState>, code: String) {
    state.session.join(code);
}

#[tauri::command]
pub fn session_join_user(state: State<'_, AppState>, target_id: String) {
    state.session.join_user(target_id);
}

#[tauri::command]
pub fn session_leave(state: State<'_, AppState>) {
    state.session.leave();
}

#[tauri::command]
pub fn session_get_state(state: State<'_, AppState>) -> crate::session::SessionSnapshot {
    state.session.snapshot()
}

#[tauri::command]
pub fn session_queue_add(
    state: State<'_, AppState>,
    track: hush_session_protocol::SessionTrack,
    play_next: Option<bool>,
) {
    state.session.queue_add(track, play_next.unwrap_or(false));
}

#[tauri::command]
pub fn session_set_guest_queue(state: State<'_, AppState>, enabled: bool) {
    state.session.set_guest_queue(enabled);
}

#[tauri::command]
pub fn session_set_reactions_enabled(state: State<'_, AppState>, enabled: bool) {
    state.session.set_reactions_enabled(enabled);
}

#[tauri::command]
pub fn session_set_private(state: State<'_, AppState>, is_private: bool) {
    state.session.set_private(is_private);
}

#[tauri::command]
pub fn session_kick(state: State<'_, AppState>, id: String) {
    state.session.kick(id);
}

#[tauri::command]
pub async fn session_list_rooms(
    state: State<'_, AppState>,
) -> Result<Vec<hush_session_protocol::PublicRoom>> {
    let settings = state.config.get();
    let base = relay_http_base(&settings);
    let url = match crate::session::server_id_for_url(&settings.server_url) {
        Some(server_id) => format!("{base}/rooms?server_id={server_id}"),
        None => format!("{base}/rooms"),
    };
    let mut request = state.http.get(&url);
    let relay_token = settings.session_relay_token.trim();
    if !relay_token.is_empty() {
        let path = reqwest::Url::parse(&url)
            .map(|parsed| parsed.path().to_string())
            .unwrap_or_else(|_| "/".to_string());
        let ts = hush_session_protocol::unix_timestamp_secs();
        let sig = hush_session_protocol::sign_request(relay_token, ts, "GET", &path);
        request = request
            .header(hush_session_protocol::AUTH_TIMESTAMP_HEADER, ts.to_string())
            .header(hush_session_protocol::AUTH_SIGNATURE_HEADER, sig);
    }
    let response = request.send().await?;
    if !response.status().is_success() {
        return Ok(Vec::new());
    }
    let rooms = response
        .json::<Vec<hush_session_protocol::PublicRoom>>()
        .await
        .unwrap_or_default();
    Ok(rooms)
}

#[tauri::command]
pub async fn session_list_listeners(
    state: State<'_, AppState>,
) -> Result<Vec<hush_session_protocol::PublicListener>> {
    let settings = state.config.get();
    let Some(server_id) = crate::session::server_id_for_url(&settings.server_url) else {
        return Ok(Vec::new());
    };
    let base = relay_http_base(&settings);
    let url = format!("{base}/listeners?server_id={server_id}");
    let mut request = state.http.get(&url);
    let relay_token = settings.session_relay_token.trim();
    if !relay_token.is_empty() {
        let path = reqwest::Url::parse(&url)
            .map(|parsed| parsed.path().to_string())
            .unwrap_or_else(|_| "/".to_string());
        let ts = hush_session_protocol::unix_timestamp_secs();
        let sig = hush_session_protocol::sign_request(relay_token, ts, "GET", &path);
        request = request
            .header(hush_session_protocol::AUTH_TIMESTAMP_HEADER, ts.to_string())
            .header(hush_session_protocol::AUTH_SIGNATURE_HEADER, sig);
    }
    let response = request.send().await?;
    if !response.status().is_success() {
        return Ok(Vec::new());
    }
    let listeners = response
        .json::<Vec<hush_session_protocol::PublicListener>>()
        .await
        .unwrap_or_default();
    Ok(listeners)
}

fn relay_http_base(settings: &Settings) -> String {
    let raw = settings.session_relay_url.trim();
    let base = if raw.is_empty() {
        "http://127.0.0.1:8787".to_string()
    } else if let Some(rest) = raw.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if let Some(rest) = raw.strip_prefix("wss://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    base.trim_end_matches('/').to_string()
}

#[tauri::command]
pub fn session_transfer_host(state: State<'_, AppState>, to: String) {
    state.session.transfer_host(to);
}

#[tauri::command]
pub fn session_react(state: State<'_, AppState>, emoji: String) {
    state.session.react(emoji);
}

#[tauri::command]
pub fn set_playback_modes(state: State<'_, AppState>, shuffle: bool, repeat: RepeatMode) {
    state.mpris.set_shuffle(shuffle);
    state.mpris.set_repeat(repeat);
}

/// Tauri's updater can replace AppImages and Windows installers, but not
/// Debian/RPM packages. The AppImage runtime exports `APPIMAGE`; use it to
/// avoid offering a download that cannot be applied to a `.deb` install.
#[tauri::command]
pub fn updater_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("APPIMAGE").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}
