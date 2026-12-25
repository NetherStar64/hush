pub mod align;
pub mod artist_images;
pub mod commands;
pub mod config;
pub mod cover_cache;
pub mod discord;
pub mod embeddings;
pub mod error;
pub mod events;
pub mod logging;
pub mod lrclib;
pub mod lrcred;
pub mod lyrics;
pub mod lyricsplus;
pub mod mpris;
pub mod offline;
pub mod playback;
pub mod player;
pub mod recommend;
pub mod rewind;
pub mod secrets;
pub mod server;
pub mod session;
pub mod session_state;
mod tray;
pub mod ttml;
pub mod whisper_align;

use std::sync::Arc;

use tauri::Manager;

use artist_images::ArtistImageStore;
use config::ConfigStore;
use discord::DiscordHandle;
use mpris::MprisHandle;
use player::waveform::WaveformHandle;
use player::PlayerHandle;
use session::SessionHandle;
use session_state::SessionStore;

/// Shared application state managed by Tauri.
pub struct AppState {
    pub config: Arc<ConfigStore>,
    pub player: PlayerHandle,
    pub discord: DiscordHandle,
    pub mpris: MprisHandle,
    pub waveforms: WaveformHandle,
    pub session: SessionHandle,
    pub session_store: Arc<SessionStore>,
    pub offline: offline::OfflineStore,
    pub rewind: Arc<rewind::RewindStore>,
    pub catalog: Arc<recommend::CatalogStore>,
    pub embeddings: Arc<embeddings::EmbeddingEngine>,
    pub lyrics: Arc<lyrics::LyricsStore>,
    pub lrclib: lrclib::Lrclib,
    pub lrcred: lrcred::LrcRed,
    pub lyricsplus: lyricsplus::LyricsPlus,
    pub align: align::AlignEngine,
    pub artist_images: ArtistImageStore,
    pub cover_cache: Arc<cover_cache::CoverCache>,
    pub http: reqwest::Client,
}

fn http_response(status: tauri::http::StatusCode, body: &[u8]) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(status)
        .header(tauri::http::header::CONTENT_TYPE, "text/plain")
        .header(tauri::http::header::CACHE_CONTROL, "no-store")
        .body(body.to_vec())
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

/// A successful proxied image. `Access-Control-Allow-Origin` is required
/// because the visualizer reads pixel data from the current cover on a canvas
/// (`crossOrigin="anonymous"`), which would otherwise taint it.
fn image_response(bytes: Vec<u8>, mime: &'static str) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .header(tauri::http::header::CONTENT_TYPE, mime)
        .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(tauri::http::header::CACHE_CONTROL, "private, max-age=86400")
        .body(bytes)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_unspecified()
                && !v4.is_multicast()
                && !v4.is_documentation()
                // Carrier-grade NAT (RFC 6598): 100.64.0.0/10
                && !(a == 100 && (64..=127).contains(&b))
                // "This network" (RFC 1122): 0.0.0.0/8
                && a != 0
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(std::net::IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                // Unique local (fc00::/7)
                && (seg0 & 0xfe00) != 0xfc00
                // Link-local unicast (fe80::/10)
                && (seg0 & 0xffc0) != 0xfe80
        }
    }
}

async fn validate_public_external_url(raw: &str) -> Option<url::Url> {
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let bare_host = host.trim_matches(['[', ']']);
    if bare_host.eq_ignore_ascii_case("localhost") || bare_host.ends_with(".localhost") {
        return None;
    }
    if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
        return is_public_ip(ip).then_some(parsed);
    }
    let port = parsed.port_or_known_default()?;
    let addrs = tokio::net::lookup_host((bare_host, port)).await.ok()?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if !is_public_ip(addr.ip()) {
            return None;
        }
    }
    saw_any.then_some(parsed)
}

/// Fetch an external image URL, rejecting non-public targets (SSRF protection)
/// and re-validating redirects.
async fn fetch_external_image(url: &str) -> Option<(Vec<u8>, &'static str)> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("hush/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut current = validate_public_external_url(url).await?;
    for _ in 0..=3 {
        let response = client.get(current.clone()).send().await.ok()?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)?
                .to_str()
                .ok()?;
            let next = current.join(location).ok()?;
            current = validate_public_external_url(next.as_str()).await?;
            continue;
        }
        return read_image_response(response).await;
    }
    None
}

/// Fetch an image with a hard size cap and timeout. The MIME type is sniffed
/// from the bytes, so a server cannot get HTML/SVG served from this scheme.
async fn fetch_image(http: &reqwest::Client, url: &str) -> Option<(Vec<u8>, &'static str)> {
    let response = http.get(url).send().await.ok()?;
    read_image_response(response).await
}

async fn read_image_response(response: reqwest::Response) -> Option<(Vec<u8>, &'static str)> {
    use futures_util::StreamExt;

    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|len| len > cover_cache::MAX_IMAGE_BYTES as u64)
    {
        return None;
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Some servers omit Content-Type; the magic-byte sniff below is the real
    // gate, so only reject an explicit non-image type.
    if !content_type.is_empty() && !content_type.starts_with("image/") {
        return None;
    }

    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    let read = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if body.len() + chunk.len() > cover_cache::MAX_IMAGE_BYTES {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        Some(())
    })
    .await;
    read.ok().flatten()?;
    cover_cache::sniff_image_mime(&body).map(|mime| (body, mime))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    configure_bundled_gstreamer();
    configure_webkitgtk_rendering();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("hushimg", |ctx, request, responder| {
            use tauri::http::StatusCode;

            let app = ctx.app_handle().clone();
            let path = request.uri().path().trim_start_matches('/').to_string();

            let Some(state) = app.try_state::<AppState>() else {
                responder.respond(http_response(StatusCode::SERVICE_UNAVAILABLE, &[]));
                return;
            };

            // `/cover/{size}/{hex_id}` proxies Subsonic cover art and
            // `/external/{hex_url}` proxies server-provided remote image URLs
            // (e.g. Navidrome's `artistImageUrl`). Both are fetched here so the
            // WebView never sees server credentials or contacts a remote
            // origin. Everything else in this scheme serves cached artist
            // images.
            enum Target {
                Cover { size: u32, cover_id: String },
                External { url: String },
            }

            let target = if let Some(rest) = path.strip_prefix("cover/") {
                let mut parts = rest.splitn(2, '/');
                let size = parts
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                    .map(|value| value.clamp(32, 2048));
                let cover_id = parts.next().and_then(playback::decode_hex);
                let (Some(size), Some(cover_id)) = (size, cover_id) else {
                    responder.respond(http_response(StatusCode::BAD_REQUEST, &[]));
                    return;
                };
                Target::Cover { size, cover_id }
            } else if let Some(rest) = path.strip_prefix("external/") {
                let Some(url) =
                    playback::decode_hex(rest).and_then(|url| match url::Url::parse(&url) {
                        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => Some(url),
                        _ => None,
                    })
                else {
                    responder.respond(http_response(StatusCode::BAD_REQUEST, &[]));
                    return;
                };
                Target::External { url }
            } else {
                let artist_images = state.artist_images.clone();
                tauri::async_runtime::spawn(async move {
                    let cached = tauri::async_runtime::spawn_blocking(move || {
                        artist_images.read_cached(&path)
                    })
                    .await
                    .ok()
                    .flatten();
                    match cached.and_then(|(bytes, _)| {
                        cover_cache::sniff_image_mime(&bytes).map(|mime| (bytes, mime))
                    }) {
                        Some((bytes, mime)) => responder.respond(image_response(bytes, mime)),
                        None => responder.respond(http_response(StatusCode::NOT_FOUND, &[])),
                    }
                });
                return;
            };

            let settings = state.config.get();
            let cache_key = match &target {
                // Scope the key to the configured server: two servers can hand
                // out the same cover id for different artwork.
                Target::Cover { size, cover_id } => {
                    format!("cover:{}:{size}:{cover_id}", settings.server_url.trim())
                }
                Target::External { url } => format!("url:{url}"),
            };
            let cache = state.cover_cache.clone();
            let http = state.http.clone();

            tauri::async_runtime::spawn(async move {
                let cached = {
                    let cache = cache.clone();
                    let key = cache_key.clone();
                    tauri::async_runtime::spawn_blocking(move || cache.get(&key))
                        .await
                        .ok()
                        .flatten()
                };
                if let Some((bytes, mime)) = cached {
                    responder.respond(image_response(bytes, mime));
                    return;
                }

                let fetched = match &target {
                    Target::Cover { size, cover_id } => {
                        let Some(source_url) = server::build(&settings, http.clone())
                            .ok()
                            .map(|client| client.cover_url(cover_id, *size))
                        else {
                            responder.respond(http_response(StatusCode::NOT_FOUND, &[]));
                            return;
                        };
                        fetch_image(&http, &source_url).await
                    }
                    Target::External { url } => fetch_external_image(url).await,
                };
                let Some((bytes, mime)) = fetched else {
                    responder.respond(http_response(StatusCode::NOT_FOUND, &[]));
                    return;
                };
                {
                    let cache = cache.clone();
                    let key = cache_key.clone();
                    let bytes = bytes.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || cache.store(&key, &bytes))
                        .await;
                }
                responder.respond(image_response(bytes, mime));
            });
        })
        .setup(|app| {
            let log_dir = logging::default_dir(app.handle());
            logging::init(&log_dir);
            log::info!(
                "hush {} starting (log: {})",
                env!("CARGO_PKG_VERSION"),
                log_dir.join("hush.log").display()
            );
            let handle = app.handle().clone();

            let http = reqwest::Client::builder()
                .user_agent(concat!("hush/", env!("CARGO_PKG_VERSION")))
                .timeout(std::time::Duration::from_secs(20))
                .build()?;

            let config_dir = app.path().app_config_dir()?;
            config::ensure_config_dir(&config_dir)?;
            let config = Arc::new(ConfigStore::load(config_dir.clone()));
            let settings = config.get();

            restore_window_state(app.handle(), &settings);

            let app_data_dir = app.path().app_data_dir()?;
            let cache_dir = app.path().app_cache_dir()?;
            let artist_cache_dir = cache_dir.join("artist-images");
            let cover_cache_dir = cache_dir.join("covers");

            let (
                session_store,
                lyrics,
                offline,
                rewind,
                catalog,
                embeddings,
                artist_images,
                cover_cache,
            ) = std::thread::scope(|s| {
                let t_session = s.spawn(|| Arc::new(SessionStore::load(config_dir.clone())));
                let t_lyrics =
                    s.spawn(|| Arc::new(lyrics::LyricsStore::load(app_data_dir.clone())));
                let t_offline =
                    s.spawn(|| offline::OfflineStore::new(app_data_dir.join("offline")));
                let t_rewind =
                    s.spawn(|| Arc::new(rewind::RewindStore::load(app_data_dir.clone())));
                let t_catalog =
                    s.spawn(|| Arc::new(recommend::CatalogStore::load(app_data_dir.clone())));
                let t_embeddings = s.spawn(|| {
                    Arc::new(embeddings::EmbeddingEngine::load(
                        app_data_dir.clone(),
                        http.clone(),
                    ))
                });
                let t_artist_images =
                    s.spawn(|| ArtistImageStore::new(artist_cache_dir, http.clone()));
                let t_cover_cache =
                    s.spawn(|| Arc::new(cover_cache::CoverCache::new(cover_cache_dir)));
                (
                    t_session.join().expect("session store load panicked"),
                    t_lyrics.join().expect("lyrics store load panicked"),
                    t_offline.join().expect("offline store load panicked"),
                    t_rewind.join().expect("rewind store load panicked"),
                    t_catalog.join().expect("catalog store load panicked"),
                    t_embeddings.join().expect("embeddings store load panicked"),
                    t_artist_images
                        .join()
                        .expect("artist image store load panicked"),
                    t_cover_cache.join().expect("cover cache load panicked"),
                )
            });
            let lrclib = lrclib::Lrclib::new(http.clone());
            let lrcred = lrcred::LrcRed::new(http.clone());
            let lyricsplus = lyricsplus::LyricsPlus::new(http.clone());
            let align = align::AlignEngine::new(app_data_dir.clone(), http.clone());

            let discord = DiscordHandle::spawn();
            discord.configure(discord::DiscordConfig::from(&settings));

            let mpris = MprisHandle::spawn(handle.clone());
            let waveforms = WaveformHandle::new(handle.clone(), config_dir.join("waveforms.json"));

            let player = PlayerHandle::spawn(
                handle.clone(),
                discord.clone(),
                mpris.clone(),
                waveforms.clone(),
                settings.volume,
                settings.muted,
                settings.replaygain,
                settings.replaygain_preamp,
                settings.transition_mode,
                settings.fade_seconds as f64,
                // Fixed high-frequency emphasis for the spectrum visualizer.
                24.0,
                settings.audio_device.clone(),
                settings.eq.clone(),
            );

            let session =
                SessionHandle::spawn(handle.clone(), player.clone(), config.clone(), http.clone());

            if let Err(err) = tray::create(app.handle()) {
                log::error!("could not create system tray: {err}");
            }

            app.manage(AppState {
                config,
                player,
                discord,
                mpris,
                waveforms,
                session,
                session_store,
                offline,
                rewind,
                catalog,
                embeddings,
                lyrics,
                lrclib,
                lrcred,
                lyricsplus,
                align,
                artist_images,
                cover_cache,
                http,
            });

            // Persist volume + window size and close the mini player when the
            // main window closes so the mini player isn't left orphaned.
            if let Some(window) = app.get_webview_window("main") {
                let handle = app.handle().clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                        persist_state(&handle);
                        if let Some(mini) = handle.get_webview_window("mini") {
                            let _ = mini.close();
                        }
                        if let Some(spec) = handle.get_webview_window("spectrogram") {
                            let _ = spec.close();
                        }
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::update_settings,
            commands::test_connection,
            commands::get_artists,
            commands::get_artists_page,
            commands::get_albums,
            commands::get_album,
            commands::get_artist,
            commands::get_song,
            commands::get_playlists,
            commands::get_playlist,
            commands::search,
            commands::get_starred,
            commands::get_random_songs,
            commands::get_similar_songs,
            commands::get_lyrics,
            commands::get_rejected_lyrics,
            commands::reject_lyrics_source,
            commands::clear_rejected_lyrics,
            commands::get_local_lyrics,
            commands::list_local_lyrics,
            commands::save_local_lyrics,
            commands::delete_local_lyrics,
            commands::export_lyrics_file,
            commands::import_lyrics_file,
            commands::import_ttml_lyrics,
            commands::save_local_ttml_lyrics,
            commands::export_ttml_file,
            commands::get_align_model_status,
            commands::download_align_model,
            commands::auto_align_lyrics_lines,
            commands::auto_align_lyrics_syllables_debug,
            commands::cancel_alignment,
            commands::player_position_now,
            commands::list_audio_devices,
            commands::get_playback_diagnostics,
            commands::get_genres,
            commands::get_songs,
            commands::search_albums,
            commands::artist_image,
            commands::artist_image_cache_info,
            commands::clear_artist_image_cache,
            commands::get_songs_by_genre,
            commands::get_albums_by_genre,
            commands::create_playlist,
            commands::replace_playlist,
            commands::update_playlist,
            commands::delete_playlist,
            commands::get_cover_art_url,
            commands::get_image_proxy_url,
            commands::get_waveform,
            commands::ensure_waveform,
            commands::get_editor_waveform,
            commands::scrobble,
            commands::record_listen,
            commands::get_rewind,
            commands::clear_listening_history,
            commands::get_for_you_radio,
            commands::sync_catalog_cache,
            commands::catalog_cache_status,
            commands::embedding_status,
            commands::download_embedding_model,
            commands::delete_embedding_model,
            commands::clear_embeddings,
            commands::embed_track,
            commands::embed_batch_tracks,
            commands::cancel_batch_embed,
            commands::set_star,
            commands::set_rating,
            commands::player_load,
            commands::player_play,
            commands::player_pause,
            commands::player_stop,
            commands::player_seek,
            commands::player_set_rate,
            commands::player_set_volume,
            commands::player_set_mute,
            commands::player_preload,
            commands::player_clear_preload,
            commands::player_set_levels_enabled,
            commands::player_set_spectrum_enabled,
            commands::player_set_ui_visible,
            commands::player_set_transition,
            commands::player_fade_out,
            commands::player_set_replaygain,
            commands::player_set_eq,
            commands::player_set_replaygain_auto_album,
            commands::get_player_state,
            commands::get_current_track,
            commands::set_playback_modes,
            commands::updater_supported,
            commands::quit_app,
            commands::show_main,
            commands::toggle_mini_player,
            commands::hide_mini_player,
            commands::open_spectrogram,
            commands::close_spectrogram,
            commands::get_spectrogram,
            commands::emit_ui_command,
            commands::session_create,
            commands::session_join,
            commands::session_join_user,
            commands::session_leave,
            commands::session_get_state,
            commands::session_queue_add,
            commands::session_set_guest_queue,
            commands::session_set_reactions_enabled,
            commands::session_set_private,
            commands::session_kick,
            commands::session_list_rooms,
            commands::session_list_listeners,
            commands::session_transfer_host,
            commands::session_react,
            commands::get_player_session,
            commands::save_player_session,
            commands::clear_player_session,
            commands::download_track,
            commands::cancel_offline_download,
            commands::list_offline_tracks,
            commands::get_offline_track,
            commands::remove_offline_track,
            commands::clear_offline_tracks,
            commands::offline_cache_info,
        ])
        .build(tauri::generate_context!())
        .expect("error while building hush");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            persist_state(app_handle);
        }
    });
}

fn restore_window_state(app: &tauri::AppHandle, settings: &config::Settings) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    // Wayland compositors derive the title-bar icon from the app id/desktop
    // file; set it explicitly so the bundled hush icon is always used.
    if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png")) {
        let _ = window.set_icon(icon);
    }

    if let (Some(width), Some(height)) = (settings.window_width, settings.window_height) {
        let width = width.max(1020) as f64;
        let height = height.max(640) as f64;
        let _ = window.set_size(tauri::LogicalSize::new(width, height));
    }

    if settings.window_maximized {
        let _ = window.maximize();
    }
}

fn persist_state(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };

    let snapshot = state.player.snapshot();
    let mut settings = state.config.get();
    settings.volume = snapshot.volume.clamp(0.0, 1.0);
    settings.muted = snapshot.muted;

    if let Some(window) = app.get_webview_window("main") {
        let maximized = window.is_maximized().unwrap_or(false);
        settings.window_maximized = maximized;

        if !maximized {
            if let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
                let logical = size.to_logical::<f64>(scale);
                if logical.width >= 400.0 && logical.height >= 300.0 {
                    settings.window_width = Some(logical.width.round() as u32);
                    settings.window_height = Some(logical.height.round() as u32);
                }
            }
        }
    }

    let _ = state.config.set(settings);
}

/// Configure the GStreamer runtime.
///
/// On Windows this points GStreamer at the DLLs, plugins, scanner and CA
/// bundle next to `hush.exe`. On Linux the AppImage and `.deb` both use the
/// host's GStreamer; the AppImage only needs to undo plugin/module paths that
/// AppRun and linuxdeploy point inside `$APPDIR`.
fn configure_bundled_gstreamer() {
    #[cfg(target_os = "windows")]
    windows_gstreamer::configure();

    // Use a private per-app registry cache on Linux so the host GStreamer
    // scanner doesn't collide with caches from other apps or versions.
    #[cfg(target_os = "linux")]
    {
        // AppRun's runtime always exports GST_PLUGIN_SYSTEM_PATH[_1_0] as
        // $APPDIR/usr/lib/gstreamer-1.0. linuxdeploy's GStreamer hook may also
        // add GST_PLUGIN_PATH and GST_PLUGIN_SCANNER. The AppImage deliberately
        // ships no GStreamer (scripts/build-appimage.sh strips it), so any of
        // those variables that point inside the AppDir would hide the host's
        // plugins. Drop them so GStreamer uses its compiled-in system paths.
        //
        // GIO_MODULE_DIR/GIO_EXTRA_MODULES are cleared for the same reason:
        // the AppImage must not load GIO modules built against the build
        // host's older glib when GStreamer is using the host's newer glib.
        let appdir = std::env::var_os("APPDIR");
        for var in &[
            "GST_PLUGIN_SYSTEM_PATH_1_0",
            "GST_PLUGIN_SYSTEM_PATH",
            "GST_PLUGIN_PATH_1_0",
            "GST_PLUGIN_PATH",
            "GST_PLUGIN_SCANNER_1_0",
            "GST_PLUGIN_SCANNER",
            "GST_PTP_HELPER_1_0",
            "GST_PTP_HELPER",
            "GIO_MODULE_DIR",
            "GIO_EXTRA_MODULES",
        ] {
            if let Some(val) = std::env::var_os(var) {
                let inside_appdir = appdir
                    .as_ref()
                    .map(|d| std::path::Path::new(&val).starts_with(std::path::Path::new(d)))
                    .unwrap_or(false);
                if inside_appdir {
                    std::env::remove_var(var);
                }
            }
        }

        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
            })
            .unwrap_or_else(std::env::temp_dir)
            .join("hush");
        if std::fs::create_dir_all(&cache).is_ok() {
            let registry = cache.join("gstreamer-registry.bin");
            // If the registry was built by an old AppImage that bundled its
            // own GStreamer, it will reference plugin paths inside the
            // AppImage mount. Delete it so GStreamer rescans host plugins.
            if registry.exists() {
                if let Ok(bytes) = std::fs::read(&registry) {
                    let content = String::from_utf8_lossy(&bytes);
                    if content.contains("/tmp/.mount_") || content.contains("AppDir") {
                        let _ = std::fs::remove_file(&registry);
                    }
                }
            }
            std::env::set_var("GST_REGISTRY", registry);
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_gstreamer {
    use std::path::{Path, PathBuf};

    pub fn configure() {
        let Some(root) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        else {
            return;
        };

        // Only take over when the runtime DLLs are actually bundled next to the
        // executable. Development builds use the system GStreamer install.
        let has_runtime = root.join("gstreamer-1.0-0.dll").is_file()
            || root.join("libgstreamer-1.0-0.dll").is_file();
        let plugins = root.join("lib").join("gstreamer-1.0");
        if !has_runtime || !plugins.is_dir() {
            return;
        }

        // The bundled runtime must be self-contained. Replace any system
        // GStreamer paths instead of appending them: mixing a system install
        // with the MSVC bundle is a common source of silent plugin failures.
        // GStreamer gives the `_1_0` variants precedence over the generic
        // names, so set both.
        std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", &plugins);
        std::env::set_var("GST_PLUGIN_SYSTEM_PATH", &plugins);
        std::env::set_var("GST_PLUGIN_PATH_1_0", &plugins);
        std::env::set_var("GST_PLUGIN_PATH", &plugins);

        let gio_modules = root.join("lib").join("gio").join("modules");
        if gio_modules.is_dir() {
            std::env::set_var("GIO_EXTRA_MODULES", &gio_modules);
        }

        let schemas = root.join("share").join("glib-2.0").join("schemas");
        if schemas.is_dir() {
            std::env::set_var("GSETTINGS_SCHEMA_DIR", &schemas);
        }

        // Use an app-private plugin registry cache. The default Windows cache
        // is shared with every other GStreamer application and can contain
        // plugin paths from a different (or older) installation.
        let cache_dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("app.hush.desktop");
        let _ = std::fs::create_dir_all(&cache_dir);
        let registry = cache_dir.join("gstreamer-registry.bin");
        std::env::set_var("GST_REGISTRY", &registry);

        if std::env::var_os("HUSH_GST_DEBUG").is_some() {
            std::env::set_var("GST_DEBUG", "4");
            std::env::set_var("GST_DEBUG_FILE", cache_dir.join("gstreamer.log"));
        }

        // Prefer a scanner next to the runtime DLLs. Windows resolves the
        // scanner's own DLL imports (gstreamer, glib, VCRUNTIME140) from its
        // directory, which avoids relying on PATH inheritance.
        let scanner = [
            root.join("gst-plugin-scanner.exe"),
            root.join("libexec")
                .join("gstreamer-1.0")
                .join("gst-plugin-scanner.exe"),
        ]
        .into_iter()
        .find(|path| path.is_file());
        if let Some(scanner) = scanner {
            std::env::set_var("GST_PLUGIN_SCANNER_1_0", &scanner);
            std::env::set_var("GST_PLUGIN_SCANNER", &scanner);
        }

        // glib-networking's TLS backends (OpenSSL/GnuTLS) need a CA bundle.
        // The GStreamer runtime ships one under etc/ssl/certs.
        let ca = root
            .join("etc")
            .join("ssl")
            .join("certs")
            .join("ca-certificates.crt");
        if ca.is_file() {
            std::env::set_var("SSL_CERT_FILE", &ca);
        }

        // Make the runtime's directory an explicit DLL search directory too,
        // so plugin DLLs and the scanner find their dependencies even when
        // PATH is unusual.
        set_dll_directory(&root);
        prepend_path("PATH", &root);
    }

    fn set_dll_directory(path: &Path) {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "kernel32")]
        extern "system" {
            fn SetDllDirectoryW(path: *const u16) -> i32;
        }

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            SetDllDirectoryW(wide.as_ptr());
        }
    }

    fn prepend_path(key: &str, value: &Path) {
        let mut paths: Vec<PathBuf> = vec![value.to_path_buf()];
        if let Some(existing) = std::env::var_os(key) {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            std::env::set_var(key, joined);
        }
    }
}

/// Enable WebKitGTK's hardware-accelerated DMABUF renderer by default on Linux.
///
/// WebKit treats an unset `WEBKIT_DISABLE_DMABUF_RENDERER` as "auto", which
/// can silently fall back to the software path on some NVIDIA/Wayland setups.
/// Setting it to `0` explicitly forces the hardware transport when available.
///
/// We always write `0` here (instead of only when unset) so a `=1` inherited
/// from a distro/session profile cannot keep the slow software renderer. On
/// setups where that breaks compositing, `HUSH_SOFTWARE_RENDERING=1` is the
/// supported escape hatch and still disables both DMABUF and compositing.
fn configure_webkitgtk_rendering() {
    #[cfg(target_os = "linux")]
    {
        let software = std::env::var("HUSH_SOFTWARE_RENDERING")
            .ok()
            .map(|value| {
                let v = value.trim().to_ascii_lowercase();
                !v.is_empty() && v != "0" && v != "false" && v != "no"
            })
            .unwrap_or(false);
        if software {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
            return;
        }

        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "0");
    }
}
