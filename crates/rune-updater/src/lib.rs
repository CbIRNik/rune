pub mod apply;
pub mod cache;
pub mod error;
pub mod manifest;
pub mod semver;

use std::{
    fs::File,
    future::Future,
    io::Write,
    path::Path,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    error::UpdaterError,
    manifest::{
        DEFAULT_MANIFEST_URL, MAX_MANIFEST_BYTES, ReleaseArtifact, ReleaseManifest,
        TrustedReleaseKey,
    },
};

/// Hybrid delivery preference (`ARCHITECTURE.md §11.2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSourceMode {
    /// Check & download from GitHub HTTPS first; automatically fall back to P2P nodes/peers if unavailable.
    #[default]
    HybridGithubFirst,
    /// Prefer P2P (`iroh` peers + `rune-node` mirrors) first; fall back to GitHub HTTPS if no seeder has it.
    P2pFirst,
    /// Strict privacy mode: ONLY check & download via P2P (`iroh` peers + connected `rune-node` mirrors), zero GitHub requests.
    P2pOnly,
    /// HTTPS only (GitHub or custom mirror), still enforcing Ed25519 + BLAKE3 + SHA-256 verification.
    GithubOnly,
    /// Disable update checks completely.
    Disabled,
}

/// Persistent local update preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    pub mode: UpdateSourceMode,
    pub auto_check: bool,
    /// Voluntarily seed locally cached, signature-verified updates to friends over `iroh` P2P.
    pub seed_updates_p2p: bool,
    /// Optional custom HTTPS mirror URL for `latest.json` (defaults to official GitHub Releases).
    pub custom_manifest_url: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            mode: UpdateSourceMode::HybridGithubFirst,
            auto_check: true,
            seed_updates_p2p: true,
            custom_manifest_url: None,
        }
    }
}

impl UpdateSettings {
    pub fn effective_manifest_url(&self) -> &str {
        self.custom_manifest_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_MANIFEST_URL)
    }
}

/// Delivery channel that actually supplied the verified manifest or artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateDeliveryChannel {
    GithubHttps,
    CustomHttps,
    NodeMirrorP2p,
    PeerP2p,
    LocalCache,
}

/// Progress update emitted while streaming/verifying a release artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub verified_chunks: usize,
    pub total_chunks: usize,
    pub channel: UpdateDeliveryChannel,
}

fn validate_updater_url(raw: &str) -> Result<reqwest::Url, UpdaterError> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|e| UpdaterError::Network(format!("invalid updater URL: {e}")))?;
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" => {
            // Allow plain HTTP strictly for loopback test/local mirrors or explicit IP/Tailnet hosts
            // only if needed; public hostnames must use HTTPS (artifacts are still Ed25519+BLAKE3 verified).
            let host = parsed.host_str().unwrap_or_default();
            let is_local_or_ip = host == "127.0.0.1"
                || host == "localhost"
                || host == "::1"
                || host.parse::<std::net::IpAddr>().is_ok();
            if is_local_or_ip {
                Ok(parsed)
            } else {
                Err(UpdaterError::Network(
                    "refusing insecure non-HTTPS updater URL for remote hostname".into(),
                ))
            }
        }
        other => Err(UpdaterError::Network(format!(
            "unsupported updater URL scheme: {other}"
        ))),
    }
}

/// Fetches and cryptographically verifies `latest.json` over HTTPS with strict size cap.
pub async fn fetch_manifest_http(
    http: &reqwest::Client,
    url: &str,
    trusted_keys: &[TrustedReleaseKey],
) -> Result<ReleaseManifest, UpdaterError> {
    let validated = validate_updater_url(url)?;
    let mut resp = http
        .get(validated)
        .timeout(Duration::from_secs(6))
        .header("User-Agent", format!("rune-updater/{}", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| UpdaterError::Network(format!("manifest fetch failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(UpdaterError::Network(format!(
            "manifest HTTP {} from {url}",
            resp.status()
        )));
    }
    if let Some(cl) = resp.content_length()
        && cl > MAX_MANIFEST_BYTES as u64
    {
        return Err(UpdaterError::InvalidManifest(
            "manifest exceeds maximum allowed size".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(16 * 1024);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdaterError::Network(format!("manifest read failed: {e}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_MANIFEST_BYTES {
            return Err(UpdaterError::InvalidManifest(
                "manifest exceeds maximum allowed size".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let manifest: ReleaseManifest = serde_json::from_slice(&bytes)
        .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;
    manifest.verify_signature(trusted_keys)?;
    Ok(manifest)
}

/// Streams a release artifact over HTTPS directly to `dest_part_path`, checking `size_bytes`,
/// every chunk's BLAKE3 (as chunks complete), full BLAKE3, and full SHA-256 on the fly.
pub async fn download_artifact_http<F>(
    http: &reqwest::Client,
    artifact: &ReleaseArtifact,
    dest_part_path: &Path,
    channel: UpdateDeliveryChannel,
    mut on_progress: F,
) -> Result<(), UpdaterError>
where
    F: FnMut(DownloadProgress),
{
    let validated = validate_updater_url(&artifact.url)?;
    let mut resp = http
        .get(validated)
        .timeout(Duration::from_secs(300))
        .header("User-Agent", format!("rune-updater/{}", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| UpdaterError::Network(format!("artifact download failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(UpdaterError::Network(format!(
            "artifact HTTP {} from {}",
            resp.status(),
            artifact.url
        )));
    }

    if let Some(cl) = resp.content_length()
        && cl != artifact.size_bytes
    {
        return Err(UpdaterError::SizeMismatch {
            expected: artifact.size_bytes,
            actual: cl,
        });
    }

    if let Some(parent) = dest_part_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = File::create(dest_part_path)?;
    let mut full_b3 = blake3::Hasher::new();
    let mut full_sha = Sha256::new();
    let chunk_size = artifact.chunk_size.max(16 * 1024) as usize;
    let total_chunks = artifact.expected_chunk_count();
    let mut chunk_buf = Vec::with_capacity(chunk_size);
    let mut chunk_index = 0usize;
    let mut downloaded: u64 = 0;

    while let Some(bytes) = resp
        .chunk()
        .await
        .map_err(|e| UpdaterError::Network(format!("stream read error: {e}")))?
    {
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        if downloaded > artifact.size_bytes {
            let _ = std::fs::remove_file(dest_part_path);
            return Err(UpdaterError::SizeMismatch {
                expected: artifact.size_bytes,
                actual: downloaded,
            });
        }

        let mut slice = bytes.as_ref();
        while !slice.is_empty() {
            let need = chunk_size - chunk_buf.len();
            let take = need.min(slice.len());
            chunk_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];

            if chunk_buf.len() == chunk_size {
                if let Err(err) = artifact.verify_chunk(chunk_index, &chunk_buf) {
                    let _ = std::fs::remove_file(dest_part_path);
                    return Err(err);
                }
                file.write_all(&chunk_buf)?;
                full_b3.update(&chunk_buf);
                full_sha.update(&chunk_buf);
                chunk_buf.clear();
                chunk_index += 1;
                on_progress(DownloadProgress {
                    downloaded_bytes: (chunk_index as u64) * (chunk_size as u64),
                    total_bytes: artifact.size_bytes,
                    verified_chunks: chunk_index,
                    total_chunks,
                    channel: channel.clone(),
                });
            }
        }
    }

    if !chunk_buf.is_empty() {
        if let Err(err) = artifact.verify_chunk(chunk_index, &chunk_buf) {
            let _ = std::fs::remove_file(dest_part_path);
            return Err(err);
        }
        file.write_all(&chunk_buf)?;
        full_b3.update(&chunk_buf);
        full_sha.update(&chunk_buf);
        chunk_index += 1;
    }

    if downloaded != artifact.size_bytes {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::SizeMismatch {
            expected: artifact.size_bytes,
            actual: downloaded,
        });
    }

    let actual_b3 = full_b3.finalize().to_hex().to_string();
    if !actual_b3.eq_ignore_ascii_case(&artifact.blake3) {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::HashMismatch {
            algorithm: "BLAKE3",
            expected: artifact.blake3.clone(),
            actual: actual_b3,
        });
    }

    let actual_sha = hex::encode(full_sha.finalize());
    if !actual_sha.eq_ignore_ascii_case(&artifact.sha256) {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::HashMismatch {
            algorithm: "SHA-256",
            expected: artifact.sha256.clone(),
            actual: actual_sha,
        });
    }

    file.sync_all()?;
    on_progress(DownloadProgress {
        downloaded_bytes: artifact.size_bytes,
        total_bytes: artifact.size_bytes,
        verified_chunks: chunk_index,
        total_chunks,
        channel,
    });
    Ok(())
}

/// Downloads a release artifact chunk-by-chunk from P2P peers and/or `rune-node` mirrors,
/// verifying EVERY chunk's BLAKE3 digest immediately on arrival (`ARCHITECTURE.md §11.2`).
///
/// `fetch_chunk(chunk_index, offset, expected_len)` should try available P2P sources and return
/// `(chunk_bytes, channel)`. If a chunk fails BLAKE3 verification, the download immediately aborts
/// (or the caller can try alternate sources inside `fetch_chunk` before returning).
pub async fn download_artifact_chunked<F, Fut, P>(
    artifact: &ReleaseArtifact,
    dest_part_path: &Path,
    mut fetch_verified_chunk: F,
    mut on_progress: P,
) -> Result<UpdateDeliveryChannel, UpdaterError>
where
    F: FnMut(usize, u64, u32) -> Fut,
    Fut: Future<Output = Result<(Vec<u8>, UpdateDeliveryChannel), UpdaterError>>,
    P: FnMut(DownloadProgress),
{
    if let Some(parent) = dest_part_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = File::create(dest_part_path)?;
    let mut full_b3 = blake3::Hasher::new();
    let mut full_sha = Sha256::new();

    let chunk_size = artifact.chunk_size.max(16 * 1024) as u64;
    let total_chunks = artifact.expected_chunk_count();
    let mut offset: u64 = 0;
    let mut last_channel = UpdateDeliveryChannel::NodeMirrorP2p;

    for chunk_index in 0..total_chunks {
        let expected_len = (artifact.size_bytes - offset).min(chunk_size) as u32;
        let (bytes, channel) = match fetch_verified_chunk(chunk_index, offset, expected_len).await {
            Ok(v) => v,
            Err(err) => {
                let _ = std::fs::remove_file(dest_part_path);
                return Err(err);
            }
        };
        if bytes.len() != expected_len as usize {
            let _ = std::fs::remove_file(dest_part_path);
            return Err(UpdaterError::SizeMismatch {
                expected: expected_len as u64,
                actual: bytes.len() as u64,
            });
        }
        if let Err(err) = artifact.verify_chunk(chunk_index, &bytes) {
            let _ = std::fs::remove_file(dest_part_path);
            return Err(err);
        }
        file.write_all(&bytes)?;
        full_b3.update(&bytes);
        full_sha.update(&bytes);
        offset += bytes.len() as u64;
        last_channel = channel.clone();

        on_progress(DownloadProgress {
            downloaded_bytes: offset,
            total_bytes: artifact.size_bytes,
            verified_chunks: chunk_index + 1,
            total_chunks,
            channel,
        });
    }

    if offset != artifact.size_bytes {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::SizeMismatch {
            expected: artifact.size_bytes,
            actual: offset,
        });
    }

    let actual_b3 = full_b3.finalize().to_hex().to_string();
    if !actual_b3.eq_ignore_ascii_case(&artifact.blake3) {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::HashMismatch {
            algorithm: "BLAKE3",
            expected: artifact.blake3.clone(),
            actual: actual_b3,
        });
    }

    let actual_sha = hex::encode(full_sha.finalize());
    if !actual_sha.eq_ignore_ascii_case(&artifact.sha256) {
        let _ = std::fs::remove_file(dest_part_path);
        return Err(UpdaterError::HashMismatch {
            algorithm: "SHA-256",
            expected: artifact.sha256.clone(),
            actual: actual_sha,
        });
    }

    file.sync_all()?;
    Ok(last_channel)
}
