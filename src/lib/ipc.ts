import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { sortAlbumSongs } from "./track";
import type {
  AdvancedEvent,
  Album,
  AlignGranularity,
  AlignModelId,
  AlignModelProgress,
  AlignModelStatus,
  AlignPartialLines,
  CredentialsUpdate,
  AlbumDetail,
  Artist,
  ArtistDetail,
  ArtistImageCacheInfo,
  ArtistImageInfo,
  AudioDevice,
  CatalogStatus,
  EditorWaveform,
  EmbedBatchScope,
  EmbeddingBatchProgress,
  EmbeddingModelProgress,
  EmbeddingStatus,
  EqConfig,
  ForYouResponse,
  ForYouSessionContext,
  GainEvent,
  Genre,
  ImportedLyrics,
  ListeningEvent,
  LocalLyrics,
  LocalLyricsSummary,
  OfflineInfo,
  OfflineProgressEvent,
  OfflineTrack,
  LrcLine,
  LrcMeta,
  LyricLine,
  Lyrics,
  LyricsMeta,
  LyricsProvider,
  LyricsSource,
  PersistedPlayerState,
  PlaybackDiagnostics,
  PlaybackStatus,
  PlayerSnapshot,
  Playlist,
  PlaylistDetail,
  PositionEvent,
  PublicListener,
  PublicRoom,
  RepeatMode,
  ReplayGainMode,
  RewindStats,
  SearchResults,
  ServerInfo,
  Settings,
  Song,
  SpectrogramData,
  SpectrogramScale,
  SpectrumEvent,
  StarKind,
  TrackInfo,
  TransitionMode,
  UiCommand,
  WaveformData,
  WaveformEvent,
  SessionQueueAddEvent,
  SessionReactionEvent,
  SessionSnapshot,
  SessionTrack,
} from "./types";

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  updaterSupported: () => invoke<boolean>("updater_supported"),
  updateSettings: (settings: Settings, credentials: CredentialsUpdate = {}) =>
    invoke<Settings>("update_settings", { settings: { ...settings, ...credentials } }),
  testConnection: (settings: Settings, credentials: CredentialsUpdate = {}) =>
    invoke<ServerInfo>("test_connection", {
      settings: { ...settings, ...credentials },
    }),

  getArtists: () => invoke<Artist[]>("get_artists"),
  getArtistsPage: (query: string, size = 100, offset = 0) =>
    invoke<Artist[]>("get_artists_page", { query, size, offset }),
  getAlbums: (sort = "newest", size = 100, offset = 0) =>
    invoke<Album[]>("get_albums", { sort, size, offset }),
  // Album songs are sorted client-side: Navidrome returns them in artist order
  // when an album has no usable track numbers.
  getAlbum: (id: string) =>
    invoke<AlbumDetail>("get_album", { id }).then((detail) => ({
      ...detail,
      songs: sortAlbumSongs(detail.songs),
    })),
  getArtist: (id: string) => invoke<ArtistDetail>("get_artist", { id }),
  getSong: (id: string) => invoke<Song>("get_song", { id }),
  getPlaylists: () => invoke<Playlist[]>("get_playlists"),
  getPlaylist: (id: string) => invoke<PlaylistDetail>("get_playlist", { id }),
  search: (query: string) => invoke<SearchResults>("search", { query }),
  getSongsPage: (query = "", size = 200, offset = 0) =>
    invoke<Song[]>("get_songs", { query, size, offset }),
  searchAlbums: (query: string, size = 120, offset = 0) =>
    invoke<Album[]>("search_albums", { query, size, offset }),
  getStarred: () => invoke<SearchResults>("get_starred"),
  getRandomSongs: (size = 50) =>
    invoke<Song[]>("get_random_songs", { size }),
  getSimilarSongs: (id: string, count = 30) =>
    invoke<Song[]>("get_similar_songs", { id, count }),
  artistImage: (name: string, serverUrl?: string | null) =>
    invoke<ArtistImageInfo | null>("artist_image", {
      name,
      serverUrl: serverUrl ?? null,
    }),
  artistImageCacheInfo: () =>
    invoke<ArtistImageCacheInfo>("artist_image_cache_info"),
  clearArtistImageCache: () =>
    invoke<ArtistImageCacheInfo>("clear_artist_image_cache"),
  getLyrics: (id: string, meta?: LyricsMeta, provider?: LyricsProvider) =>
    invoke<Lyrics>("get_lyrics", {
      id,
      meta: meta ?? null,
      provider: provider ?? null,
    }),
  getRejectedLyrics: (trackId: string) =>
    invoke<LyricsSource[]>("get_rejected_lyrics", { trackId }),
  rejectLyricsSource: (trackId: string, source: LyricsSource) =>
    invoke<LyricsSource[]>("reject_lyrics_source", { trackId, source }),
  clearRejectedLyrics: (trackId: string, source?: LyricsSource | null) =>
    invoke<LyricsSource[]>("clear_rejected_lyrics", {
      trackId,
      source: source ?? null,
    }),
  getLocalLyrics: (trackId: string) =>
    invoke<LocalLyrics | null>("get_local_lyrics", { trackId }),
  listLocalLyrics: () =>
    invoke<LocalLyricsSummary[]>("list_local_lyrics"),
  saveLocalLyrics: (trackId: string, lines: LrcLine[], meta: LrcMeta) =>
    invoke<LocalLyrics>("save_local_lyrics", { trackId, lines, meta }),
  deleteLocalLyrics: (trackId: string) =>
    invoke<void>("delete_local_lyrics", { trackId }),
  exportLyricsFile: (trackId: string, path: string) =>
    invoke<void>("export_lyrics_file", { trackId, path }),
  importLyricsFile: (path: string) =>
    invoke<ImportedLyrics>("import_lyrics_file", { path }),
  importTtmlLyrics: (trackId: string, path: string) =>
    invoke<Lyrics>("import_ttml_lyrics", { trackId, path }),
  saveLocalTtmlLyrics: (trackId: string, lines: LyricLine[], meta: LrcMeta) =>
    invoke<Lyrics>("save_local_ttml_lyrics", { trackId, lines, meta }),
  exportTtmlFile: (trackId: string, path: string) =>
    invoke<void>("export_ttml_file", { trackId, path }),
  getAlignModelStatus: (modelId?: AlignModelId) =>
    invoke<AlignModelStatus>("get_align_model_status", {
      modelId: modelId ?? null,
    }),
  downloadAlignModel: (modelId?: AlignModelId) =>
    invoke<AlignModelStatus>("download_align_model", {
      modelId: modelId ?? null,
    }),
  autoAlignLyricsLines: (
    trackId: string,
    plainLines: string[],
    modelId?: AlignModelId,
    nwRefine?: boolean,
    vocalSeparation?: boolean,
  ) =>
    invoke<LyricLine[]>("auto_align_lyrics_lines", {
      trackId,
      plainLines,
      modelId: modelId ?? null,
      nwRefine: nwRefine ?? null,
      vocalSeparation: vocalSeparation ?? null,
    }),
  autoAlignLyricsSyllablesDebug: (
    trackId: string,
    lines: LyricLine[],
    options?: {
      modelId?: AlignModelId;
      granularity?: AlignGranularity;
      vocalFilter?: boolean;
      vocalSeparation?: boolean;
      nwRefine?: boolean;
    },
  ) =>
    invoke<import("./types").SyllableAlignDebugResult>(
      "auto_align_lyrics_syllables_debug",
      {
        trackId,
        lines,
        modelId: options?.modelId ?? null,
        granularity: options?.granularity ?? null,
        vocalFilter: options?.vocalFilter ?? null,
        vocalSeparation: options?.vocalSeparation ?? null,
        nwRefine: options?.nwRefine ?? null,
      },
    ),
  onAlignModelProgress: (handler: (progress: AlignModelProgress) => void) =>
    listen<AlignModelProgress>("align://model-progress", (event) =>
      handler(event.payload),
    ),
  onAlignPartialLines: (handler: (partial: AlignPartialLines) => void) =>
    listen<AlignPartialLines>("align://partial-lines", (event) =>
      handler(event.payload),
    ),
  cancelAlignment: () => invoke<void>("cancel_alignment"),
  playerPositionNow: () => invoke<number>("player_position_now"),
  getGenres: () => invoke<Genre[]>("get_genres"),
  getSongsByGenre: (genre: string, size = 200, offset = 0) =>
    invoke<Song[]>("get_songs_by_genre", { genre, size, offset }),
  getAlbumsByGenre: (genre: string, size = 50, offset = 0) =>
    invoke<Album[]>("get_albums_by_genre", { genre, size, offset }),
  createPlaylist: (name: string, songIds: string[] = []) =>
    invoke<PlaylistDetail>("create_playlist", { name, songIds }),
  replacePlaylist: (id: string, songIds: string[]) =>
    invoke<PlaylistDetail>("replace_playlist", { id, songIds }),
  updatePlaylist: (
    id: string,
    options: {
      name?: string | null;
      comment?: string | null;
      songIdsToAdd?: string[];
      songIndexesToRemove?: number[];
    } = {},
  ) =>
    invoke<void>("update_playlist", {
      id,
      name: options.name ?? null,
      comment: options.comment ?? null,
      songIdsToAdd: options.songIdsToAdd ?? [],
      songIndexesToRemove: options.songIndexesToRemove ?? [],
    }),
  deletePlaylist: (id: string) => invoke<void>("delete_playlist", { id }),
  getCoverArtUrl: (id: string, size = 600) =>
    invoke<string>("get_cover_art_url", { id, size }),
  getImageProxyUrl: (url: string) =>
    invoke<string>("get_image_proxy_url", { url }),
  getWaveform: (id: string) =>
    invoke<WaveformData | null>("get_waveform", { id }),
  ensureWaveform: (id: string, duration: number) =>
    invoke<WaveformData | null>("ensure_waveform", { id, duration }),
  getEditorWaveform: (id: string) =>
    invoke<EditorWaveform>("get_editor_waveform", { id }),
  scrobble: (id: string, submission: boolean) =>
    invoke<void>("scrobble", { id, submission }),
  recordListen: (event: ListeningEvent) =>
    invoke<void>("record_listen", { event }),
  getRewind: (year?: number | null) =>
    invoke<RewindStats>("get_rewind", { year: year ?? null }),
  clearListeningHistory: () => invoke<void>("clear_listening_history"),
  getForYouRadio: (
    context: ForYouSessionContext,
    forceSync = false,
    useEmbeddings = false,
  ) =>
    invoke<ForYouResponse>("get_for_you_radio", {
      context,
      forceSync,
      useEmbeddings,
    }),
  syncCatalogCache: () => invoke<CatalogStatus>("sync_catalog_cache"),
  catalogCacheStatus: () => invoke<CatalogStatus>("catalog_cache_status"),
  embeddingStatus: () => invoke<EmbeddingStatus>("embedding_status"),
  downloadEmbeddingModel: () =>
    invoke<EmbeddingStatus>("download_embedding_model"),
  deleteEmbeddingModel: () =>
    invoke<EmbeddingStatus>("delete_embedding_model"),
  clearEmbeddings: () => invoke<EmbeddingStatus>("clear_embeddings"),
  embedTrack: (songId: string) => invoke<boolean>("embed_track", { songId }),
  embedBatchTracks: (
    scope: EmbedBatchScope,
    limit = 50,
    offlineOnly = false,
  ) => invoke<number>("embed_batch_tracks", { scope, limit, offlineOnly }),
  cancelBatchEmbed: () => invoke<void>("cancel_batch_embed"),
  setStar: (kind: StarKind, id: string, starred: boolean) =>
    invoke<void>("set_star", { kind, id, starred }),
  setRating: (id: string, rating: number) =>
    invoke<void>("set_rating", { id, rating }),

  playerLoad: (track: TrackInfo, startPosition = 0) =>
    invoke<void>("player_load", { track, startPosition }),
  playerPlay: () => invoke<void>("player_play"),
  playerPause: () => invoke<void>("player_pause"),
  playerStop: () => invoke<void>("player_stop"),
  playerSeek: (position: number) => invoke<void>("player_seek", { position }),
  playerSetRate: (rate: number) => invoke<void>("player_set_rate", { rate }),
  playerSetVolume: (volume: number) =>
    invoke<void>("player_set_volume", { volume }),
  playerSetMute: (muted: boolean) => invoke<void>("player_set_mute", { muted }),
  playerPreload: (track: TrackInfo) =>
    invoke<void>("player_preload", { track }),
  playerClearPreload: () => invoke<void>("player_clear_preload"),
  playerSetSpectrumEnabled: (enabled: boolean) =>
    invoke<void>("player_set_spectrum_enabled", { enabled }),
  playerSetUiVisible: (visible: boolean) =>
    invoke<void>("player_set_ui_visible", { visible }),
  playerSetTransition: (mode: TransitionMode, seconds: number) =>
    invoke<void>("player_set_transition", { mode, seconds }),
  playerFadeOut: (seconds: number, pauseAfter = true) =>
    invoke<void>("player_fade_out", { seconds, pauseAfter }),
  playerSetReplayGain: (mode: ReplayGainMode) =>
    invoke<void>("player_set_replaygain", { mode }),
  playerSetEq: (eq: EqConfig) => invoke<void>("player_set_eq", { eq }),
  playerSetReplayGainAutoAlbum: (album: boolean) =>
    invoke<void>("player_set_replaygain_auto_album", { album }),
  listAudioDevices: () => invoke<AudioDevice[]>("list_audio_devices"),
  playbackDiagnostics: () =>
    invoke<PlaybackDiagnostics>("get_playback_diagnostics"),

  getPlayerState: () => invoke<PlayerSnapshot>("get_player_state"),
  getCurrentTrack: () => invoke<TrackInfo | null>("get_current_track"),
  downloadTrack: (track: TrackInfo) =>
    invoke<OfflineTrack>("download_track", { track }),
  cancelOfflineDownload: (id: string) =>
    invoke<boolean>("cancel_offline_download", { id }),
  listOfflineTracks: () => invoke<OfflineTrack[]>("list_offline_tracks"),
  getOfflineTrack: (id: string) =>
    invoke<OfflineTrack | null>("get_offline_track", { id }),
  removeOfflineTrack: (id: string) =>
    invoke<void>("remove_offline_track", { id }),
  clearOfflineTracks: () => invoke<OfflineInfo>("clear_offline_tracks"),
  offlineCacheInfo: () => invoke<OfflineInfo>("offline_cache_info"),
  getPlayerSession: () =>
    invoke<PersistedPlayerState | null>("get_player_session"),
  savePlayerSession: (session: PersistedPlayerState) =>
    invoke<void>("save_player_session", { session }),
  clearPlayerSession: () => invoke<void>("clear_player_session"),
  setPlaybackModes: (shuffle: boolean, repeat: RepeatMode) =>
    invoke<void>("set_playback_modes", { shuffle, repeat }),

  quitApp: () => invoke<void>("quit_app"),
  showMain: () => invoke<void>("show_main"),
  toggleMiniPlayer: () => invoke<void>("toggle_mini_player"),
  hideMiniPlayer: () => invoke<void>("hide_mini_player"),
  openSpectrogram: (payload: {
    songId: string;
    title?: string | null;
    artist?: string | null;
    duration?: number | null;
  }) =>
    invoke<void>("open_spectrogram", {
      songId: payload.songId,
      title: payload.title ?? null,
      artist: payload.artist ?? null,
      duration: payload.duration ?? null,
    }),
  closeSpectrogram: () => invoke<void>("close_spectrogram"),
  getSpectrogram: (
    id: string,
    duration?: number | null,
    scale: SpectrogramScale = "log",
    fftSize = 4096,
  ) =>
    invoke<SpectrogramData>("get_spectrogram", {
      id,
      duration: duration ?? null,
      scale,
      fftSize,
    }),
  emitUiCommand: (action: string, value: string | null = null) =>
    invoke<void>("emit_ui_command", { action, value }),

  sessionCreate: (isPrivate = false) =>
    invoke<void>("session_create", { isPrivate }),
  sessionJoin: (code: string) => invoke<void>("session_join", { code }),
  sessionJoinUser: (targetId: string) =>
    invoke<void>("session_join_user", { targetId }),
  sessionLeave: () => invoke<void>("session_leave"),
  getSessionState: () => invoke<SessionSnapshot>("session_get_state"),
  sessionQueueAdd: (track: SessionTrack, playNext = false) =>
    invoke<void>("session_queue_add", { track, playNext }),
  sessionSetGuestQueue: (enabled: boolean) =>
    invoke<void>("session_set_guest_queue", { enabled }),
  sessionSetReactionsEnabled: (enabled: boolean) =>
    invoke<void>("session_set_reactions_enabled", { enabled }),
  sessionSetPrivate: (isPrivate: boolean) =>
    invoke<void>("session_set_private", { isPrivate }),
  sessionKick: (id: string) => invoke<void>("session_kick", { id }),
  sessionListRooms: () => invoke<PublicRoom[]>("session_list_rooms"),
  sessionListListeners: () =>
    invoke<PublicListener[]>("session_list_listeners"),
  sessionTransferHost: (to: string) =>
    invoke<void>("session_transfer_host", { to }),
  sessionReact: (emoji: string) => invoke<void>("session_react", { emoji }),
};

export interface PlayerEventHandlers {
  state?: (snapshot: PlayerSnapshot) => void;
  position?: (event: PositionEvent) => void;
  ended?: () => void;
  error?: (message: string) => void;
  gain?: (event: GainEvent) => void;
  track?: (track: TrackInfo | null) => void;
  waveform?: (event: WaveformEvent) => void;
  spectrum?: (event: SpectrumEvent) => void;
  session?: (snapshot: SessionSnapshot) => void;
  sessionQueueAdd?: (event: SessionQueueAddEvent) => void;
  sessionReaction?: (event: SessionReactionEvent) => void;
  command?: (command: UiCommand) => void;
  advanced?: (event: AdvancedEvent) => void;
  offlineProgress?: (event: OfflineProgressEvent) => void;
}

/**
 * Subscribe to all Rust-emitted player events. Returns a cleanup function.
 * Each subscription is guarded against the component unmounting before the
 * async `listen` promise resolves.
 */
export function subscribePlayerEvents(handlers: PlayerEventHandlers): () => void {
  let disposed = false;
  const unlisteners: UnlistenFn[] = [];

  const track = (promise: Promise<UnlistenFn>) => {
    promise
      .then((unlisten) => {
        if (disposed) unlisten();
        else unlisteners.push(unlisten);
      })
      .catch(() => {
        /* event bus unavailable outside Tauri */
      });
  };

  if (handlers.state) {
    track(
      listen<PlayerSnapshot>("player://state", (event) =>
        handlers.state?.(event.payload),
      ),
    );
  }
  if (handlers.position) {
    track(
      listen<PositionEvent>("player://position", (event) =>
        handlers.position?.(event.payload),
      ),
    );
  }
  if (handlers.ended) {
    track(listen("player://ended", () => handlers.ended?.()));
  }
  if (handlers.error) {
    track(
      listen<{ message: string }>("player://error", (event) =>
        handlers.error?.(event.payload.message),
      ),
    );
  }
  if (handlers.gain) {
    track(
      listen<GainEvent>("player://gain", (event) => handlers.gain?.(event.payload)),
    );
  }
  if (handlers.track) {
    track(
      listen<TrackInfo | null>("hush://track", (event) =>
        handlers.track?.(event.payload),
      ),
    );
  }
  if (handlers.waveform) {
    track(
      listen<WaveformEvent>("hush://waveform", (event) =>
        handlers.waveform?.(event.payload),
      ),
    );
  }
  if (handlers.spectrum) {
    track(
      listen<SpectrumEvent>("player://spectrum", (event) =>
        handlers.spectrum?.(event.payload),
      ),
    );
  }
  if (handlers.session) {
    track(
      listen<SessionSnapshot>("hush://session/state", (event) =>
        handlers.session?.(event.payload),
      ),
    );
  }
  if (handlers.sessionQueueAdd) {
    track(
      listen<SessionQueueAddEvent>("hush://session/queue-add", (event) =>
        handlers.sessionQueueAdd?.(event.payload),
      ),
    );
  }
  if (handlers.sessionReaction) {
    track(
      listen<SessionReactionEvent>("hush://session/reaction", (event) =>
        handlers.sessionReaction?.(event.payload),
      ),
    );
  }
  if (handlers.command) {
    track(
      listen<UiCommand>("hush://command", (event) =>
        handlers.command?.(event.payload),
      ),
    );
  }
  if (handlers.advanced) {
    track(
      listen<AdvancedEvent>("player://advanced", (event) =>
        handlers.advanced?.(event.payload),
      ),
    );
  }
  if (handlers.offlineProgress) {
    track(
      listen<OfflineProgressEvent>("offline://progress", (event) =>
        handlers.offlineProgress?.(event.payload),
      ),
    );
  }
  return () => {
    disposed = true;
    for (const unlisten of unlisteners) unlisten();
    unlisteners.length = 0;
  };
}
