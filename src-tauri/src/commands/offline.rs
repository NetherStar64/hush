use super::*;

// ---------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OfflineProgress {
    track_id: String,
    downloaded: u64,
    total: u64,
}

fn offline_extension(track: &TrackInfo, content_type: Option<&str>) -> String {
    if let Some(format) = track
        .format
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return format.to_string();
    }
    let subtype = content_type
        .and_then(|value| value.split(';').next())
        .and_then(|value| value.split('/').nth(1))
        .unwrap_or("audio");
    match subtype {
        "mpeg" => "mp3".to_string(),
        "mp4" | "x-m4a" => "m4a".to_string(),
        "ogg" => "ogg".to_string(),
        "opus" => "opus".to_string(),
        "flac" | "x-flac" => "flac".to_string(),
        "wav" | "x-wav" => "wav".to_string(),
        other => other.to_string(),
    }
}

#[tauri::command]
pub async fn download_track(
    app: AppHandle,
    state: State<'_, AppState>,
    track: TrackInfo,
) -> Result<OfflineTrack> {
    if track.id.is_empty() {
        return Err(HushError::Other(
            "Cannot download a track without an id.".into(),
        ));
    }
    let mut download = state.offline.start_download(&track.id)?;
    let client = build_server(&state)?;
    let url = client.stream_url(&track.id);
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not build a stream URL for this track.".into(),
        ));
    }

    let response = tokio::select! {
        _ = download.cancelled() => {
            return Err(HushError::Other("Download cancelled.".into()));
        }
        response = state
            .http
            .get(url)
            .timeout(std::time::Duration::from_secs(60 * 60))
            .send() => response?,
    };
    if !response.status().is_success() {
        return Err(HushError::Server(format!(
            "The server returned HTTP {} while downloading this track.",
            response.status().as_u16()
        )));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    if let Some(ct) = content_type.as_deref() {
        let mime = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if matches!(
            mime.as_str(),
            "application/json" | "text/xml" | "application/xml" | "text/html" | "text/plain"
        ) {
            return Err(HushError::Server(format!(
                "The server returned an unexpected response ({mime}) instead of audio."
            )));
        }
    }
    let total = response.content_length().unwrap_or(0);
    let extension = offline_extension(&track, content_type.as_deref());
    let (tmp, _target, file) = state.offline.target_paths(&track.id, &extension);
    if let Some(parent) = tmp.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let result: Result<u64> = async {
        let mut handle = tokio::fs::File::create(&tmp).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded = 0u64;
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
        loop {
            let next_chunk = tokio::select! {
                _ = download.cancelled() => {
                    return Err(HushError::Other("Download cancelled.".into()));
                }
                chunk = stream.next() => chunk,
            };
            let Some(chunk) = next_chunk else {
                break;
            };
            let chunk = chunk?;
            tokio::io::AsyncWriteExt::write_all(&mut handle, &chunk).await?;
            downloaded += chunk.len() as u64;
            if last_emit.elapsed() >= std::time::Duration::from_millis(100)
                || (total > 0 && downloaded >= total)
            {
                last_emit = std::time::Instant::now();
                let _ = app.emit(
                    "offline://progress",
                    OfflineProgress {
                        track_id: track.id.clone(),
                        downloaded,
                        total,
                    },
                );
            }
        }
        tokio::io::AsyncWriteExt::flush(&mut handle).await?;
        Ok(downloaded)
    }
    .await;

    let bytes = match result {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(err);
        }
    };
    if download.is_cancelled() {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(HushError::Other("Download cancelled.".into()));
    }
    if bytes == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(HushError::Playback(
            "The downloaded track was empty.".into(),
        ));
    }
    let offline = state.offline.clone();
    tauri::async_runtime::spawn_blocking(move || {
        offline.commit_from_part(&track, &tmp, file, bytes)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub fn cancel_offline_download(state: State<'_, AppState>, id: String) -> bool {
    state.offline.cancel_download(&id)
}

#[tauri::command]
pub fn list_offline_tracks(state: State<'_, AppState>) -> Vec<OfflineTrack> {
    state.offline.list()
}

#[tauri::command]
pub fn get_offline_track(state: State<'_, AppState>, id: String) -> Option<OfflineTrack> {
    state.offline.get(&id)
}

#[tauri::command]
pub async fn remove_offline_track(state: State<'_, AppState>, id: String) -> Result<()> {
    let offline = state.offline.clone();
    tauri::async_runtime::spawn_blocking(move || offline.remove(&id))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn clear_offline_tracks(state: State<'_, AppState>) -> Result<OfflineInfo> {
    let offline = state.offline.clone();
    tauri::async_runtime::spawn_blocking(move || offline.clear())
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub fn offline_cache_info(state: State<'_, AppState>) -> OfflineInfo {
    state.offline.info()
}
