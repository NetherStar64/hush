use super::*;

// ---------------------------------------------------------------------------
// Window / app control
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub fn show_main(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.player.send(Command::SetUiVisible(true));
    }
}

#[tauri::command]
pub async fn toggle_mini_player(app: AppHandle) -> Result<()> {
    if let Some(window) = app.get_webview_window("mini") {
        let visible = window.is_visible().unwrap_or(false);
        if visible {
            window
                .close()
                .map_err(|err| HushError::Other(err.to_string()))?;
        } else {
            window
                .show()
                .map_err(|err| HushError::Other(err.to_string()))?;
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(&app, "mini", WebviewUrl::App("index.html".into()))
        .title("hush mini")
        .inner_size(400.0, 400.0)
        .min_inner_size(320.0, 320.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(true)
        .build()
        .map_err(|err| HushError::Other(err.to_string()))?;
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
pub fn hide_mini_player(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    if let Some(window) = app.get_webview_window("mini") {
        window
            .close()
            .map_err(|err| HushError::Other(err.to_string()))?;
    }
    let main_visible = app
        .get_webview_window("main")
        .map(|win| win.is_visible().unwrap_or(false) && !win.is_minimized().unwrap_or(false))
        .unwrap_or(false);
    state.player.send(Command::SetUiVisible(main_visible));
    Ok(())
}

#[tauri::command]
pub fn emit_ui_command(app: AppHandle, action: String, value: Option<String>) {
    crate::events::emit(&app, &action, value);
}

// ---------------------------------------------------------------------------
// Spectrogram popout window
// ---------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SpectrogramTrackPayload {
    song_id: String,
    title: Option<String>,
    artist: Option<String>,
    duration: Option<f64>,
}

#[tauri::command]
pub async fn open_spectrogram(
    app: AppHandle,
    song_id: String,
    title: Option<String>,
    artist: Option<String>,
    duration: Option<f64>,
) -> Result<()> {
    let payload = SpectrogramTrackPayload {
        song_id: song_id.clone(),
        title: title.clone(),
        artist: artist.clone(),
        duration,
    };

    if let Some(window) = app.get_webview_window("spectrogram") {
        let _ = window.emit("hush://spectrogram-track", payload);
        let window_title = match title.as_deref().filter(|t| !t.trim().is_empty()) {
            Some(t) => format!("Spectrogram — {t}"),
            None => "Spectrogram — hush".to_string(),
        };
        let _ = window.set_title(&window_title);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Ok(());
    }

    let mut qs = url::form_urlencoded::Serializer::new(String::new());
    qs.append_pair("songId", &song_id);
    if let Some(ref t) = title {
        qs.append_pair("title", t);
    }
    if let Some(ref a) = artist {
        qs.append_pair("artist", a);
    }
    if let Some(d) = duration {
        qs.append_pair("duration", &d.to_string());
    }
    let url = format!("index.html#/spectrogram?{}", qs.finish());

    let window_title = match title.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(t) => format!("Spectrogram — {t}"),
        None => "Spectrogram — hush".to_string(),
    };

    let window = WebviewWindowBuilder::new(&app, "spectrogram", WebviewUrl::App(url.into()))
        .title(window_title)
        .inner_size(1160.0, 680.0)
        .min_inner_size(680.0, 420.0)
        .resizable(true)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .center()
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .visible(true)
        .build()
        .map_err(|err| HushError::Other(err.to_string()))?;
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
pub fn close_spectrogram(app: AppHandle) -> Result<()> {
    if let Some(window) = app.get_webview_window("spectrogram") {
        window
            .close()
            .map_err(|err| HushError::Other(err.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn get_spectrogram(
    state: State<'_, AppState>,
    id: String,
    duration: Option<f64>,
    scale: Option<crate::player::spectrogram::FreqScale>,
    fft_size: Option<usize>,
) -> Result<crate::player::spectrogram::SpectrogramData> {
    let scale = scale.unwrap_or_default();
    let fft_size = crate::player::spectrogram::normalize_fft_size(fft_size);
    if let Some(cached) = crate::player::spectrogram::get_cached(&id, fft_size, scale) {
        return Ok(cached);
    }
    let url = if let Some(local) = state.offline.local_url(&id) {
        local
    } else {
        build_server(&state)?.stream_url(&id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for spectrogram.".into(),
        ));
    }
    let id_key = id.clone();
    let pair = tauri::async_runtime::spawn_blocking(move || {
        crate::player::spectrogram::compute_spectrogram(&url, duration, fft_size)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))??;

    let selected = pair.get(scale);
    crate::player::spectrogram::store_cached(id_key, fft_size, pair);
    Ok(selected)
}

// ---------------------------------------------------------------------------
// Personalized "For You" radio & local catalog cache
