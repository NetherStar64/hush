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
// Personalized "For You" radio & local catalog cache
