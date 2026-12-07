use super::*;

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> PublicSettings {
    PublicSettings::from_settings(&state.config.get())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: SettingsUpdate,
) -> Result<PublicSettings> {
    let config = state.config.clone();
    let session_store = state.session_store.clone();
    let catalog = state.catalog.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || -> Result<Settings> {
        let previous = config.get();
        let next = settings.into_settings(previous.clone());
        let saved = config.set(next)?;
        // A different server or user makes the saved queue and catalog cache meaningless.
        if previous.server_url != saved.server_url || previous.username != saved.username {
            let _ = session_store.clear();
            let _ = catalog.clear();
        }
        Ok(saved)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))??;
    state.player.send(Command::SetReplayGain(saved.replaygain));
    state
        .player
        .send(Command::SetPreamp(saved.replaygain_preamp));
    state.player.send(Command::SetTransition(
        saved.transition_mode,
        saved.fade_seconds as f64,
    ));
    state
        .player
        .send(Command::SetAudioDevice(saved.audio_device.clone()));
    state.player.send(Command::SetEq(saved.eq.clone()));
    state.discord.configure(DiscordConfig::from(&saved));
    state.session.refresh_config();
    Ok(PublicSettings::from_settings(&saved))
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    settings: SettingsUpdate,
) -> Result<ServerInfo> {
    let merged = settings.into_settings(state.config.get());
    let http = state.http.clone();
    let client = server::build(&merged, http)?;
    let mut info = client.ping().await?;
    info.name = Some(merged.display_server_name());
    Ok(info)
}
