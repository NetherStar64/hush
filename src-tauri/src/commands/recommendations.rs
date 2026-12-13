use super::*;

// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_for_you_radio(
    state: State<'_, AppState>,
    context: SessionContext,
    force_sync: Option<bool>,
    use_embeddings: Option<bool>,
) -> Result<ForYouResponse> {
    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);

    let cache = state
        .catalog
        .ensure_synced(server.clone(), &server_key, force_sync.unwrap_or(false))
        .await?;

    let catalog = state.catalog.clone();
    let rewind = state.rewind.clone();
    let embeddings = state.embeddings.clone();
    let use_emb = use_embeddings.unwrap_or(false);
    let cache_for_prep = cache.clone();
    let ctx_for_seeds = context.clone();

    let (events, features, embeddings_map, seeds) =
        tauri::async_runtime::spawn_blocking(move || -> Result<_> {
            let events = rewind.snapshot()?;
            let features = catalog.features_for(&cache_for_prep);
            let embeddings_map = if use_emb {
                embeddings.snapshot()
            } else {
                std::sync::Arc::new(std::collections::HashMap::new())
            };
            let seeds = crate::recommend::pick_server_similar_seeds(
                &cache_for_prep,
                &events,
                &ctx_for_seeds,
            );
            Ok((events, features, embeddings_map, seeds))
        })
        .await
        .map_err(|err| HushError::Other(err.to_string()))??;

    let server_similar =
        crate::recommend::fetch_server_similar_boost(server.as_ref(), &seeds).await;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    tauri::async_runtime::spawn_blocking(move || {
        crate::recommend::generate_recommendations_with_features(
            &cache,
            &features,
            &events,
            &context,
            &server_similar,
            &embeddings_map,
            now,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn sync_catalog_cache(state: State<'_, AppState>) -> Result<CatalogStatus> {
    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);
    let _ = state
        .catalog
        .ensure_synced(server, &server_key, true)
        .await?;
    state.catalog.status(&server_key)
}

#[tauri::command]
pub fn catalog_cache_status(state: State<'_, AppState>) -> Result<CatalogStatus> {
    let settings = state.config.get();
    let server_key = catalog_server_key(&settings);
    state.catalog.status(&server_key)
}

// ---------------------------------------------------------------------------
