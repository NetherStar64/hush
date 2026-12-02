//! Self-updater for `hush-sync`.
//!
//! Polls GitHub Releases for a newer `hush-sync-vX.Y.Z-<os>-<arch>` asset,
//! verifies its optional `.sha256` checksum and executable magic bytes,
//! atomically swaps the running binary, and signals the server to restart
//! once all rooms are idle.

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_REPO: &str = "highimnoah/hush";
const DEFAULT_INTERVAL_SECS: u64 = 6 * 60 * 60;
const MIN_INTERVAL_SECS: u64 = 300;

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone)]
pub struct UpdateConfig {
    pub enabled: bool,
    pub repo: String,
    pub interval: Duration,
}

impl UpdateConfig {
    pub fn from_env() -> Self {
        let enabled = std::env::var("HUSH_SYNC_AUTO_UPDATE")
            .map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false);
        let repo = std::env::var("HUSH_SYNC_UPDATE_REPO")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_REPO.to_string());
        let interval_secs = std::env::var("HUSH_SYNC_UPDATE_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_INTERVAL_SECS)
            .max(MIN_INTERVAL_SECS);
        Self {
            enabled,
            repo,
            interval: Duration::from_secs(interval_secs),
        }
    }
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let stripped = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let core = stripped.split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

fn platform_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("windows", "x86_64") => Some("windows-x86_64.exe"),
        _ => None,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn looks_like_executable(bytes: &[u8]) -> bool {
    if bytes.len() < 64 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        bytes.starts_with(b"\x7fELF")
    }
    #[cfg(target_os = "windows")]
    {
        bytes.starts_with(b"MZ")
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        true
    }
}

/// Check GitHub Releases for a newer binary and atomically replace `current_exe()`.
/// Returns `Ok(Some(new_tag))` if an update was installed and a restart is needed.
pub async fn check_and_install(repo: &str) -> Result<Option<String>, String> {
    let Some(suffix) = platform_suffix() else {
        return Err(format!(
            "auto-update is not supported on {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    };

    let client = reqwest::Client::builder()
        .user_agent(format!("hush-sync/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| format!("http client error: {err}"))?;

    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|err| format!("release check failed: {err}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "release check returned HTTP {}",
            response.status().as_u16()
        ));
    }

    let release: Release = response
        .json()
        .await
        .map_err(|err| format!("invalid release payload: {err}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    if !is_newer(&release.tag_name, CURRENT_VERSION) {
        return Ok(None);
    }

    let expected_name = format!("hush-sync-{}-{suffix}", release.tag_name);
    let Some(asset) = release.assets.iter().find(|a| a.name == expected_name) else {
        return Ok(None);
    };

    let binary = client
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|err| format!("download failed: {err}"))?
        .error_for_status()
        .map_err(|err| format!("download status error: {err}"))?
        .bytes()
        .await
        .map_err(|err| format!("download body error: {err}"))?;

    if !looks_like_executable(&binary) {
        return Err("downloaded asset is not a valid executable".into());
    }

    // Verify optional .sha256 checksum asset when published.
    let sha_name = format!("{expected_name}.sha256");
    if let Some(sha_asset) = release.assets.iter().find(|a| a.name == sha_name) {
        let sha_text = client
            .get(&sha_asset.browser_download_url)
            .send()
            .await
            .map_err(|err| format!("checksum download failed: {err}"))?
            .error_for_status()
            .map_err(|err| format!("checksum status error: {err}"))?
            .text()
            .await
            .map_err(|err| format!("checksum body error: {err}"))?;

        let expected_hash = sha_text
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let actual_hash = sha256_hex(&binary);
        if expected_hash.len() == 64 && expected_hash != actual_hash {
            return Err(format!(
                "checksum mismatch (expected {expected_hash}, got {actual_hash})"
            ));
        }
    }

    let exe_path: PathBuf =
        std::env::current_exe().map_err(|err| format!("cannot resolve current_exe: {err}"))?;
    let parent = exe_path
        .parent()
        .ok_or_else(|| "cannot resolve executable parent directory".to_string())?;
    let tmp_path = parent.join(format!(".hush-sync-update-{}.tmp", std::process::id()));

    std::fs::write(&tmp_path, &binary).map_err(|err| {
        format!(
            "cannot write update to {} (check directory permissions / systemd ReadWritePaths): {err}",
            tmp_path.display()
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        if let Err(err) = std::fs::set_permissions(&tmp_path, perms) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("cannot chmod update binary: {err}"));
        }
    }

    if let Err(err) = std::fs::rename(&tmp_path, &exe_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "cannot replace {} with new binary: {err}",
            exe_path.display()
        ));
    }

    Ok(Some(release.tag_name))
}

/// Replace the current process with the newly installed binary (Unix), or exit
/// cleanly so the service supervisor (systemd / Docker) restarts it.
pub fn restart_self() -> ! {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let err = std::process::Command::new(exe).args(args).exec();
            eprintln!("[hush-sync] exec restart failed: {err}");
        }
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_tags() {
        assert!(is_newer("v0.5.0", "0.4.0"));
        assert!(is_newer("v0.4.1", "0.4.0"));
        assert!(!is_newer("v0.4.0", "0.4.0"));
        assert!(!is_newer("v0.3.9", "0.4.0"));
    }
}
