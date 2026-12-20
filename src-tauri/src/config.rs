use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{HushError, Result};
use crate::secrets::{KeyringSecretStore, SecretStore, PASSWORD_KEY, RELAY_TOKEN_KEY, TOKEN_KEY};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplayGainMode {
    #[default]
    Off,
    Auto,
    Track,
    Album,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    One,
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransitionMode {
    #[default]
    Gapless,
    Fade,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimelineStyle {
    /// Plain progress bar.
    #[default]
    Normal,
    /// Analysed peak waveform.
    Waveform,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VolumeReadout {
    #[default]
    Percent,
    Db,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtistImageMode {
    Off,
    /// Only use images provided by the music server (`artistImageUrl`).
    Server,
    /// Also fetch missing images from public providers (Deezer, iTunes).
    #[default]
    Auto,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EqFilterType {
    #[default]
    Peak,
    LowShelf,
    HighShelf,
}

impl EqFilterType {
    pub fn gst_nick(self) -> &'static str {
        match self {
            EqFilterType::Peak => "peak",
            EqFilterType::LowShelf => "low-shelf",
            EqFilterType::HighShelf => "high-shelf",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqBand {
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
    #[serde(default)]
    pub filter_type: EqFilterType,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub preamp: f64,
    #[serde(default)]
    pub bands: Vec<EqBand>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EqConfig {
    pub enabled: bool,
    pub active_profile_id: String,
    pub profiles: Vec<EqProfile>,
    /// Per-audio-device profile mapping (`""` = system default).
    pub device_profiles: HashMap<String, String>,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            active_profile_id: "flat".into(),
            profiles: default_eq_profiles(),
            device_profiles: HashMap::new(),
        }
    }
}

impl EqConfig {
    /// Resolve the active EQ profile for the given audio device (`None` = system default).
    pub fn resolve_profile(&self, audio_device: Option<&str>) -> Option<&EqProfile> {
        let device_key = audio_device.unwrap_or("");
        if let Some(mapped_id) = self.device_profiles.get(device_key) {
            if let Some(profile) = self.profiles.iter().find(|p| p.id == *mapped_id) {
                return Some(profile);
            }
        }
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .or_else(|| self.profiles.first())
    }
}

pub fn default_eq_profiles() -> Vec<EqProfile> {
    let freqs = [
        31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
    ];
    let flat_bands = freqs
        .iter()
        .map(|&freq| EqBand {
            freq,
            gain: 0.0,
            q: 1.41,
            filter_type: EqFilterType::Peak,
            enabled: true,
        })
        .collect();

    vec![EqProfile {
        id: "flat".into(),
        name: "Flat".into(),
        preamp: 0.0,
        bands: flat_bands,
    }]
}

/// Persisted application settings. Non-sensitive fields are stored as JSON in
/// the app config directory; credentials (`password` and `token`) are stored
/// exclusively in the OS keyring and omitted from `settings.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    // --- server ---
    pub server_url: String,
    pub username: String,
    /// Plain password (fallback when no token is configured).
    pub password: String,
    /// Subsonic token (`t`) — preferred over password.
    pub token: String,
    /// Salt (`s`) matching the token.
    pub salt: String,
    /// Optional human-friendly server name used in Discord templates.
    pub server_name: String,

    // --- playback ---
    pub replaygain: ReplayGainMode,
    pub replaygain_preamp: f64,
    pub volume: f64,
    pub muted: bool,
    /// Volume readout format: percentage or decibels.
    pub volume_readout: VolumeReadout,
    /// Restore the saved queue and start playing automatically on launch.
    pub resume_playback: bool,
    /// Track boundary behaviour: hard gapless switch or a short fade.
    pub transition_mode: TransitionMode,
    /// Fade length in seconds (1–8) for `transition_mode = "fade"`.
    pub fade_seconds: u32,
    /// Preferred audio output device ID (`None` = system default).
    pub audio_device: Option<String>,
    /// Parametric EQ configuration, profiles, and per-device mappings.
    pub eq: EqConfig,

    // --- discord ---
    pub discord_enabled: bool,
    pub discord_client_id: String,
    pub discord_details: String,
    pub discord_state: String,
    pub discord_large_image: String,
    pub discord_timestamps: bool,
    pub discord_use_cover: bool,

    // --- appearance / misc ---
    /// Seek bar style: plain progress bar or analysed waveform.
    pub timeline_style: TimelineStyle,
    /// Artist artwork: off, server-only, or automatic external fetch.
    pub artist_images: ArtistImageMode,
    /// Show animated waiting dots during mid-song instrumental breaks (intro dots always show).
    pub lyrics_interlude_dots: bool,
    /// Auto-hide the fullscreen top bar and mouse cursor after inactivity.
    pub fullscreen_auto_hide_chrome: bool,
    /// Seconds of inactivity before hiding the fullscreen top bar and cursor (2–15).
    pub fullscreen_auto_hide_seconds: u32,
    /// Wrap the fullscreen artwork and controls in a translucent glass panel.
    pub fullscreen_glass_panel: bool,
    /// Fullscreen ambient backdrop vividness multiplier (0.5–2.0).
    pub ambient_vividness: f64,
    /// Fullscreen ambient backdrop motion speed multiplier (0.25–3.0).
    pub ambient_speed: f64,
    /// Subtle noise dithering overlay on the ambient backdrop to reduce gradient banding.
    pub ambient_dither: bool,
    /// Strength of the ambient backdrop dither overlay (0.0–1.0).
    pub ambient_dither_strength: f64,
    /// Shadow-weighted monochrome film grain overlay on the ambient backdrop (0.0–1.0).
    pub ambient_grain: f64,

    // --- updates ---
    /// Check for a new release shortly after launch.
    pub auto_update: bool,

    // --- listen together ---
    pub session_name: String,
    pub session_relay_url: String,
    /// Optional shared bearer token for `hush-sync`. Stored in the OS keyring
    /// and never written to `settings.json` or returned to the WebView.
    pub session_relay_token: String,
    /// Hide from the server's joinable listener list when not in a session.
    /// Private by default: appearing in a public relay's directory is opt-in.
    pub session_private: bool,

    // --- window state (persisted on exit) ---
    pub window_width: Option<u32>,
    pub window_height: Option<u32>,
    pub window_maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            username: String::new(),
            password: String::new(),
            token: String::new(),
            salt: String::new(),
            server_name: String::new(),

            replaygain: ReplayGainMode::Off,
            replaygain_preamp: 0.0,
            volume: 0.8,
            muted: false,
            volume_readout: VolumeReadout::Percent,
            resume_playback: false,
            transition_mode: TransitionMode::Gapless,
            fade_seconds: 3,
            audio_device: None,
            eq: EqConfig::default(),

            discord_enabled: false,
            discord_client_id: "1573866319844212849".into(),
            discord_details: "{title}".into(),
            discord_state: "by {artist}".into(),
            discord_large_image: "hush".into(),
            discord_timestamps: true,
            discord_use_cover: true,

            timeline_style: TimelineStyle::Normal,
            artist_images: ArtistImageMode::Auto,
            lyrics_interlude_dots: true,
            fullscreen_auto_hide_chrome: true,
            fullscreen_auto_hide_seconds: 4,
            fullscreen_glass_panel: true,
            ambient_vividness: 1.25,
            ambient_speed: 1.5,
            ambient_dither: true,
            ambient_dither_strength: 0.35,
            ambient_grain: 0.15,

            auto_update: true,

            session_name: String::new(),
            session_relay_url: "ws://127.0.0.1:8787".into(),
            session_relay_token: String::new(),
            session_private: true,

            window_width: None,
            window_height: None,
            window_maximized: false,
        }
    }
}

/// Settings safe to expose to the WebView. Credentials stay in the Rust
/// process and are only reported as presence flags.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PublicSettings {
    pub server_url: String,
    pub username: String,
    pub salt: String,
    pub server_name: String,

    pub replaygain: ReplayGainMode,
    pub replaygain_preamp: f64,
    pub volume: f64,
    pub muted: bool,
    pub volume_readout: VolumeReadout,
    pub resume_playback: bool,
    pub transition_mode: TransitionMode,
    pub fade_seconds: u32,
    pub audio_device: Option<String>,
    pub eq: EqConfig,

    pub discord_enabled: bool,
    pub discord_client_id: String,
    pub discord_details: String,
    pub discord_state: String,
    pub discord_large_image: String,
    pub discord_timestamps: bool,
    pub discord_use_cover: bool,

    pub timeline_style: TimelineStyle,
    pub artist_images: ArtistImageMode,
    pub lyrics_interlude_dots: bool,
    pub fullscreen_auto_hide_chrome: bool,
    pub fullscreen_auto_hide_seconds: u32,
    pub fullscreen_glass_panel: bool,
    pub ambient_vividness: f64,
    pub ambient_speed: f64,
    pub ambient_dither: bool,
    pub ambient_dither_strength: f64,
    pub ambient_grain: f64,
    pub auto_update: bool,

    pub session_name: String,
    pub session_relay_url: String,
    pub session_private: bool,

    pub window_width: Option<u32>,
    pub window_height: Option<u32>,
    pub window_maximized: bool,

    pub has_password: bool,
    pub has_token: bool,
    pub has_session_relay_token: bool,
}

impl Default for PublicSettings {
    fn default() -> Self {
        Self::from_settings(&Settings::default())
    }
}

impl PublicSettings {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            server_url: settings.server_url.clone(),
            username: settings.username.clone(),
            salt: settings.salt.clone(),
            server_name: settings.server_name.clone(),
            replaygain: settings.replaygain,
            replaygain_preamp: settings.replaygain_preamp,
            volume: settings.volume,
            muted: settings.muted,
            volume_readout: settings.volume_readout,
            resume_playback: settings.resume_playback,
            transition_mode: settings.transition_mode,
            fade_seconds: settings.fade_seconds,
            audio_device: settings.audio_device.clone(),
            eq: settings.eq.clone(),
            discord_enabled: settings.discord_enabled,
            discord_client_id: settings.discord_client_id.clone(),
            discord_details: settings.discord_details.clone(),
            discord_state: settings.discord_state.clone(),
            discord_large_image: settings.discord_large_image.clone(),
            discord_timestamps: settings.discord_timestamps,
            discord_use_cover: settings.discord_use_cover,
            timeline_style: settings.timeline_style,
            artist_images: settings.artist_images,
            lyrics_interlude_dots: settings.lyrics_interlude_dots,
            fullscreen_auto_hide_chrome: settings.fullscreen_auto_hide_chrome,
            fullscreen_auto_hide_seconds: settings.fullscreen_auto_hide_seconds,
            fullscreen_glass_panel: settings.fullscreen_glass_panel,
            ambient_vividness: settings.ambient_vividness,
            ambient_speed: settings.ambient_speed,
            ambient_dither: settings.ambient_dither,
            ambient_dither_strength: settings.ambient_dither_strength,
            ambient_grain: settings.ambient_grain,
            auto_update: settings.auto_update,
            session_name: settings.session_name.clone(),
            session_relay_url: settings.session_relay_url.clone(),
            session_private: settings.session_private,
            window_width: settings.window_width,
            window_height: settings.window_height,
            window_maximized: settings.window_maximized,
            has_password: settings.has_password(),
            has_token: settings.has_token(),
            has_session_relay_token: settings.has_session_relay_token(),
        }
    }

    /// Copy the public fields onto an internal settings value. Credentials are
    /// left untouched; `SettingsUpdate` applies those separately.
    pub fn apply_to(&self, settings: &mut Settings) {
        settings.server_url = self.server_url.clone();
        settings.username = self.username.clone();
        settings.salt = self.salt.clone();
        settings.server_name = self.server_name.clone();
        settings.replaygain = self.replaygain;
        settings.replaygain_preamp = self.replaygain_preamp;
        settings.volume = self.volume;
        settings.muted = self.muted;
        settings.volume_readout = self.volume_readout;
        settings.resume_playback = self.resume_playback;
        settings.transition_mode = self.transition_mode;
        settings.fade_seconds = self.fade_seconds;
        settings.audio_device = self.audio_device.clone();
        settings.eq = self.eq.clone();
        settings.discord_enabled = self.discord_enabled;
        settings.discord_client_id = self.discord_client_id.clone();
        settings.discord_details = self.discord_details.clone();
        settings.discord_state = self.discord_state.clone();
        settings.discord_large_image = self.discord_large_image.clone();
        settings.discord_timestamps = self.discord_timestamps;
        settings.discord_use_cover = self.discord_use_cover;
        settings.timeline_style = self.timeline_style;
        settings.artist_images = self.artist_images;
        settings.lyrics_interlude_dots = self.lyrics_interlude_dots;
        settings.fullscreen_auto_hide_chrome = self.fullscreen_auto_hide_chrome;
        settings.fullscreen_auto_hide_seconds = self.fullscreen_auto_hide_seconds.clamp(2, 15);
        settings.fullscreen_glass_panel = self.fullscreen_glass_panel;
        settings.ambient_vividness = self.ambient_vividness.clamp(0.5, 2.0);
        settings.ambient_speed = self.ambient_speed.clamp(0.25, 3.0);
        settings.ambient_dither = self.ambient_dither;
        settings.ambient_dither_strength = self.ambient_dither_strength.clamp(0.0, 1.0);
        settings.ambient_grain = self.ambient_grain.clamp(0.0, 1.0);
        settings.auto_update = self.auto_update;
        settings.session_name = self.session_name.clone();
        settings.session_relay_url = self.session_relay_url.clone();
        settings.session_private = self.session_private;
        settings.window_width = self.window_width;
        settings.window_height = self.window_height;
        settings.window_maximized = self.window_maximized;
    }
}

/// Settings update from the frontend. `password`, `token`, and
/// `session_relay_token` are optional so an untouched field keeps the
/// credential already stored in the keyring. Sending an empty string clears
/// that credential.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsUpdate {
    #[serde(flatten)]
    pub settings: PublicSettings,
    pub password: Option<String>,
    pub token: Option<String>,
    pub session_relay_token: Option<String>,
}

impl SettingsUpdate {
    pub fn into_settings(self, mut current: Settings) -> Settings {
        let server_changed = !current.server_url.trim().is_empty()
            && self.settings.server_url.trim() != current.server_url.trim();
        let relay_changed = !current.session_relay_url.trim().is_empty()
            && self.settings.session_relay_url.trim() != current.session_relay_url.trim();
        self.settings.apply_to(&mut current);
        if server_changed {
            // Never carry stored credentials over to a different server URL.
            current.password.clear();
            current.token.clear();
        }
        if relay_changed {
            // Never carry the relay token over to a different relay URL.
            current.session_relay_token.clear();
        }
        if let Some(password) = self.password {
            current.password = password;
        }
        if let Some(token) = self.token {
            current.token = token;
        }
        if let Some(relay_token) = self.session_relay_token {
            current.session_relay_token = relay_token;
        }
        current
    }
}

impl Settings {
    pub fn has_token(&self) -> bool {
        !self.token.trim().is_empty() && !self.salt.trim().is_empty()
    }

    pub fn has_password(&self) -> bool {
        !self.password.is_empty()
    }

    pub fn has_session_relay_token(&self) -> bool {
        !self.session_relay_token.trim().is_empty()
    }

    pub fn is_configured(&self) -> bool {
        !self.server_url.trim().is_empty()
            && !self.username.trim().is_empty()
            && (self.has_token() || self.has_password())
    }

    /// Best-effort host name for display / templates.
    pub fn display_server_name(&self) -> String {
        if !self.server_name.trim().is_empty() {
            return self.server_name.trim().to_string();
        }
        let url = self.server_url.trim();
        let without_scheme = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url);
        let host = without_scheme.split('/').next().unwrap_or(without_scheme);
        if host.is_empty() {
            "Navidrome".to_string()
        } else {
            host.to_string()
        }
    }
}

/// Thread-safe settings store with atomic on-disk persistence and OS keyring
/// storage for sensitive credentials.
pub struct ConfigStore {
    path: PathBuf,
    inner: Mutex<Settings>,
    secrets: Arc<dyn SecretStore>,
}

impl ConfigStore {
    pub fn load(config_dir: PathBuf) -> Self {
        let fallback = Arc::new(crate::secrets::FileSecretStore::new(
            config_dir.join("secrets.json"),
        ));
        let secrets = Arc::new(crate::secrets::FallbackSecretStore::new(
            KeyringSecretStore::default(),
            fallback,
        ));
        Self::load_with_secrets(config_dir, secrets)
    }

    pub fn load_with_secrets(config_dir: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        let path = config_dir.join("settings.json");
        let mut settings = read_settings_file(&path);

        let legacy_password = !settings.password.is_empty();
        let legacy_token = !settings.token.is_empty();
        let legacy_relay_token = !settings.session_relay_token.is_empty();
        let mut migrated_ok = true;

        if legacy_password {
            if let Err(err) = secrets.set(PASSWORD_KEY, &settings.password) {
                log::warn!("could not migrate password to keyring: {err}");
                migrated_ok = false;
            }
        } else {
            match secrets.get(PASSWORD_KEY) {
                Ok(Some(secret)) => settings.password = secret,
                Ok(None) => {}
                Err(err) => log::warn!("could not load password from keyring: {err}"),
            }
        }

        if legacy_token {
            if let Err(err) = secrets.set(TOKEN_KEY, &settings.token) {
                log::warn!("could not migrate token to keyring: {err}");
                migrated_ok = false;
            }
        } else {
            match secrets.get(TOKEN_KEY) {
                Ok(Some(secret)) => settings.token = secret,
                Ok(None) => {}
                Err(err) => log::warn!("could not load token from keyring: {err}"),
            }
        }

        if legacy_relay_token {
            if let Err(err) = secrets.set(RELAY_TOKEN_KEY, &settings.session_relay_token) {
                log::warn!("could not migrate relay token to keyring: {err}");
                migrated_ok = false;
            }
        } else {
            match secrets.get(RELAY_TOKEN_KEY) {
                Ok(Some(secret)) => settings.session_relay_token = secret,
                Ok(None) => {}
                Err(err) => log::warn!("could not load relay token from keyring: {err}"),
            }
        }

        if (legacy_password || legacy_token || legacy_relay_token) && migrated_ok {
            if let Err(err) = write_settings_file(&path, &settings) {
                log::warn!("could not strip migrated credentials from settings.json: {err}");
            }
        }

        Self {
            path,
            inner: Mutex::new(settings),
            secrets,
        }
    }

    pub fn get(&self) -> Settings {
        self.inner
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn set(&self, settings: Settings) -> Result<Settings> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| HushError::Config("Settings lock poisoned.".into()))?;

        let password_changed = settings.password != guard.password;
        let token_changed = settings.token != guard.token;
        let relay_token_changed = settings.session_relay_token != guard.session_relay_token;

        // Persist new credentials first so a keyring failure never deletes the
        // previous credential.
        if password_changed && !settings.password.is_empty() {
            self.secrets.set(PASSWORD_KEY, &settings.password)?;
        }
        if token_changed && !settings.token.is_empty() {
            self.secrets.set(TOKEN_KEY, &settings.token)?;
        }
        if relay_token_changed && !settings.session_relay_token.is_empty() {
            self.secrets
                .set(RELAY_TOKEN_KEY, &settings.session_relay_token)?;
        }
        if password_changed && settings.password.is_empty() {
            self.secrets.delete(PASSWORD_KEY)?;
        }
        if token_changed && settings.token.is_empty() {
            self.secrets.delete(TOKEN_KEY)?;
        }
        if relay_token_changed && settings.session_relay_token.is_empty() {
            self.secrets.delete(RELAY_TOKEN_KEY)?;
        }

        write_settings_file(&self.path, &settings)?;
        *guard = settings.clone();
        Ok(settings)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Read settings, keeping a copy of the old file if it is malformed so a
/// transient write problem cannot silently erase the user's configuration.
fn read_settings_file(path: &Path) -> Settings {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Settings::default(),
        Err(err) => {
            log::warn!("could not read settings.json: {err}");
            return Settings::default();
        }
    };

    match serde_json::from_str::<Settings>(&raw) {
        Ok(settings) => settings,
        Err(err) => {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let backup = path.with_file_name(format!("settings.json.corrupt-{stamp}"));
            if let Err(copy_err) = std::fs::copy(path, &backup) {
                log::warn!("settings.json is invalid ({err}); could not back it up: {copy_err}");
            } else {
                log::warn!(
                    "settings.json is invalid ({err}); backed up to {}",
                    backup.display()
                );
            }
            Settings::default()
        }
    }
}

fn write_settings_file(path: &Path, settings: &Settings) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut value = serde_json::to_value(settings)?;
    if let Some(map) = value.as_object_mut() {
        map.remove("password");
        map.remove("token");
        map.remove("session_relay_token");
    }
    let json = serde_json::to_string_pretty(&value)?;
    let tmp = path.with_extension("json.tmp");
    write_private_file(&tmp, &json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Write a config file with owner-only permissions on Unix. Credentials are
/// kept in the keyring, but a failed migration can leave legacy values in
/// `settings.json`, so the file is never group/world readable.
fn write_private_file(path: &Path, contents: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        // Windows/macOS application config directories live under the user's
        // profile and inherit its per-user DACL; there is no portable mode bit.
        std::fs::write(path, contents)?;
    }
    Ok(())
}

pub fn ensure_config_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(HushError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemorySecretStore {
        entries: Mutex<HashMap<String, String>>,
        fail_writes: bool,
    }

    impl SecretStore for MemorySecretStore {
        fn get(&self, key: &str) -> Result<Option<String>> {
            Ok(self.entries.lock().unwrap().get(key).cloned())
        }

        fn set(&self, key: &str, value: &str) -> Result<()> {
            if self.fail_writes {
                return Err(HushError::Config("keyring unavailable".into()));
            }
            self.entries
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<()> {
            if self.fail_writes {
                return Err(HushError::Config("keyring unavailable".into()));
            }
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hush-config-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn settings_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("private");
        let store =
            ConfigStore::load_with_secrets(dir.clone(), Arc::new(MemorySecretStore::default()));
        store
            .set(Settings {
                username: "alice".into(),
                ..Settings::default()
            })
            .unwrap();

        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "settings.json must not be group/world readable"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn credentials_are_stored_in_secret_store_and_omitted_from_json() {
        let dir = temp_dir("omitted");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = ConfigStore::load_with_secrets(dir.clone(), secrets.clone());

        let settings = Settings {
            server_url: "https://music.example.com".into(),
            username: "alice".into(),
            password: "super-secret-password".into(),
            token: "super-secret-token".into(),
            salt: "abc123".into(),
            ..Settings::default()
        };

        store.set(settings).unwrap();

        let raw = std::fs::read_to_string(store.path()).unwrap();
        assert!(!raw.contains("super-secret-password"));
        assert!(!raw.contains("super-secret-token"));
        assert!(!raw.contains("\"password\""));
        assert!(!raw.contains("\"token\""));
        assert_eq!(
            secrets.get(PASSWORD_KEY).unwrap().as_deref(),
            Some("super-secret-password")
        );
        assert_eq!(
            secrets.get(TOKEN_KEY).unwrap().as_deref(),
            Some("super-secret-token")
        );

        let reloaded = ConfigStore::load_with_secrets(dir.clone(), secrets);
        let loaded = reloaded.get();
        assert_eq!(loaded.password, "super-secret-password");
        assert_eq!(loaded.token, "super-secret-token");
        assert_eq!(loaded.username, "alice");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backs_up_corrupt_settings_before_using_defaults() {
        let dir = temp_dir("corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ definitely not json").unwrap();

        let secrets = Arc::new(MemorySecretStore::default());
        let store = ConfigStore::load_with_secrets(dir.clone(), secrets);
        assert_eq!(store.get().server_url, "");

        let backup = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.corrupt-")
            })
            .expect("corrupt settings backup");
        assert_eq!(
            std::fs::read_to_string(backup.path()).unwrap(),
            "{ definitely not json"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_legacy_plaintext_credentials_on_load() {
        let dir = temp_dir("migrate");
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{
                "serverUrl": "https://music.example.com",
                "username": "bob",
                "password": "legacy-plaintext-password",
                "token": "legacy-plaintext-token",
                "salt": "salt123"
            }"#,
        )
        .unwrap();

        let secrets = Arc::new(MemorySecretStore::default());
        let store = ConfigStore::load_with_secrets(dir.clone(), secrets.clone());
        let loaded = store.get();

        assert_eq!(loaded.password, "legacy-plaintext-password");
        assert_eq!(loaded.token, "legacy-plaintext-token");
        assert_eq!(
            secrets.get(PASSWORD_KEY).unwrap().as_deref(),
            Some("legacy-plaintext-password")
        );
        assert_eq!(
            secrets.get(TOKEN_KEY).unwrap().as_deref(),
            Some("legacy-plaintext-token")
        );

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("legacy-plaintext-password"));
        assert!(!raw.contains("legacy-plaintext-token"));
        assert!(!raw.contains("\"password\""));
        assert!(!raw.contains("\"token\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_credentials_removes_them_from_secret_store() {
        let dir = temp_dir("clear");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = ConfigStore::load_with_secrets(dir.clone(), secrets.clone());

        let mut settings = Settings {
            password: "temp-password".into(),
            ..Settings::default()
        };
        store.set(settings.clone()).unwrap();
        assert!(secrets.get(PASSWORD_KEY).unwrap().is_some());

        settings.password.clear();
        store.set(settings).unwrap();
        assert!(secrets.get(PASSWORD_KEY).unwrap().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keyring_failure_does_not_write_plaintext_to_disk() {
        let dir = temp_dir("fail");
        let secrets = Arc::new(MemorySecretStore {
            entries: Mutex::new(HashMap::new()),
            fail_writes: true,
        });
        let store = ConfigStore::load_with_secrets(dir.clone(), secrets);

        let settings = Settings {
            password: "never-on-disk".into(),
            ..Settings::default()
        };
        assert!(store.set(settings).is_err());
        assert!(!store.path().exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn public_settings_never_serialize_credentials() {
        let settings = Settings {
            password: "secret-password".into(),
            token: "secret-token".into(),
            salt: "salt".into(),
            ..Settings::default()
        };
        let public = PublicSettings::from_settings(&settings);
        let raw = serde_json::to_string(&public).unwrap();
        assert!(!raw.contains("secret-password"));
        assert!(!raw.contains("secret-token"));
        assert!(!raw.contains("\"password\""));
        assert!(!raw.contains("\"token\""));
        assert!(public.has_password);
        assert!(public.has_token);
    }

    #[test]
    fn settings_update_keeps_omitted_credentials() {
        let current = Settings {
            server_url: "https://music.example.com".into(),
            password: "old-password".into(),
            token: "old-token".into(),
            ..Settings::default()
        };
        let update: SettingsUpdate =
            serde_json::from_str(r#"{"serverUrl":"https://music.example.com","username":"alice"}"#)
                .unwrap();
        let next = update.into_settings(current);
        assert_eq!(next.password, "old-password");
        assert_eq!(next.token, "old-token");
        assert_eq!(next.server_url, "https://music.example.com");
        assert_eq!(next.username, "alice");
        assert_eq!(next.volume, Settings::default().volume);
    }

    #[test]
    fn settings_update_clears_credentials_when_server_changes() {
        let current = Settings {
            server_url: "https://music.example.com".into(),
            password: "old-password".into(),
            token: "old-token".into(),
            ..Settings::default()
        };
        let update: SettingsUpdate =
            serde_json::from_str(r#"{"serverUrl":"https://other.example.com","username":"alice"}"#)
                .unwrap();
        let next = update.into_settings(current);
        assert!(next.password.is_empty());
        assert!(next.token.is_empty());
        assert_eq!(next.server_url, "https://other.example.com");
    }

    #[test]
    fn eq_config_resolves_per_device_profile_with_fallback() {
        let mut eq = EqConfig::default();
        eq.profiles.push(EqProfile {
            id: "hd600".into(),
            name: "Sennheiser HD 600".into(),
            preamp: -5.5,
            bands: vec![EqBand {
                freq: 105.0,
                gain: 5.5,
                q: 0.7,
                filter_type: EqFilterType::LowShelf,
                enabled: true,
            }],
        });
        eq.device_profiles.insert("usb-dac".into(), "hd600".into());

        assert_eq!(
            eq.resolve_profile(Some("usb-dac")).map(|p| p.id.as_str()),
            Some("hd600")
        );
        assert_eq!(
            eq.resolve_profile(Some("speakers")).map(|p| p.id.as_str()),
            Some("flat")
        );
        assert_eq!(
            eq.resolve_profile(None).map(|p| p.id.as_str()),
            Some("flat")
        );
    }
}
