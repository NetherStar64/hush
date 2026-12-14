use super::*;

// ---------------------------------------------------------------------------
// hush Rewind (local listening history)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn record_listen(
    state: State<'_, AppState>,
    event: crate::rewind::PlayEvent,
) -> Result<()> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || rewind.record(event))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn get_rewind(
    state: State<'_, AppState>,
    year: Option<i32>,
) -> Result<crate::rewind::Rewind> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<crate::rewind::Rewind> {
        let events = rewind.snapshot()?;
        let available = crate::rewind::available_years(&events);
        let selected = year
            .filter(|candidate| available.contains(candidate))
            .or_else(|| available.first().copied())
            .unwrap_or_else(crate::rewind::current_year);
        Ok(crate::rewind::aggregate(&events, selected))
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn clear_listening_history(state: State<'_, AppState>) -> Result<()> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || rewind.clear())
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn set_star(
    state: State<'_, AppState>,
    kind: crate::server::StarKind,
    id: String,
    starred: bool,
) -> Result<()> {
    build_server(&state)?.set_star(kind, &id, starred).await
}

#[tauri::command]
pub async fn set_rating(state: State<'_, AppState>, id: String, rating: u32) -> Result<()> {
    build_server(&state)?.set_rating(&id, rating).await
}

// ---------------------------------------------------------------------------
// Offline downloads
