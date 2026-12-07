pub(super) use futures_util::StreamExt;
pub(super) use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

pub(super) use crate::config::{PublicSettings, RepeatMode, Settings, SettingsUpdate};
pub(super) use crate::discord::DiscordConfig;
pub(super) use crate::embeddings::{BatchEmbedItem, EmbeddingStatus};
pub(super) use crate::error::{HushError, Result};
pub(super) use crate::offline::{OfflineInfo, OfflineTrack};
pub(super) use crate::player::{Command, PlayerSnapshot, TrackInfo};
pub(super) use crate::recommend::{CatalogStatus, ForYouResponse, SessionContext};
pub(super) use crate::server::types::*;
pub(super) use crate::server::{self, AlbumSort, MusicServer};
pub(super) use crate::AppState;

fn build_server(state: &AppState) -> Result<std::sync::Arc<dyn MusicServer>> {
    server::build(&state.config.get(), state.http.clone())
}

fn has_synced(lyrics: &Lyrics) -> bool {
    lyrics
        .synced
        .as_ref()
        .map(|lines| !lines.is_empty())
        .unwrap_or(false)
}

fn has_word_synced(lyrics: &Lyrics) -> bool {
    lyrics
        .synced
        .as_ref()
        .map(|lines| {
            lines
                .iter()
                .any(|line| line.syllables.as_ref().is_some_and(|s| !s.is_empty()))
        })
        .unwrap_or(false)
}

fn has_content(lyrics: &Lyrics) -> bool {
    has_synced(lyrics)
        || lyrics
            .plain
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
}

async fn server_lyrics(state: &AppState, id: &str) -> Result<Lyrics> {
    let mut lyrics = build_server(state)?.lyrics(id).await?;
    if !has_content(&lyrics) {
        lyrics.source = LyricsSource::None;
    }
    Ok(lyrics)
}

async fn lrclib_lyrics(
    state: &AppState,
    id: &str,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lrclib.lyrics(id, meta).await
}

async fn lyricsplus_lyrics(
    state: &AppState,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lyricsplus.fetch(meta).await
}

async fn lrcred_lyrics(
    state: &AppState,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lrcred.fetch(meta).await
}

fn catalog_server_key(settings: &Settings) -> String {
    format!(
        "{}|{}",
        settings.server_url.trim().trim_end_matches('/'),
        settings.username.trim()
    )
}

mod settings;
pub use settings::*;
mod library;
pub use library::*;
mod lyrics_tools;
pub use lyrics_tools::*;
mod history;
pub use history::*;
mod offline;
pub use offline::*;
mod player;
pub use player::*;
mod sessions;
pub use sessions::*;
mod window;
pub use window::*;
mod recommendations;
pub use recommendations::*;
mod embeddings;
pub use embeddings::*;
mod diagnostics;
pub use diagnostics::*;
