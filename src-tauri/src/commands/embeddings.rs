use super::*;

// Local ML audio embeddings (Discogs-EffNet, Beta)
// ---------------------------------------------------------------------------

fn resolve_audio_uri(state: &AppState, server: &dyn MusicServer, song_id: &str) -> String {
    if let Some(path) = state.offline.local_path(song_id) {
        if let Ok(url) = url::Url::from_file_path(&path) {
            return url.to_string();
        }
    }
    server.stream_url(song_id)
}

#[tauri::command]
pub fn embedding_status(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.status()
}

#[tauri::command]
pub async fn download_embedding_model(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<EmbeddingStatus> {
    state.embeddings.download_model(&app).await
}

#[tauri::command]
pub fn delete_embedding_model(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.delete_model()
}

#[tauri::command]
pub fn clear_embeddings(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.clear_embeddings()
}

#[tauri::command]
pub async fn embed_track(state: State<'_, AppState>, song_id: String) -> Result<bool> {
    if state.embeddings.has_embedding(&song_id) {
        return Ok(false);
    }
    if !state.embeddings.is_model_ready() {
        return Ok(false);
    }
    let server = build_server(&state)?;
    let uri = resolve_audio_uri(&state, server.as_ref(), &song_id);
    let engine = state.embeddings.clone();
    tauri::async_runtime::spawn_blocking(move || engine.embed_track_blocking(&song_id, &uri))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn embed_batch_tracks(
    app: AppHandle,
    state: State<'_, AppState>,
    scope: String,
    limit: Option<usize>,
    offline_only: Option<bool>,
) -> Result<usize> {
    let only_offline = offline_only.unwrap_or(false) || scope == "offline";
    let offline_tracks = state.offline.list();
    let offline_ids: std::collections::HashSet<String> =
        offline_tracks.iter().map(|t| t.id.clone()).collect();

    if scope == "offline" {
        let mut items = Vec::new();
        for track in offline_tracks {
            if !state.embeddings.has_embedding(&track.id) {
                if let Some(path) = state.offline.local_path(&track.id) {
                    if let Ok(url) = url::Url::from_file_path(&path) {
                        items.push(BatchEmbedItem {
                            song_id: track.id,
                            title: track.title,
                            audio_uri: url.to_string(),
                        });
                    }
                }
            }
        }
        let count = items.len();
        if count > 0 {
            state.embeddings.start_batch_embed(app, items)?;
        }
        return Ok(count);
    }

    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);
    let cache = state
        .catalog
        .ensure_synced(server.clone(), &server_key, false)
        .await?;
    let events = state.rewind.snapshot()?;

    let items: Vec<BatchEmbedItem> = if scope == "coldStart" {
        // Capped cold-start pass for beta users: prioritize starred & top played
        // tracks first (~60% of budget), then fill the rest with a smart unplayed sample.
        let budget = limit.unwrap_or(60).clamp(1, 200);
        let mut already: std::collections::HashSet<String> =
            state.embeddings.snapshot().into_keys().collect();
        let mut local_plays: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        for ev in &events {
            if ev.played_ms >= crate::rewind::MIN_PLAY_MS && !ev.song_id.is_empty() {
                *local_plays.entry(ev.song_id.clone()).or_insert(0) += 1;
            }
        }
        let mut played_candidates: Vec<(&Song, u32)> = cache
            .songs
            .iter()
            .filter_map(|song| {
                if already.contains(&song.id) {
                    return None;
                }
                let lp = local_plays.get(&song.id).copied().unwrap_or(0);
                let sp = song.play_count.unwrap_or(0);
                let starred = song.starred.is_some() || cache.starred_song_ids.contains(&song.id);
                let weight = lp * 3 + sp + if starred { 10 } else { 0 };
                if weight > 0 {
                    Some((song, weight))
                } else {
                    None
                }
            })
            .collect();
        played_candidates.sort_by_key(|a| std::cmp::Reverse(a.1));

        let played_cap = ((budget * 3) / 5).max(1);
        let mut out: Vec<BatchEmbedItem> = Vec::with_capacity(budget);
        for (song, _) in played_candidates.into_iter().take(played_cap) {
            already.insert(song.id.clone());
            let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
            out.push(BatchEmbedItem {
                song_id: song.id.clone(),
                title: song.title.clone(),
                audio_uri: uri,
            });
        }

        let remaining = budget.saturating_sub(out.len());
        if remaining > 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let sample = crate::recommend::select_smart_unplayed_sample(
                &cache, &events, &already, None, remaining, now,
            );
            for song in sample {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                out.push(BatchEmbedItem {
                    song_id: song.id,
                    title: song.title,
                    audio_uri: uri,
                });
            }
        }
        out
    } else if scope == "smartSample" {
        let already: std::collections::HashSet<String> =
            state.embeddings.snapshot().into_keys().collect();
        let allowed = if only_offline {
            Some(&offline_ids)
        } else {
            None
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let sample = crate::recommend::select_smart_unplayed_sample(
            &cache,
            &events,
            &already,
            allowed,
            limit.unwrap_or(50).clamp(1, 5000),
            now,
        );
        sample
            .into_iter()
            .map(|song| {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                BatchEmbedItem {
                    song_id: song.id,
                    title: song.title,
                    audio_uri: uri,
                }
            })
            .collect()
    } else {
        // Default "played": tracks with >= 1 local/server listen or starred.
        let mut local_plays: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        for ev in &events {
            if ev.played_ms >= crate::rewind::MIN_PLAY_MS && !ev.song_id.is_empty() {
                *local_plays.entry(ev.song_id.clone()).or_insert(0) += 1;
            }
        }
        let mut out = Vec::new();
        for song in &cache.songs {
            if only_offline && !offline_ids.contains(&song.id) {
                continue;
            }
            let lp = local_plays.get(&song.id).copied().unwrap_or(0);
            let sp = song.play_count.unwrap_or(0);
            let starred = song.starred.is_some() || cache.starred_song_ids.contains(&song.id);
            if ((lp + sp) >= 1 || starred) && !state.embeddings.has_embedding(&song.id) {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                out.push(BatchEmbedItem {
                    song_id: song.id.clone(),
                    title: song.title.clone(),
                    audio_uri: uri,
                });
            }
        }
        out
    };

    let count = items.len();
    if count > 0 {
        state.embeddings.start_batch_embed(app, items)?;
    }
    Ok(count)
}

#[tauri::command]
pub fn cancel_batch_embed(state: State<'_, AppState>) {
    state.embeddings.cancel_batch();
}
