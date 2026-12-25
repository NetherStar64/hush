// Shared types mirroring the Rust DTOs (serde camelCase).

export type ReplayGainMode = "off" | "auto" | "track" | "album";
export type RepeatMode = "off" | "one" | "all";
export type PlaybackStatus = "stopped" | "playing" | "paused";
export type StarKind = "song" | "album";
export type TransitionMode = "gapless" | "fade";
export type TimelineStyle = "normal" | "waveform";
export type VolumeReadout = "percent" | "db";
export type ArtistImageMode = "off" | "server" | "auto";
export type EqFilterType = "peak" | "low-shelf" | "high-shelf";

export interface EqBand {
  freq: number;
  gain: number;
  q: number;
  filterType: EqFilterType;
  enabled: boolean;
}

export interface EqProfile {
  id: string;
  name: string;
  preamp: number;
  bands: EqBand[];
}

export interface EqConfig {
  enabled: boolean;
  activeProfileId: string;
  profiles: EqProfile[];
  /** Map of audio device ID (`""` = System default) -> EqProfile ID. */
  deviceProfiles: Record<string, string>;
}

export interface ArtistImageInfo {
  source: string;
  url: string;
}

export interface ArtistImageCacheInfo {
  bytes: number;
  count: number;
}

export interface ReplayGainTags {
  trackGain?: number;
  albumGain?: number;
  trackPeak?: number;
  albumPeak?: number;
  baseGain?: number;
  fallbackGain?: number;
}

export interface ContributorArtist {
  id?: string;
  name: string;
}

export interface Contributor {
  role: string;
  subRole?: string;
  artist: ContributorArtist;
}

export interface RecordLabel {
  name: string;
}

export interface ItemDate {
  year?: number;
  month?: number;
  day?: number;
}

export interface DiscTitle {
  disc: number;
  title: string;
}

export interface Song {
  id: string;
  title: string;
  artist?: string;
  album?: string;
  albumArtist?: string;
  albumId?: string;
  artistId?: string;
  coverArt?: string;
  duration?: number;
  track?: number;
  discNumber?: number;
  year?: number;
  genre?: string;
  suffix?: string;
  contentType?: string;
  bitRate?: number;
  bitDepth?: number;
  samplingRate?: number;
  channelCount?: number;
  size?: number;
  starred?: string;
  /** OpenSubsonic user rating: 1-5 stars (absent when unrated). */
  userRating?: number;
  playCount?: number;
  /** OpenSubsonic/Navidrome explicit content status: "explicit" | "clean" | "". */
  explicitStatus?: string;
  replayGain?: ReplayGainTags;
  contributors?: Contributor[];
  displayComposer?: string;
  bpm?: number;
  comment?: string;
  musicBrainzId?: string;
  isrc?: string[];
  path?: string;
  mediaType?: string;
  /** Stable identity for one occurrence in the play queue. */
  queueId?: string;
}

export interface ListeningEvent {
  songId: string;
  title: string;
  artist: string;
  album: string;
  albumId: string;
  artistId: string;
  coverArt: string;
  genre: string;
  playedMs: number;
  durationMs?: number;
  listenTogetherGuest?: boolean;
  at: number;
  year: number;
  month: number;
  day: number;
  hour: number;
  weekday: number;
}

export type ForYouMode = "forYou" | "familiar" | "discovery" | "rediscover";

export interface ForYouSessionContext {
  mode: ForYouMode;
  limit?: number;
  excludeSongIds?: string[];
  recentSongIds?: string[];
  skippedSongIds?: string[];
  likedSongIds?: string[];
  localHour?: number;
  seedOffset?: number;
}

export interface RecommendedTrack {
  song: Song;
  reason: string;
  score: number;
}

export interface ForYouResponse {
  mode: ForYouMode;
  tracks: RecommendedTrack[];
  catalogSize: number;
  syncedAt: number;
  subtitle: string;
}

export interface CatalogStatus {
  catalogSize: number;
  syncedAt: number;
  stale: boolean;
}

export type EmbedBatchScope = "coldStart" | "played" | "smartSample" | "offline";

export interface EmbeddingStatus {
  modelReady: boolean;
  modelSizeBytes: number;
  embeddedCount: number;
  batchRunning: boolean;
}

export interface EmbeddingModelProgress {
  downloaded: number;
  total: number | null;
  stage: string;
}

export interface EmbeddingBatchProgress {
  done: number;
  total: number;
  embedded: number;
  skipped: number;
  failed: number;
  currentTitle: string;
  running: boolean;
}

export interface RewindTrack {
  id: string;
  title: string;
  artist: string;
  album: string;
  albumId: string;
  artistId: string;
  coverArt: string;
  genre: string;
  plays: number;
  ms: number;
}

export interface RewindArtist {
  name: string;
  id: string;
  coverArt: string;
  plays: number;
  ms: number;
}

export interface RewindAlbum {
  id: string;
  name: string;
  artist: string;
  coverArt: string;
  plays: number;
  ms: number;
}

export interface RewindGenre {
  name: string;
  plays: number;
  ms: number;
}

export interface RewindDay {
  date: string;
  ms: number;
  plays: number;
}

export interface RewindStats {
  year: number;
  availableYears: number[];
  totalMs: number;
  totalPlays: number;
  uniqueTracks: number;
  uniqueArtists: number;
  uniqueAlbums: number;
  newArtists: number;
  hasPriorHistory: boolean;
  topTracks: RewindTrack[];
  topArtists: RewindArtist[];
  topAlbums: RewindAlbum[];
  topGenres: RewindGenre[];
  genreTotalMs: number;
  months: number[];
  hours: number[];
  weekdays: number[];
  busiestDay: RewindDay | null;
  longestStreak: number;
  daysListened: number;
  firstPlayAt: number | null;
  lastPlayAt: number | null;
}

export interface Album {
  id: string;
  name: string;
  artist?: string;
  artistId?: string;
  coverArt?: string;
  songCount?: number;
  duration?: number;
  year?: number;
  genre?: string;
  created?: string;
  starred?: string;
  /** OpenSubsonic user rating: 1-5 stars (absent when unrated). */
  userRating?: number;
  explicitStatus?: string;
  version?: string;
  releaseTypes?: string[];
  recordLabels?: RecordLabel[];
  catalogNumber?: string;
  musicBrainzId?: string;
  releaseDate?: ItemDate;
  originalReleaseDate?: ItemDate;
  isCompilation?: boolean;
  discTitles?: DiscTitle[];
  moods?: string[];
}

export interface Genre {
  value: string;
  songCount?: number;
  albumCount?: number;
}

export interface Artist {
  id: string;
  name: string;
  albumCount?: number;
  coverArt?: string;
  artistImageUrl?: string;
  starred?: string;
  /** OpenSubsonic user rating: 1-5 stars (absent when unrated). */
  userRating?: number;
}

export interface AlbumDetail {
  album: Album;
  songs: Song[];
}

export interface ArtistDetail {
  artist: Artist;
  albums: Album[];
}

export interface Playlist {
  id: string;
  name: string;
  comment?: string;
  owner?: string;
  songCount?: number;
  duration?: number;
  coverArt?: string;
  created?: string;
  changed?: string;
}

export interface PlaylistDetail {
  playlist: Playlist;
  songs: Song[];
}

export interface SearchResults {
  artists: Artist[];
  albums: Album[];
  songs: Song[];
}

export interface LyricSyllable {
  startMs: number;
  endMs: number;
  text: string;
  isBackground?: boolean;
}

export interface LyricLine {
  startMs: number;
  endMs?: number;
  text: string;
  syllables?: LyricSyllable[];
  background?: LyricSyllable[];
  oppositeAligned?: boolean;
  isBackground?: boolean;
}

export type LyricsSource =
  | "none"
  | "local"
  | "lyricsplus"
  | "lrcred"
  | "lrclib"
  | "server";

/** Which lyrics provider to request. `auto` follows the app preference order. */
export type LyricsProvider =
  | "auto"
  | "local"
  | "lyricsplus"
  | "lrcred"
  | "server"
  | "lrclib";

export interface LyricsMeta {
  title?: string | null;
  artist?: string | null;
  album?: string | null;
  duration?: number | null;
  isrc?: string[] | null;
}

export interface Lyrics {
  plain: string | null;
  synced: LyricLine[] | null;
  title: string | null;
  artist: string | null;
  album: string | null;
  source: LyricsSource;
  /** Attribution URL linking back to the lyrics provider (e.g. lrc.red). */
  sourceUrl?: string | null;
  songWriters?: string[];
  /** True when timestamps were generated locally by the ML forced aligner. */
  mlSynced?: boolean;
}

export interface LrcLine {
  startMs: number | null;
  text: string;
}

export interface LrcMeta {
  title: string | null;
  artist: string | null;
  album: string | null;
  durationMs: number | null;
}

export interface LocalLyrics {
  trackId: string;
  text: string;
  plain: string | null;
  synced: LyricLine[] | null;
  lines: LrcLine[];
  meta: LrcMeta;
  updatedMs: number | null;
}

export interface LocalLyricsSummary {
  trackId: string;
  title: string | null;
  artist: string | null;
  album: string | null;
  updatedMs: number | null;
  synced: boolean;
  lineCount: number;
}

export interface ImportedLyrics {
  text: string;
  plain: string | null;
  lines: LrcLine[];
  meta: LrcMeta;
}

export interface ServerInfo {
  version: string;
  kind?: string;
  name?: string;
}

export interface AudioDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface CodecAvailability {
  format: string;
  available: boolean;
}

export interface PlaybackDiagnostics {
  gstreamerInitialized: boolean;
  playbackPipelineAvailable: boolean;
  audioSinkAvailable: boolean;
  codecs: CodecAvailability[];
}

export interface Settings {
  serverUrl: string;
  username: string;
  salt: string;
  serverName: string;
  hasPassword: boolean;
  hasToken: boolean;
  hasSessionRelayToken: boolean;
  replaygain: ReplayGainMode;
  replaygainPreamp: number;
  volume: number;
  muted: boolean;
  volumeReadout: VolumeReadout;
  resumePlayback: boolean;
  transitionMode: TransitionMode;
  fadeSeconds: number;
  timelineStyle: TimelineStyle;
  audioDevice?: string | null;
  eq?: EqConfig;
  discordEnabled: boolean;
  discordClientId: string;
  discordDetails: string;
  discordState: string;
  discordLargeImage: string;
  discordTimestamps: boolean;
  discordUseCover: boolean;
  artistImages: ArtistImageMode;
  lyricsInterludeDots: boolean;
  fullscreenAutoHideChrome: boolean;
  fullscreenAutoHideSeconds: number;
  fullscreenGlassPanel: boolean;
  ambientVividness: number;
  ambientSpeed: number;
  ambientDither: boolean;
  ambientDitherStrength: number;
  ambientGrain: number;
  autoUpdate: boolean;
  sessionName: string;
  sessionRelayUrl: string;
  sessionPrivate: boolean;
  windowWidth?: number | null;
  windowHeight?: number | null;
  windowMaximized?: boolean;
}


export interface CredentialsUpdate {
  password?: string;
  token?: string;
  sessionRelayToken?: string;
}

/** Form-local settings with editable credential fields (never populated from the backend). */
export interface SettingsForm extends Settings {
  password: string;
  token: string;
  sessionRelayToken: string;
}
export interface TrackInfo {
  id: string;
  title: string;
  artist?: string;
  artistId?: string;
  album?: string;
  albumId?: string;
  albumArtist?: string;
  coverArt?: string;
  coverUrl?: string;
  server?: string;
  duration?: number;
  format?: string;
  bitRate?: number;
  bitDepth?: number;
  samplingRate?: number;
  channelCount?: number;
  explicitStatus?: string;
  isrc?: string[];
}


export interface OfflineTrack {
  id: string;
  title: string;
  artist?: string | null;
  album?: string | null;
  coverArt?: string | null;
  duration?: number | null;
  format?: string | null;
  bytes: number;
  downloadedAt: number;
}

export interface OfflineInfo {
  count: number;
  bytes: number;
}

export interface OfflineProgressEvent {
  trackId: string;
  downloaded: number;
  total: number;
}
export interface PlayerSnapshot {
  status: PlaybackStatus;
  position: number;
  duration: number;
  volume: number;
  muted: boolean;
  replaygain: ReplayGainMode;
  buffering: boolean;
  track: TrackInfo | null;
}

export interface PersistedPlayerState {
  queue: Song[];
  baseQueue: Song[];
  currentIndex: number;
  position: number;
  shuffle: boolean;
  repeat: RepeatMode;
  savedAt: number;
}

export interface PositionEvent {
  position: number;
  duration: number;
}

export interface GainEvent {
  applied: number | null;
  mode: ReplayGainMode;
  effective?: ReplayGainMode;
}

export interface WaveformData {
  peaks: number[];
  complete: boolean;
}

export interface EditorWaveform {
  hopMs: number;
  peaks: number[];
}

export type AlignModelId = "whisper-base" | "whisper-small";
export type AlignGranularity = "syllables" | "words";
export type AlignSyncMode = "lines" | "words" | "syllables";

export interface AlignModelStatus {
  modelId: AlignModelId;
  ready: boolean;
  sizeBytes: number;
  modelName: string;
}

export interface AlignModelProgress {
  modelId: AlignModelId;
  downloaded: number;
  total: number | null;
  stage: string;
  detail?: string | null;
}

export interface AlignBlockTrace {
  blockIndex: number;
  lineStart: number;
  lineEnd: number;
  preview: string;
  assignedChunk: number;
  chunkStartMs: number;
  chunkEndMs: number;
  score: number;
  runnerUpChunk?: number | null;
  runnerUpScore?: number | null;
  skippedChunksBefore: number;
}

export interface AlignDiagnostics {
  algorithm: string;
  numChunks: number;
  numBlocks: number;
  encodeMs: number;
  dpMs: number;
  dtwMs: number;
  chunkLineCounts: number[];
  blocks: AlignBlockTrace[];
  scoreMatrix?: (number | null)[][];
}

export interface AlignPartialLines {
  trackId: string;
  modelId: AlignModelId;
  lines: LyricLine[];
  committedCount: number;
}

export interface AlignedSyllableDebug {
  text: string;
  startMs: number;
  endMs: number;
  confidence: number;
  regularized: boolean;
}

export interface AlignedLineDebug {
  lineIndex: number;
  text: string;
  startMs: number;
  endMs: number;
  windowStartMs: number;
  windowEndMs: number;
  greedyTranscript: string;
  meanConfidence: number;
  vocalActivity: number[];
  syllables: AlignedSyllableDebug[];
}

export interface SyllableAlignDebugResult {
  modelId: AlignModelId;
  modelName: string;
  vocalFilter: boolean;
  nwRefine: boolean;
  granularity: AlignGranularity;
  hopMs: number;
  durationMs: number;
  elapsedMs: number;
  meanConfidence: number;
  regularizedCount: number;
  lines: AlignedLineDebug[];
  alignedLines: LyricLine[];
  diagnostics?: AlignDiagnostics | null;
}

export interface WaveformEvent {
  trackId: string;
  peaks: number[];
  complete: boolean;
}

export interface SpectrumEvent {
  bands: number[];
  detailed?: number[];
  analyzer?: number[];
}

export interface AdvancedEvent {
  trackId: string;
}

export type SessionRole = "none" | "host" | "guest";
export type SyncStatus = "idle" | "synced" | "drifting" | "disconnected";

export interface SessionMember {
  id: string;
  name: string;
  isHost: boolean;
}

export interface SessionTrack {
  id: string;
  title: string;
  artist: string;
  album: string;
  coverArt?: string | null;
  duration: number;
}

export interface PublicRoom {
  code: string;
  hostName: string;
  memberCount: number;
  track?: SessionTrack | null;
  playing: boolean;
}

export interface PublicListener {
  id: string;
  name: string;
  track?: SessionTrack | null;
  playing: boolean;
  roomCode?: string | null;
  memberCount: number;
}

export interface SessionSnapshot {
  role: SessionRole;
  selfId?: string | null;
  code?: string | null;
  name: string;
  relayUrl: string;
  hostId?: string | null;
  members: SessionMember[];
  connected: boolean;
  sync: SyncStatus;
  driftMs?: number | null;
  nowPlaying?: SessionTrack | null;
  playing: boolean;
  guestQueueEnabled?: boolean;
  reactionsEnabled?: boolean;
  isPrivate?: boolean;
  localPaused?: boolean;
  error?: string | null;
}

export interface SessionQueueAddEvent {
  fromId: string;
  fromName: string;
  track: SessionTrack;
  playNext: boolean;
  applyToLocalQueue: boolean;
  isSelf: boolean;
}

export interface SessionReactionEvent {
  fromId: string;
  fromName: string;
  emoji: string;
}

export interface UiCommand {
  action: string;
  value?: string;
}

export type SpectrogramScale = "log" | "linear";

export interface SpectrogramData {
  scale: SpectrogramScale;
  fftSize: number;
  width: number;
  height: number;
  sampleRate: number;
  channels: number;
  duration: number;
  minFreq: number;
  maxFreq: number;
  minDb: number;
  maxDb: number;
  dataBase64: string;
}

export interface SpectrogramTrackPayload {
  songId: string;
  title?: string | null;
  artist?: string | null;
  duration?: number | null;
}


