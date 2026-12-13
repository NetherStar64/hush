//! Offline track downloads.
//!
//! Files are stored in the app data directory and indexed in `index.json`.
//! The player prefers a downloaded file over the server stream when one exists.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use serde::{Deserialize, Serialize};

use crate::error::{HushError, Result};
use crate::player::TrackInfo;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineTrack {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub format: Option<String>,
    pub bytes: u64,
    pub downloaded_at: u64,
    /// File name inside the offline directory. Internal bookkeeping.
    #[serde(default)]
    pub file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineInfo {
    pub count: u64,
    pub bytes: u64,
}

#[derive(Default, Deserialize)]
struct OfflineIndex {
    #[serde(default)]
    #[allow(dead_code)]
    version: u32,
    #[serde(default)]
    tracks: HashMap<String, OfflineTrack>,
}

#[derive(Serialize)]
struct OfflineIndexRef<'a> {
    version: u32,
    tracks: &'a HashMap<String, OfflineTrack>,
}

/// Disk-backed offline download index. Cheap to clone.
#[derive(Clone)]
pub struct OfflineStore {
    dir: PathBuf,
    tracks: Arc<Mutex<HashMap<String, OfflineTrack>>>,
    active_downloads: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

/// Cancellation handle for one active offline transfer. Dropping it releases
/// the track's active slot so the user can retry immediately.
pub struct OfflineDownload {
    id: String,
    store: OfflineStore,
    cancelled: watch::Receiver<bool>,
}

impl OfflineDownload {
    pub async fn cancelled(&mut self) {
        if !*self.cancelled.borrow() {
            let _ = self.cancelled.changed().await;
        }
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }
}

impl Drop for OfflineDownload {
    fn drop(&mut self) {
        if let Ok(mut active) = self.store.active_downloads.lock() {
            active.remove(&self.id);
        }
    }
}

impl OfflineStore {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let mut tracks = std::fs::read_to_string(dir.join("index.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<OfflineIndex>(&raw).ok())
            .map(|index| index.tracks)
            .unwrap_or_default();
        // Drop entries whose file disappeared outside hush.
        tracks.retain(|_, track| dir.join(&track.file).is_file());
        // Clean up any orphaned `.part` files left behind by interrupted downloads.
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| ext == "part")
                        .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Self {
            dir,
            tracks: Arc::new(Mutex::new(tracks)),
            active_downloads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn start_download(&self, id: &str) -> Result<OfflineDownload> {
        let mut active = self
            .active_downloads
            .lock()
            .map_err(|_| HushError::Other("Offline download lock poisoned.".into()))?;
        if active.contains_key(id) {
            return Err(HushError::Other(
                "This track is already downloading.".into(),
            ));
        }
        let (sender, receiver) = watch::channel(false);
        active.insert(id.to_string(), sender);
        Ok(OfflineDownload {
            id: id.to_string(),
            store: self.clone(),
            cancelled: receiver,
        })
    }

    pub fn cancel_download(&self, id: &str) -> bool {
        self.active_downloads
            .lock()
            .ok()
            .and_then(|active| active.get(id).cloned())
            .is_some_and(|sender| {
                sender.send_replace(true);
                true
            })
    }

    pub fn get(&self, id: &str) -> Option<OfflineTrack> {
        self.tracks
            .lock()
            .ok()
            .and_then(|tracks| tracks.get(id).cloned())
    }

    pub fn list(&self) -> Vec<OfflineTrack> {
        let mut tracks: Vec<_> = self
            .tracks
            .lock()
            .map(|tracks| tracks.values().cloned().collect())
            .unwrap_or_default();
        tracks.sort_by_key(|track| std::cmp::Reverse(track.downloaded_at));
        tracks
    }

    pub fn info(&self) -> OfflineInfo {
        let tracks = match self.tracks.lock() {
            Ok(tracks) => tracks,
            Err(_) => return OfflineInfo::default(),
        };
        OfflineInfo {
            count: tracks.len() as u64,
            bytes: tracks.values().map(|track| track.bytes).sum(),
        }
    }

    pub fn local_path(&self, id: &str) -> Option<PathBuf> {
        let file = self.get(id)?.file;
        let path = self.dir.join(file);
        path.is_file().then_some(path)
    }

    pub fn local_url(&self, id: &str) -> Option<String> {
        let path = self.local_path(id)?;
        url::Url::from_file_path(path)
            .ok()
            .map(|url| url.to_string())
    }

    /// Paths used while streaming a download. Uses a unique `.part` filename
    /// so concurrent downloads for the same track never clobber each other.
    pub fn target_paths(&self, id: &str, extension: &str) -> (PathBuf, PathBuf, String) {
        let file = format!("{}.{}", file_stem(id), sanitize_extension(extension));
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        (
            self.dir.join(format!("{file}.{nonce:x}.part")),
            self.dir.join(&file),
            file,
        )
    }

    /// Atomically move a completed `.part` file into place and record it in
    /// `index.json` while holding the store lock so `clear()` cannot race.
    pub fn commit_from_part(
        &self,
        track: &TrackInfo,
        tmp: &std::path::Path,
        file: String,
        bytes: u64,
    ) -> Result<OfflineTrack> {
        let mut tracks = self
            .tracks
            .lock()
            .map_err(|_| HushError::Other("Offline download store lock poisoned.".into()))?;

        let target = self.dir.join(&file);
        if target.exists() {
            let _ = std::fs::remove_file(&target);
        }
        if let Err(err) = std::fs::rename(tmp, &target) {
            let _ = std::fs::remove_file(tmp);
            return Err(err.into());
        }

        let entry = OfflineTrack {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            cover_art: track.cover_art.clone(),
            duration: track.duration.map(|value| value as f64),
            format: track.format.clone(),
            bytes,
            downloaded_at: now_secs(),
            file,
        };
        let previous = tracks.insert(entry.id.clone(), entry.clone());
        if let Err(err) = self.write_index(&tracks) {
            if let Some(prev) = previous {
                tracks.insert(entry.id.clone(), prev);
            } else {
                tracks.remove(&entry.id);
            }
            let _ = std::fs::remove_file(&target);
            return Err(err);
        }

        if let Some(old_file) = previous
            .filter(|prev| prev.file != entry.file)
            .map(|prev| prev.file)
        {
            let _ = std::fs::remove_file(self.dir.join(old_file));
        }
        Ok(entry)
    }

    pub fn commit(&self, track: &TrackInfo, file: String, bytes: u64) -> Result<OfflineTrack> {
        let mut tracks = self
            .tracks
            .lock()
            .map_err(|_| HushError::Other("Offline download store lock poisoned.".into()))?;

        let entry = OfflineTrack {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            cover_art: track.cover_art.clone(),
            duration: track.duration.map(|value| value as f64),
            format: track.format.clone(),
            bytes,
            downloaded_at: now_secs(),
            file,
        };
        let previous = tracks.insert(entry.id.clone(), entry.clone());
        if let Err(err) = self.write_index(&tracks) {
            if let Some(prev) = previous {
                tracks.insert(entry.id.clone(), prev);
            } else {
                tracks.remove(&entry.id);
            }
            return Err(err);
        }

        if let Some(old_file) = previous
            .filter(|prev| prev.file != entry.file)
            .map(|prev| prev.file)
        {
            let _ = std::fs::remove_file(self.dir.join(old_file));
        }
        Ok(entry)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let mut tracks = self
            .tracks
            .lock()
            .map_err(|_| HushError::Other("Offline download store lock poisoned.".into()))?;
        if let Some(track) = tracks.remove(id) {
            if let Err(err) = self.write_index(&tracks) {
                tracks.insert(id.to_string(), track);
                return Err(err);
            }
            let _ = std::fs::remove_file(self.dir.join(&track.file));
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<OfflineInfo> {
        let before = self.info();
        let mut tracks = self
            .tracks
            .lock()
            .map_err(|_| HushError::Other("Offline download store lock poisoned.".into()))?;
        let empty = HashMap::new();
        self.write_index(&empty)?;
        tracks.clear();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_part = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext == "part")
                    .unwrap_or(false);
                if path.is_file()
                    && !is_part
                    && path
                        .file_name()
                        .map(|name| name != "index.json")
                        .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(before)
    }

    fn write_index(&self, tracks: &HashMap<String, OfflineTrack>) -> Result<()> {
        let index = OfflineIndexRef { version: 1, tracks };
        let json = serde_json::to_string_pretty(&index)?;
        let tmp = self.dir.join("index.json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, self.dir.join("index.json"))?;
        Ok(())
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn file_stem(id: &str) -> String {
    let mut out = String::with_capacity(id.len() * 2);
    for byte in id.as_bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn sanitize_extension(extension: &str) -> String {
    let cleaned: String = extension
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        "audio".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hush-offline-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn track(id: &str) -> TrackInfo {
        TrackInfo {
            id: id.to_string(),
            title: "Song".into(),
            ..TrackInfo::default()
        }
    }

    #[tokio::test]
    async fn download_cancellation_releases_the_track_slot() {
        let dir = temp_dir("cancel");
        let store = OfflineStore::new(dir.clone());
        let mut download = store.start_download("track-1").unwrap();
        assert!(store.start_download("track-1").is_err());
        assert!(store.cancel_download("track-1"));
        download.cancelled().await;
        assert!(download.is_cancelled());
        drop(download);
        assert!(store.start_download("track-1").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stores_and_removes_downloads() {
        let dir = temp_dir("roundtrip");
        let store = OfflineStore::new(dir.clone());
        let (tmp, target, file) = store.target_paths("a/b", "flac");
        std::fs::write(&tmp, b"audio").unwrap();
        std::fs::rename(&tmp, &target).unwrap();
        let entry = store.commit(&track("a/b"), file, 5).unwrap();
        assert_eq!(entry.bytes, 5);
        assert!(store.local_path("a/b").is_some());
        assert_eq!(store.info().count, 1);
        store.remove("a/b").unwrap();
        assert!(store.local_path("a/b").is_none());
        assert_eq!(store.info().count, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_extensions() {
        assert_eq!(sanitize_extension(".MP3"), "mp3");
        assert_eq!(sanitize_extension("../../x"), "x");
        assert_eq!(sanitize_extension(""), "audio");
    }
}
