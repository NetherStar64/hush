use super::*;

// ---------------------------------------------------------------------------
// Artist artwork
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn artist_image(
    state: State<'_, AppState>,
    name: String,
    server_url: Option<String>,
) -> Result<Option<crate::artist_images::ArtistImageInfo>> {
    let mode = state.config.get().artist_images;
    Ok(state.artist_images.resolve(&name, server_url, mode).await)
}

#[tauri::command]
pub async fn artist_image_cache_info(
    state: State<'_, AppState>,
) -> Result<crate::artist_images::CacheInfo> {
    let store = state.artist_images.clone();
    tauri::async_runtime::spawn_blocking(move || store.info())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn clear_artist_image_cache(
    state: State<'_, AppState>,
) -> Result<crate::artist_images::CacheInfo> {
    let store = state.artist_images.clone();
    tauri::async_runtime::spawn_blocking(move || store.clear())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn get_songs_by_genre(
    state: State<'_, AppState>,
    genre: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .songs_by_genre(&genre, size.unwrap_or(200), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn get_albums_by_genre(
    state: State<'_, AppState>,
    genre: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    build_server(&state)?
        .albums_by_genre(&genre, size.unwrap_or(50), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn create_playlist(
    state: State<'_, AppState>,
    name: String,
    song_ids: Vec<String>,
) -> Result<PlaylistDetail> {
    build_server(&state)?
        .create_playlist(Some(&name), None, &song_ids)
        .await
}

#[tauri::command]
pub async fn replace_playlist(
    state: State<'_, AppState>,
    id: String,
    song_ids: Vec<String>,
) -> Result<PlaylistDetail> {
    build_server(&state)?
        .create_playlist(None, Some(&id), &song_ids)
        .await
}

#[tauri::command]
pub async fn update_playlist(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    comment: Option<String>,
    song_ids_to_add: Vec<String>,
    song_indexes_to_remove: Vec<u32>,
) -> Result<()> {
    build_server(&state)?
        .update_playlist(
            &id,
            name.as_deref(),
            comment.as_deref(),
            &song_ids_to_add,
            &song_indexes_to_remove,
        )
        .await
}

#[tauri::command]
pub async fn delete_playlist(state: State<'_, AppState>, id: String) -> Result<()> {
    build_server(&state)?.delete_playlist(&id).await
}

#[tauri::command]
pub fn get_cover_art_url(
    state: State<'_, AppState>,
    id: String,
    size: Option<u32>,
) -> Result<String> {
    if !state.config.get().is_configured() {
        return Err(HushError::NotConfigured);
    }
    Ok(crate::playback::cover_proxy_url(&id, size.unwrap_or(600)))
}

/// Build a `hushimg://` URL that proxies a remote image (such as a server's
/// `artistImageUrl`) through Rust. Keeps remote origins out of the WebView and
/// therefore out of the Content-Security-Policy.
#[tauri::command]
pub fn get_image_proxy_url(url: String) -> Result<String> {
    let parsed =
        url::Url::parse(url.trim()).map_err(|_| HushError::Other("Invalid image URL.".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(HushError::Other(
            "Only http and https image URLs are supported.".into(),
        ));
    }
    Ok(crate::playback::external_proxy_url(parsed.as_str()))
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorWaveform {
    pub hop_ms: u32,
    pub peaks: Vec<f32>,
}

static EDITOR_WAVEFORM_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, EditorWaveform>>,
> = std::sync::OnceLock::new();

fn decode_editor_waveform(uri: &str) -> Result<EditorWaveform> {
    use gstreamer as gst;
    use gstreamer::prelude::*;

    gst::init().map_err(|err| HushError::Other(format!("GStreamer init failed: {err}")))?;

    const RATE: i32 = 8_000;
    const HOP_MS: u32 = 20; // 50 peaks/sec for syllable-level alignment
    const HOP_SAMPLES: usize = (RATE as usize * HOP_MS as usize) / 1000;

    let source = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let convert = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let resample = gst::ElementFactory::make("audioresample")
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "S16LE")
        .field("channels", 1i32)
        .field("rate", RATE)
        .build();
    let filter = gst::ElementFactory::make("capsfilter")
        .property("caps", caps)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let sink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .property("async", false)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;

    let pipeline = gst::Pipeline::new();
    for el in [&source, &convert, &resample, &filter, &sink] {
        pipeline
            .add(el)
            .map_err(|e| HushError::Other(e.to_string()))?;
    }
    gst::Element::link_many([&convert, &resample, &filter, &sink])
        .map_err(|e| HushError::Other(e.to_string()))?;

    let conv_pad = convert.clone();
    source.connect_pad_added(move |_src, pad| {
        let is_audio = pad
            .current_caps()
            .or_else(|| Some(pad.query_caps(None)))
            .and_then(|c| c.structure(0).map(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        if !is_audio {
            return;
        }
        if let Some(sink_pad) = conv_pad.static_pad("sink") {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        }
    });

    let acc: std::sync::Arc<std::sync::Mutex<(Vec<f32>, f32, usize)>> =
        std::sync::Arc::new(std::sync::Mutex::new((Vec::with_capacity(12_000), 0.0, 0)));
    let acc_probe = acc.clone();

    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if let Some(buffer) = info.buffer() {
            if let Ok(map) = buffer.map_readable() {
                if let Ok(mut guard) = acc_probe.lock() {
                    let (ref mut peaks, ref mut cur_max, ref mut count) = *guard;
                    if peaks.len() < 45_000 {
                        for &chunk in map.as_slice().as_chunks::<2>().0 {
                            let sample = (i16::from_le_bytes(chunk) as f32 / 32768.0).abs();
                            if sample > *cur_max {
                                *cur_max = sample;
                            }
                            *count += 1;
                            if *count >= HOP_SAMPLES {
                                peaks.push(*cur_max);
                                *cur_max = 0.0;
                                *count = 0;
                            }
                        }
                    }
                }
            }
        }
        gst::PadProbeReturn::Ok
    });

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|e| HushError::Other(e.to_string()))?;
    let bus = pipeline
        .bus()
        .ok_or_else(|| HushError::Other("pipeline has no bus".into()))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);

    let outcome = loop {
        if std::time::Instant::now() > deadline {
            break Err(HushError::Other("Editor waveform decode timed out.".into()));
        }
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break Ok(()),
                gst::MessageView::Error(err) => {
                    break Err(HushError::Other(err.error().to_string()));
                }
                _ => {}
            }
        }
    };
    let _ = pipeline.set_state(gst::State::Null);
    outcome?;

    let mut peaks = acc
        .lock()
        .map(|g| g.0.clone())
        .map_err(|_| HushError::Other("waveform lock poisoned".into()))?;
    let max_peak = peaks.iter().copied().fold(0.0f32, f32::max);
    if max_peak > 1e-5 {
        for p in &mut peaks {
            *p = (*p / max_peak).clamp(0.0, 1.0);
        }
    }
    Ok(EditorWaveform {
        hop_ms: HOP_MS,
        peaks,
    })
}

#[tauri::command]
pub async fn get_editor_waveform(state: State<'_, AppState>, id: String) -> Result<EditorWaveform> {
    let cache = EDITOR_WAVEFORM_CACHE.get_or_init(|| std::sync::Mutex::new(Default::default()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&id) {
            return Ok(hit.clone());
        }
    }
    let url = if let Some(local) = state.offline.local_url(&id) {
        local
    } else {
        build_server(&state)?.stream_url(&id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for waveform.".into(),
        ));
    }
    let id_key = id.clone();
    let result = tauri::async_runtime::spawn_blocking(move || decode_editor_waveform(&url))
        .await
        .map_err(|err| HushError::Other(err.to_string()))??;
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 12 {
            guard.clear();
        }
        guard.insert(id_key, result.clone());
    }
    Ok(result)
}

#[tauri::command]
pub fn get_align_model_status(
    state: State<'_, AppState>,
    model_id: Option<crate::align::AlignModelId>,
) -> crate::align::AlignModelStatus {
    state.align.status(model_id.unwrap_or_default())
}

#[tauri::command]
pub async fn download_align_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: Option<crate::align::AlignModelId>,
) -> Result<crate::align::AlignModelStatus> {
    let id = model_id.unwrap_or_default();
    state.align.ensure_whisper_models(&app, id).await?;
    Ok(state.align.status(id))
}

#[tauri::command]
pub fn cancel_alignment(state: State<'_, AppState>) {
    state.align.cancel();
}

#[tauri::command]
pub async fn auto_align_lyrics_lines(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    plain_lines: Vec<String>,
    model_id: Option<crate::align::AlignModelId>,
    nw_refine: Option<bool>,
    vocal_separation: Option<bool>,
) -> Result<Vec<crate::server::types::LyricLine>> {
    let model = model_id.unwrap_or_default();
    let use_nw_refine = nw_refine.unwrap_or(true);
    let separate_vocals = vocal_separation.unwrap_or(false);
    {
        let align = state.align.clone();
        let tid = track_id.clone();
        let lines = plain_lines.clone();
        if let Some(hit) = tauri::async_runtime::spawn_blocking(move || {
            align.get_cached_lines(&tid, model, use_nw_refine, separate_vocals, &lines)
        })
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
        {
            return Ok(hit);
        }
    }

    let cancel = state.align.begin_run();

    let whisper_paths = state.align.ensure_whisper_models(&app, model).await?;
    let vocal_models = if separate_vocals {
        Some(state.align.ensure_vocal_models(&app, model).await?)
    } else {
        None
    };
    let url = if let Some(local) = state.offline.local_url(&track_id) {
        local
    } else {
        build_server(&state)?.stream_url(&track_id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for lyrics alignment.".into(),
        ));
    }

    let engine = state.align.clone();
    let lines_for_task = plain_lines.clone();
    let app_for_task = app.clone();
    let track_id_for_task = track_id.clone();
    let cancel_for_task = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.align_lines_blocking(
            Some(&app_for_task),
            &track_id_for_task,
            model,
            &whisper_paths,
            &url,
            &lines_for_task,
            use_nw_refine,
            vocal_models.as_ref(),
            &cancel_for_task,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn auto_align_lyrics_syllables_debug(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::server::types::LyricLine>,
    model_id: Option<crate::align::AlignModelId>,
    granularity: Option<crate::align::AlignGranularity>,
    vocal_filter: Option<bool>,
    nw_refine: Option<bool>,
    vocal_separation: Option<bool>,
) -> Result<crate::align::SyllableAlignDebugResult> {
    let model = model_id.unwrap_or_default();
    let gran = granularity.unwrap_or_default();
    let use_nw_refine = nw_refine.unwrap_or(true);
    let filter = vocal_filter.unwrap_or(false);
    let separate_vocals = vocal_separation.unwrap_or(false);

    let plain_lines: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
    {
        let align = state.align.clone();
        let tid = track_id.clone();
        let lines_for_cache = plain_lines;
        if let Some(hit) = tauri::async_runtime::spawn_blocking(move || {
            align
                .get_cached_result(
                    &tid,
                    model,
                    use_nw_refine,
                    filter,
                    separate_vocals,
                    &lines_for_cache,
                )
                .map(|res| crate::align::project_debug_result(&res, gran))
        })
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
        {
            return Ok(hit);
        }
    }

    let cancel = state.align.begin_run();

    let whisper_paths = state.align.ensure_whisper_models(&app, model).await?;
    let vocal_models = if separate_vocals {
        Some(state.align.ensure_vocal_models(&app, model).await?)
    } else {
        None
    };
    let url = if let Some(local) = state.offline.local_url(&track_id) {
        local
    } else {
        build_server(&state)?.stream_url(&track_id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for syllable alignment.".into(),
        ));
    }

    let engine = state.align.clone();
    let app_for_task = app.clone();
    let track_id_for_task = track_id.clone();
    let cancel_for_task = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.align_syllables_blocking(
            Some(&app_for_task),
            &track_id_for_task,
            model,
            &whisper_paths,
            &url,
            &lines,
            gran,
            filter,
            separate_vocals,
            vocal_models.as_ref(),
            use_nw_refine,
            &cancel_for_task,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn scrobble(state: State<'_, AppState>, id: String, submission: bool) -> Result<()> {
    build_server(&state)?.scrobble(&id, submission).await
}
