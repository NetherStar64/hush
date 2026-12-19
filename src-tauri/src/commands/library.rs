use super::*;

// ---------------------------------------------------------------------------
// Library browsing
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_artists(state: State<'_, AppState>) -> Result<Vec<Artist>> {
    build_server(&state)?.artists().await
}

#[tauri::command]
pub async fn get_artists_page(
    state: State<'_, AppState>,
    query: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Artist>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    build_server(&state)?
        .artists_page(
            query,
            size.unwrap_or(100).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn get_albums(
    state: State<'_, AppState>,
    sort: Option<String>,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    let sort = AlbumSort::parse(sort.as_deref().unwrap_or("newest"));
    build_server(&state)?
        .album_list(sort, size.unwrap_or(100), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn get_album(state: State<'_, AppState>, id: String) -> Result<AlbumDetail> {
    build_server(&state)?.album(&id).await
}

#[tauri::command]
pub async fn get_artist(state: State<'_, AppState>, id: String) -> Result<ArtistDetail> {
    build_server(&state)?.artist(&id).await
}

#[tauri::command]
pub async fn get_song(state: State<'_, AppState>, id: String) -> Result<Song> {
    build_server(&state)?.song(&id).await
}

#[tauri::command]
pub async fn get_playlists(state: State<'_, AppState>) -> Result<Vec<Playlist>> {
    build_server(&state)?.playlists().await
}

#[tauri::command]
pub async fn get_playlist(state: State<'_, AppState>, id: String) -> Result<PlaylistDetail> {
    build_server(&state)?.playlist(&id).await
}

#[tauri::command]
pub async fn search(state: State<'_, AppState>, query: String) -> Result<SearchResults> {
    if query.trim().is_empty() {
        return Ok(SearchResults::default());
    }
    build_server(&state)?.search(query.trim()).await
}

#[tauri::command]
pub async fn get_songs(
    state: State<'_, AppState>,
    query: Option<String>,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .songs_page(
            &query.unwrap_or_default(),
            size.unwrap_or(200).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn search_albums(
    state: State<'_, AppState>,
    query: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    build_server(&state)?
        .albums_page(
            &query,
            size.unwrap_or(120).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn get_starred(state: State<'_, AppState>) -> Result<SearchResults> {
    build_server(&state)?.starred().await
}

#[tauri::command]
pub async fn get_random_songs(state: State<'_, AppState>, size: Option<u32>) -> Result<Vec<Song>> {
    build_server(&state)?.random_songs(size.unwrap_or(50)).await
}

#[tauri::command]
pub async fn get_similar_songs(
    state: State<'_, AppState>,
    id: String,
    count: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .similar_songs(&id, count.unwrap_or(30).clamp(1, 100))
        .await
}

#[tauri::command]
pub async fn get_lyrics(
    state: State<'_, AppState>,
    id: String,
    meta: Option<crate::lrclib::LyricsMeta>,
    provider: Option<LyricsProvider>,
) -> Result<Lyrics> {
    let provider = provider.unwrap_or_default();

    // hush's editable local layer wins in automatic mode. Explicitly choosing
    // a provider lets the fullscreen switcher compare providers instead.
    if provider == LyricsProvider::Auto || provider == LyricsProvider::Local {
        if state.lyrics.has_local(&id) {
            let lyrics_store = state.lyrics.clone();
            let id_for_local = id.clone();
            if let Some(local) =
                tauri::async_runtime::spawn_blocking(move || lyrics_store.get_lyrics(&id_for_local))
                    .await
                    .map_err(|err| HushError::Other(err.to_string()))?
            {
                return Ok(local);
            }
        }
        if provider == LyricsProvider::Local {
            return Ok(Lyrics::default());
        }
    }

    match provider {
        LyricsProvider::Local => Ok(Lyrics::default()),
        LyricsProvider::LyricsPlus => {
            if state.lyrics.is_rejected(&id, LyricsSource::LyricsPlus) {
                return Ok(Lyrics::default());
            }
            Ok(lyricsplus_lyrics(&state, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::LrcRed => {
            if state.lyrics.is_rejected(&id, LyricsSource::LrcRed) {
                return Ok(Lyrics::default());
            }
            Ok(lrcred_lyrics(&state, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::Server => {
            if state.lyrics.is_rejected(&id, LyricsSource::Server) {
                return Ok(Lyrics::default());
            }
            server_lyrics(&state, &id).await
        }
        LyricsProvider::Lrclib => {
            if state.lyrics.is_rejected(&id, LyricsSource::Lrclib) {
                return Ok(Lyrics::default());
            }
            Ok(lrclib_lyrics(&state, &id, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::Auto => {
            // Fast path: if LyricsPlus or lrc.red already has a cached word-synced
            // hit, return it immediately without any network delay. Otherwise serve
            // the fast providers (server → LRCLIB) right away; the frontend
            // silently upgrades in the background if LyricsPlus or lrc.red finds
            // word sync.
            if !state.lyrics.is_rejected(&id, LyricsSource::LyricsPlus) {
                if let Some(cached) = meta
                    .as_ref()
                    .and_then(|m| state.lyricsplus.get_cached(m))
                    .filter(has_word_synced)
                {
                    return Ok(cached);
                }
            }
            if !state.lyrics.is_rejected(&id, LyricsSource::LrcRed) {
                if let Some(cached) = meta
                    .as_ref()
                    .and_then(|m| state.lrcred.get_cached(m))
                    .filter(has_word_synced)
                {
                    return Ok(cached);
                }
            }

            let server_rejected = state.lyrics.is_rejected(&id, LyricsSource::Server);
            let lrclib_rejected = state.lyrics.is_rejected(&id, LyricsSource::Lrclib);
            let (server, lrclib) = tokio::join!(
                async {
                    if server_rejected {
                        None
                    } else {
                        server_lyrics(&state, &id).await.ok()
                    }
                },
                async {
                    if lrclib_rejected {
                        None
                    } else {
                        lrclib_lyrics(&state, &id, meta.as_ref()).await
                    }
                }
            );
            if let Some(lyrics) = server.as_ref().filter(|lyrics| has_synced(lyrics)) {
                return Ok(lyrics.clone());
            }
            if let Some(lyrics) = lrclib.as_ref().filter(|lyrics| has_synced(lyrics)) {
                return Ok(lyrics.clone());
            }

            for candidate in [server, lrclib].into_iter().flatten() {
                if has_content(&candidate) {
                    return Ok(candidate);
                }
            }
            Ok(Lyrics::default())
        }
    }
}

#[tauri::command]
pub fn get_rejected_lyrics(state: State<'_, AppState>, track_id: String) -> Vec<LyricsSource> {
    state.lyrics.rejected_sources(&track_id)
}

#[tauri::command]
pub fn reject_lyrics_source(
    state: State<'_, AppState>,
    track_id: String,
    source: LyricsSource,
) -> Result<Vec<LyricsSource>> {
    state.lyrics.reject_source(&track_id, source)
}

#[tauri::command]
pub fn clear_rejected_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    source: Option<LyricsSource>,
) -> Result<Vec<LyricsSource>> {
    state.lyrics.clear_rejected_sources(&track_id, source)
}

#[tauri::command]
pub fn get_local_lyrics(
    state: State<'_, AppState>,
    track_id: String,
) -> Option<crate::lyrics::LocalLyrics> {
    state.lyrics.get(&track_id)
}

#[tauri::command]
pub async fn list_local_lyrics(
    state: State<'_, AppState>,
) -> Result<Vec<crate::lyrics::LocalLyricsSummary>> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.list())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn save_local_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::lyrics::LrcLine>,
    meta: crate::lyrics::LrcMeta,
) -> Result<crate::lyrics::LocalLyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.save(&track_id, &lines, &meta))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn delete_local_lyrics(state: State<'_, AppState>, track_id: String) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.delete(&track_id))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

/// Write a local lyrics file to an arbitrary path (e.g. next to the audio file
/// on a mounted library so Navidrome picks it up on its next scan).
#[tauri::command]
pub async fn export_lyrics_file(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let path = validate_lyrics_write_path(&path, &["lrc", "txt"])?;
        let local = lyrics
            .get(&track_id)
            .ok_or_else(|| HushError::Other("There are no saved lyrics for this track.".into()))?;
        std::fs::write(&path, local.text)?;
        Ok(())
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

/// Read an `.lrc`/`.txt` file from disk and parse it for the editor.
#[tauri::command]
pub async fn import_lyrics_file(path: String) -> Result<crate::lyrics::ImportedLyrics> {
    tauri::async_runtime::spawn_blocking(move || -> Result<crate::lyrics::ImportedLyrics> {
        let path = validate_lyrics_read_path(&path, &["lrc", "txt"], MAX_LYRICS_IMPORT_BYTES)?;
        let text = std::fs::read_to_string(&path)?;
        let parsed = crate::lyrics::parse(&text);
        Ok(crate::lyrics::ImportedLyrics {
            text,
            plain: parsed.plain,
            lines: parsed.lines,
            meta: parsed.meta,
        })
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

/// Import a `.ttml`/`.xml` word-synced lyrics file from disk and save it as the
/// local lyrics override for `track_id`.
#[tauri::command]
pub async fn import_ttml_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<Lyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Lyrics> {
        let path = validate_lyrics_read_path(&path, &["ttml", "xml"], MAX_TTML_IMPORT_BYTES)?;
        let xml = std::fs::read_to_string(&path)?;
        lyrics.save_ttml(&track_id, &xml)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn save_local_ttml_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::server::types::LyricLine>,
    meta: crate::lyrics::LrcMeta,
) -> Result<Lyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Lyrics> {
        let xml = crate::ttml::serialize(&lines, meta.title.as_deref(), meta.artist.as_deref());
        lyrics.save_ttml(&track_id, &xml)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn export_ttml_file(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let path = validate_lyrics_write_path(&path, &["ttml", "xml"])?;
        let xml = lyrics
            .get_ttml_raw(&track_id)
            .ok_or_else(|| HushError::Other("No local TTML lyrics saved for this track.".into()))?;
        std::fs::write(&path, xml)?;
        Ok(())
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn player_position_now(state: State<'_, AppState>) -> Result<f64> {
    let player = state.player.clone();
    tauri::async_runtime::spawn_blocking(move || player.position_now())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn list_audio_devices() -> Result<Vec<crate::player::AudioDevice>> {
    tauri::async_runtime::spawn_blocking(crate::player::list_audio_devices)
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn get_genres(state: State<'_, AppState>) -> Result<Vec<Genre>> {
    build_server(&state)?.genres().await
}

// ---------------------------------------------------------------------------
// User-selected lyrics file paths
//
// Import/export commands receive paths from the WebView's save/open dialogs.
// They are re-validated here (absolute path, expected extension, regular file,
// size cap, no symlinks) so a compromised or injected WebView cannot use these
// commands to read or clobber arbitrary files.
// ---------------------------------------------------------------------------

const MAX_LYRICS_IMPORT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TTML_IMPORT_BYTES: u64 = 4 * 1024 * 1024;

fn has_extension(path: &std::path::Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            allowed
                .iter()
                .any(|allowed| extension.eq_ignore_ascii_case(allowed))
        })
}

fn describe_extensions(allowed: &[&str]) -> String {
    match allowed {
        [] => String::new(),
        [only] => format!(".{only}"),
        [first, second] => format!(".{first} or .{second}"),
        [first, rest @ ..] => format!(".{first} or .{}", rest.join("/.")),
    }
}

fn validate_lyrics_path(raw: &str, allowed: &[&str]) -> Result<std::path::PathBuf> {
    let path = std::path::PathBuf::from(raw.trim());
    if raw.trim().is_empty() {
        return Err(HushError::Other("No lyrics file was selected.".into()));
    }
    if !path.is_absolute() {
        return Err(HushError::Other(
            "The lyrics file path must be absolute.".into(),
        ));
    }
    if !has_extension(&path, allowed) {
        return Err(HushError::Other(format!(
            "Only {} files can be used for lyrics.",
            describe_extensions(allowed)
        )));
    }
    Ok(path)
}

fn validate_lyrics_read_path(
    raw: &str,
    allowed: &[&str],
    max_bytes: u64,
) -> Result<std::path::PathBuf> {
    let path = validate_lyrics_path(raw, allowed)?;
    // `symlink_metadata` rejects symlinks (including links to non-lyrics files).
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_file() {
        return Err(HushError::Other(
            "The selected lyrics file is not a regular file.".into(),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(HushError::Other(format!(
            "The selected lyrics file is larger than {} MB.",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(path)
}

fn validate_lyrics_write_path(raw: &str, allowed: &[&str]) -> Result<std::path::PathBuf> {
    let path = validate_lyrics_path(raw, allowed)?;
    let parent = path
        .parent()
        .ok_or_else(|| HushError::Other("The lyrics file has no parent directory.".into()))?;
    if !parent.is_dir() {
        return Err(HushError::Other(
            "The destination folder does not exist.".into(),
        ));
    }
    if std::fs::symlink_metadata(&path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(HushError::Other(
            "Refusing to write lyrics through a symlink.".into(),
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod lyrics_path_tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hush-lyrics-path-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_relative_paths() {
        assert!(validate_lyrics_read_path("lyrics.lrc", &["lrc"], 1024).is_err());
        assert!(validate_lyrics_read_path("", &["lrc"], 1024).is_err());
    }

    #[test]
    fn rejects_unexpected_extensions() {
        let dir = temp_dir("extensions");
        let path = dir.join("secrets.txt");
        std::fs::write(&path, b"data").unwrap();
        assert!(validate_lyrics_read_path(path.to_str().unwrap(), &["lrc"], 1024).is_err());
        // Case-insensitive matching accepts the expected extension.
        let upper = dir.join("LYRICS.LRC");
        std::fs::write(&upper, b"[00:00.00]hi").unwrap();
        assert!(validate_lyrics_read_path(upper.to_str().unwrap(), &["lrc"], 1024).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_oversized_files() {
        let dir = temp_dir("oversized");
        let path = dir.join("big.lrc");
        std::fs::write(&path, vec![b'a'; 2048]).unwrap();
        assert!(validate_lyrics_read_path(path.to_str().unwrap(), &["lrc"], 1024).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_directories() {
        let dir = temp_dir("directory");
        assert!(validate_lyrics_read_path(dir.to_str().unwrap(), &["lrc"], 4096).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks() {
        let dir = temp_dir("symlink");
        let real = dir.join("real.txt");
        std::fs::write(&real, b"not lyrics").unwrap();
        let link = dir.join("link.lrc");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(validate_lyrics_read_path(link.to_str().unwrap(), &["lrc"], 4096).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_path_requires_an_existing_parent() {
        let dir = temp_dir("write");
        let missing = dir.join("missing").join("x.lrc");
        assert!(validate_lyrics_write_path(missing.to_str().unwrap(), &["lrc"]).is_err());
        let ok = dir.join("ok.lrc");
        assert!(validate_lyrics_write_path(ok.to_str().unwrap(), &["lrc"]).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
