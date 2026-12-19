//! On-disk cache for images proxied through the `hushimg://` custom protocol.
//!
//! Subsonic cover art and server-provided artist image URLs are downloaded by
//! Rust so the WebView never sees server credentials or contacts a remote
//! origin. Responses are cached here so re-opening an album (or relaunching the
//! app) does not re-fetch and re-decode the same artwork.
//!
//! Files are content-addressed (SHA-256 of the logical key) and the image type
//! is sniffed from the bytes when serving, so a mislabeled response can never
//! be served as HTML/SVG. The cache is bounded by entry count and total size,
//! evicting the least recently written entries first.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// Hard cap on any single proxied image body (also enforced while streaming).
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 2048;
/// Prune on this many writes rather than after every store.
const PRUNE_EVERY_WRITES: u64 = 64;
/// Re-fetch artwork older than this, so replaced album art is eventually picked
/// up even when the server keeps the same cover id.
const MAX_ENTRY_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Target the cache at 75% of its limits after a prune so it does not churn.
const PRUNE_TARGET_RATIO: f64 = 0.75;

pub struct CoverCache {
    dir: PathBuf,
    writes: AtomicU64,
}

impl CoverCache {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            writes: AtomicU64::new(0),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, key: &str) -> PathBuf {
        let digest = Sha256::digest(key.as_bytes());
        let mut name = String::with_capacity(digest.len() * 2 + 4);
        for byte in digest {
            name.push_str(&format!("{byte:02x}"));
        }
        name.push_str(".img");
        self.dir.join(name)
    }

    /// Read a cached image, returning its bytes and sniffed MIME type.
    pub fn get(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        let path = self.path_for(key);
        let modified = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()?;
        let age = SystemTime::now().duration_since(modified).ok()?;
        if age > MAX_ENTRY_AGE {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        match sniff_image_mime(&bytes) {
            Some(mime) => Some((bytes, mime)),
            None => {
                // Corrupt or unrecognised payload: drop it so it is re-fetched.
                let _ = std::fs::remove_file(self.path_for(key));
                None
            }
        }
    }

    /// Store an image. `key` must already include any namespace (for instance
    /// `cover:600:<id>` or `url:<url>`), and the bytes must be a known image
    /// format. Writes are atomic and best-effort.
    pub fn store(&self, key: &str, bytes: &[u8]) {
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            return;
        }
        if sniff_image_mime(bytes).is_none() {
            return;
        }
        let target = self.path_for(key);
        if target.is_file() {
            return;
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = self.dir.join(format!(
            ".{}.{}.{:x}.tmp",
            std::process::id(),
            target
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("img"),
            nonce
        ));
        if std::fs::write(&tmp, bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        if std::fs::rename(&tmp, &target).is_err() {
            // Another writer won the race, or the filesystem refused the
            // rename; either way the cached copy we already have is fine.
            let _ = std::fs::remove_file(&tmp);
        }
        if self
            .writes
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(PRUNE_EVERY_WRITES)
        {
            self.prune();
        }
    }

    /// Remove least recently written entries until the cache is within budget.
    fn prune(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("img") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let size = metadata.len();
            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
            total = total.saturating_add(size);
            files.push((modified, size, path));
        }
        if files.len() <= MAX_CACHE_ENTRIES && total <= MAX_CACHE_BYTES {
            return;
        }
        let max_bytes = (MAX_CACHE_BYTES as f64 * PRUNE_TARGET_RATIO) as u64;
        let max_entries = (MAX_CACHE_ENTRIES as f64 * PRUNE_TARGET_RATIO) as usize;
        files.sort_by_key(|(modified, _, _)| *modified);
        let mut remaining_entries = files.len();
        for (_, size, path) in files {
            if remaining_entries <= max_entries && total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
                remaining_entries = remaining_entries.saturating_sub(1);
            }
        }
    }
}

/// Detect the image type from magic bytes. Anything unrecognised (including
/// SVG/HTML) is rejected rather than served.
pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        return Some("image/avif");
    }
    if bytes.len() >= 14 && bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("hush-cover-cache-{name}-{}", std::process::id()))
    }

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F'];

    #[test]
    fn sniffs_known_image_formats_and_rejects_others() {
        assert_eq!(sniff_image_mime(JPEG), Some("image/jpeg"));
        assert_eq!(
            sniff_image_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            sniff_image_mime(b"RIFF\x10\0\0\0WEBPVP8 "),
            Some("image/webp")
        );
        assert_eq!(sniff_image_mime(b"GIF89a....."), Some("image/gif"));
        assert_eq!(sniff_image_mime(b"<svg xmlns=\"...\">"), None);
        assert_eq!(sniff_image_mime(b"<html>"), None);
        assert_eq!(sniff_image_mime(b""), None);
    }

    #[test]
    fn stores_and_reads_images_by_key() {
        let dir = temp_dir("roundtrip");
        let cache = CoverCache::new(dir.clone());
        assert!(cache.get("cover:600:abc").is_none());

        cache.store("cover:600:abc", JPEG);
        let (bytes, mime) = cache.get("cover:600:abc").expect("cached image");
        assert_eq!(bytes, JPEG);
        assert_eq!(mime, "image/jpeg");

        // Keys are namespaced: the same id at another size is a separate entry.
        assert!(cache.get("cover:300:abc").is_none());

        // Non-image payloads are refused.
        cache.store("url:https://example.invalid/x", b"<html>");
        assert!(cache.get("url:https://example.invalid/x").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_oversized_payloads() {
        let dir = temp_dir("oversized");
        let cache = CoverCache::new(dir.clone());
        let mut huge = vec![0u8; MAX_IMAGE_BYTES + 1];
        huge[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        cache.store("cover:600:huge", &huge);
        assert!(cache.get("cover:600:huge").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_entries_are_discarded() {
        let dir = temp_dir("corrupt");
        let cache = CoverCache::new(dir.clone());
        cache.store("cover:600:abc", JPEG);
        let path = cache.path_for("cover:600:abc");
        std::fs::write(&path, b"not an image").unwrap();
        assert!(cache.get("cover:600:abc").is_none());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
