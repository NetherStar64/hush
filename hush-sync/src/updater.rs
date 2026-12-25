//! Self-updater for `hush-sync`.
//!
//! Polls GitHub Releases for a newer `hush-sync-vX.Y.Z-<os>-<arch>` asset,
//! verifies its **required Minisign signature** (the same key `tauri signer`
//! uses for the desktop app) plus the optional `.sha256` checksum and the
//! executable magic bytes, atomically swaps the running binary, and signals
//! the server to restart once all rooms are idle.

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use futures_util::StreamExt;
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_REPO: &str = "highimnoah/hush";
const DEFAULT_INTERVAL_SECS: u64 = 6 * 60 * 60;
const MIN_INTERVAL_SECS: u64 = 300;

/// Minisign public key for release artifacts (base64 of the `minisign.pub`
/// file, identical to the `plugins.updater.pubkey` in `tauri.conf.json`).
/// Releases are signed with `tauri signer sign --app-version <tag>` by the
/// release workflow; an unsigned or tampered binary is never installed.
const UPDATE_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ0QUU3OUEyODJBNDA0RUMKUldUc0JLU0Nvbm11MUZnL0JjQS9TNW01enFWeXdPVU5PQXRDQ0ZNYWhpanZxU2JKVWhWeklBZVAK";
const MAX_BINARY_BYTES: usize = 200 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const MAX_CHECKSUM_BYTES: usize = 4 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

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

fn base64_decode_text(value: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .map_err(|err| format!("invalid base64 data: {err}"))?;
    String::from_utf8(bytes).map_err(|_| "base64 data is not valid UTF-8".to_string())
}

fn normalize_version(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    match parse_semver(stripped) {
        Some((major, minor, patch)) => format!("{major}.{minor}.{patch}"),
        None => stripped.to_ascii_lowercase(),
    }
}

/// Verify a Minisign signature over `binary` with `public_key_b64`, and require
/// the signature to be bound to `announced_version`.
///
/// The release manifest (GitHub API response) is not signed, so the version in
/// the signed trusted comment is what proves which release the downloaded
/// bytes belong to. `tauri signer sign --app-version` records it.
fn verify_signature_with_key(
    binary: &[u8],
    signature_b64: &str,
    public_key_b64: &str,
    announced_version: &str,
) -> Result<(), String> {
    let public_key = PublicKey::decode(&base64_decode_text(public_key_b64)?)
        .map_err(|err| format!("invalid update public key: {err}"))?;
    let signature = Signature::decode(&base64_decode_text(signature_b64)?)
        .map_err(|err| format!("invalid update signature: {err}"))?;
    public_key
        .verify(binary, &signature, true)
        .map_err(|err| format!("update signature verification failed: {err}"))?;

    // Only read the trusted comment after `verify` succeeded: it is
    // attacker-controlled data until the global signature is validated.
    let signed_version = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .ok_or_else(|| "update signature does not record a version".to_string())?;
    if normalize_version(signed_version) != normalize_version(announced_version) {
        return Err(format!(
            "update signature is for version {signed_version}, not {announced_version}"
        ));
    }
    Ok(())
}

fn verify_signature(
    binary: &[u8],
    signature_b64: &str,
    announced_version: &str,
) -> Result<(), String> {
    verify_signature_with_key(binary, signature_b64, UPDATE_PUBKEY, announced_version)
}

/// Download a URL into memory, refusing bodies larger than `max_bytes` and
/// giving up after [`DOWNLOAD_TIMEOUT`].
async fn download_limited(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("download failed: {err}"))?
        .error_for_status()
        .map_err(|err| format!("download status error: {err}"))?;
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return Err(format!("download exceeds the {max_bytes} byte limit"));
    }

    let mut body = Vec::new();
    let download = async {
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|err| format!("download body error: {err}"))?;
            if body.len() + chunk.len() > max_bytes {
                return Err(format!("download exceeds the {max_bytes} byte limit"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok::<(), String>(())
    };
    match tokio::time::timeout(DOWNLOAD_TIMEOUT, download).await {
        Ok(Ok(())) => Ok(body),
        Ok(Err(err)) => Err(err),
        Err(_) => Err("download timed out".to_string()),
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

    let binary = download_limited(&client, &asset.browser_download_url, MAX_BINARY_BYTES).await?;

    if !looks_like_executable(&binary) {
        return Err("downloaded asset is not a valid executable".into());
    }

    // The signature is the security boundary: it proves the bytes came from the
    // release key, even if the GitHub release or its metadata were tampered
    // with. Refuse to update when it is missing or does not verify.
    let sig_name = format!("{expected_name}.sig");
    let Some(sig_asset) = release.assets.iter().find(|a| a.name == sig_name) else {
        return Err(format!(
            "release {} is missing the required signature asset {sig_name}; refusing to install an unsigned update",
            release.tag_name
        ));
    };
    let signature_bytes = download_limited(
        &client,
        &sig_asset.browser_download_url,
        MAX_SIGNATURE_BYTES,
    )
    .await?;
    let signature = String::from_utf8(signature_bytes)
        .map_err(|_| "update signature is not valid UTF-8".to_string())?;
    verify_signature(&binary, &signature, &release.tag_name)?;

    // Verify the optional .sha256 checksum asset when published.
    let sha_name = format!("{expected_name}.sha256");
    if let Some(sha_asset) = release.assets.iter().find(|a| a.name == sha_name) {
        let sha_bytes =
            download_limited(&client, &sha_asset.browser_download_url, MAX_CHECKSUM_BYTES).await?;
        let sha_text =
            String::from_utf8(sha_bytes).map_err(|_| "checksum is not valid UTF-8".to_string())?;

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
    let tmp_path = parent.join(format!(
        ".hush-sync-update-{}-{:016x}.tmp",
        std::process::id(),
        rand::random::<u64>()
    ));

    let write_res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o755);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(&binary)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "cannot write update to {} (check directory permissions / systemd ReadWritePaths): {err}",
            tmp_path.display()
        ));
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

    // Throwaway key pair generated with `tauri signer generate`, and the
    // signature of the payload `test` made with
    // `tauri signer sign --app-version 2.0.0`.
    const SAMPLE_PUBKEY: &str = "untrusted comment: minisign public key: A49EF4746FA6E6D7\nRWTX5qZvdPSepDGWg2bz8n6ArQnBMwgQK1geVosorcbLzcunD+KJ+cYe";
    const SAMPLE_SIGNATURE: &str = "untrusted comment: signature from tauri secret key\nRUTX5qZvdPSepPF2zsjvP/L/TQtBLRnWRvaq+4omK1UEugtQp/USrGiI1v762sDy3id3aor7bRC9ETyeot6lMHHrWoZ5hjUM1Qc=\ntrusted comment: timestamp:1791649051\tfile:payload\tversion:2.0.0\nDDq2CLOEl5cQmC2eJRHlnZPVViOZsu1CjpPKQoei4A/XBfkDqGO0B+QMrcrHgEQ5qV3mne75tdFWhJpqUXh9AA==";
    // Same payload, signed before the CLI recorded versions.
    const UNVERSIONED_PUBKEY: &str = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const UNVERSIONED_SIGNATURE: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";

    fn encode(value: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(value)
    }

    #[test]
    fn compares_semver_tags() {
        assert!(is_newer("v0.5.0", "0.4.0"));
        assert!(is_newer("v0.4.1", "0.4.0"));
        assert!(!is_newer("v0.4.0", "0.4.0"));
        assert!(!is_newer("v0.3.9", "0.4.0"));
    }

    #[test]
    fn embedded_public_key_decodes() {
        let decoded = base64_decode_text(UPDATE_PUBKEY).expect("embedded key is base64");
        PublicKey::decode(&decoded).expect("embedded key is a valid minisign public key");
    }

    #[test]
    fn accepts_a_valid_signed_release() {
        verify_signature_with_key(
            b"test",
            &encode(SAMPLE_SIGNATURE),
            &encode(SAMPLE_PUBKEY),
            "v2.0.0",
        )
        .expect("valid signature");
        // Version comparison is semver based, so the `v` prefix may be omitted.
        verify_signature_with_key(
            b"test",
            &encode(SAMPLE_SIGNATURE),
            &encode(SAMPLE_PUBKEY),
            "2.0.0",
        )
        .expect("valid signature");
    }

    #[test]
    fn rejects_tampered_binary() {
        let err = verify_signature_with_key(
            b"tampered",
            &encode(SAMPLE_SIGNATURE),
            &encode(SAMPLE_PUBKEY),
            "v2.0.0",
        )
        .expect_err("tampered payload must be rejected");
        assert!(err.contains("verification failed"), "{err}");
    }

    #[test]
    fn rejects_signature_for_another_version() {
        let err = verify_signature_with_key(
            b"test",
            &encode(SAMPLE_SIGNATURE),
            &encode(SAMPLE_PUBKEY),
            "v2.0.1",
        )
        .expect_err("version mismatch must be rejected");
        assert!(err.contains("is for version 2.0.0"), "{err}");
    }

    #[test]
    fn rejects_signatures_without_a_version() {
        let err = verify_signature_with_key(
            b"test",
            &encode(UNVERSIONED_SIGNATURE),
            &encode(UNVERSIONED_PUBKEY),
            "v2.0.0",
        )
        .expect_err("versionless signature must be rejected");
        assert!(err.contains("does not record a version"), "{err}");
    }

    #[test]
    fn rejects_garbage_signatures() {
        assert!(verify_signature_with_key(
            b"test",
            &encode("not a signature"),
            &encode(SAMPLE_PUBKEY),
            "v2.0.0"
        )
        .is_err());
        assert!(verify_signature_with_key(
            b"test",
            "!!!not base64!!!",
            &encode(SAMPLE_PUBKEY),
            "v2.0.0"
        )
        .is_err());
    }

    #[test]
    fn normalizes_versions() {
        assert_eq!(normalize_version("v1.2.3"), "1.2.3");
        assert_eq!(normalize_version("1.2.3"), "1.2.3");
        assert_eq!(normalize_version("V1.2.3"), "1.2.3");
        assert_eq!(normalize_version("nightly"), "nightly");
    }
}
