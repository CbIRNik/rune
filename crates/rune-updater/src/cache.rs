use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use crate::{
    error::UpdaterError,
    manifest::{
        MAX_MANIFEST_BYTES, ReleaseArtifact, ReleaseManifest, TrustedReleaseKey, is_hex64,
        verify_artifact_file,
    },
};

/// Maximum bytes served in a single P2P/HTTP release chunk response (256 KiB).
pub const MAX_SERVED_RELEASE_CHUNK: u32 = 256 * 1024;

/// Default OS cache directory for verified Rune updates (`ARCHITECTURE.md §11.2`).
pub fn default_update_cache_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("RUNE_UPDATES_CACHE_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
        return h.join("Library").join("Caches").join("rune").join("updates");
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        return local.join("Rune").join("updates");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
            && !xdg.as_os_str().is_empty()
        {
            return xdg.join("rune").join("updates");
        }
        if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
            return h.join(".cache").join("rune").join("updates");
        }
    }
    PathBuf::from("./rune-updates-cache")
}

/// Content-addressed local cache of verified signed `latest.json` manifests and release artifacts.
/// Used identically by:
/// - `rune-node` (`mirror_releases = true`) to serve updates over HTTP and `iroh` QUIC, and
/// - `rune-daemon` to stage updates locally and seed verified chunks directly to friends over P2P.
#[derive(Clone, Debug)]
pub struct ReleaseCache {
    root: PathBuf,
}

impl ReleaseCache {
    pub fn open(root: PathBuf) -> Result<Self, UpdaterError> {
        fs::create_dir_all(root.join("artifacts"))?;
        fs::create_dir_all(root.join("staged"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join("latest.json")
    }

    pub fn artifact_path(&self, blake3_hex: &str) -> Result<PathBuf, UpdaterError> {
        let clean = blake3_hex.trim().to_ascii_lowercase();
        if !is_hex64(&clean) {
            return Err(UpdaterError::InvalidManifest("invalid blake3 artifact id".into()));
        }
        Ok(self.root.join("artifacts").join(format!("{clean}.bin")))
    }

    pub fn staged_named_path(&self, version: &str, filename: &str) -> PathBuf {
        let safe_ver: String = version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect();
        let safe_name: String = filename
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect();
        self.root
            .join("staged")
            .join(format!("{safe_ver}-{safe_name}"))
    }

    /// Reads the cached `latest.json` if present and still valid under `trusted_keys`.
    pub fn load_manifest(
        &self,
        trusted_keys: &[TrustedReleaseKey],
    ) -> Result<Option<ReleaseManifest>, UpdaterError> {
        let path = self.manifest_path();
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(&path)?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(UpdaterError::InvalidManifest("cached manifest too large".into()));
        }
        let manifest: ReleaseManifest = serde_json::from_slice(&bytes)
            .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;
        manifest.verify_signature(trusted_keys)?;
        Ok(Some(manifest))
    }

    /// Returns the raw verified `latest.json` bytes for zero-copy P2P/HTTP serving.
    pub fn load_manifest_bytes(
        &self,
        trusted_keys: &[TrustedReleaseKey],
    ) -> Result<Option<Vec<u8>>, UpdaterError> {
        let Some(manifest) = self.load_manifest(trusted_keys)? else {
            return Ok(None);
        };
        let bytes = serde_json::to_vec(&manifest)
            .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;
        Ok(Some(bytes))
    }

    /// Saves a new signed manifest ONLY after verifying its Ed25519 signature and ensuring
    /// it does not downgrade an already cached newer manifest.
    pub fn save_verified_manifest(
        &self,
        manifest: &ReleaseManifest,
        trusted_keys: &[TrustedReleaseKey],
    ) -> Result<bool, UpdaterError> {
        manifest.verify_signature(trusted_keys)?;
        let candidate_ver = manifest.parsed_version()?;
        if let Ok(Some(existing)) = self.load_manifest(trusted_keys) {
            let existing_ver = existing.parsed_version()?;
            if candidate_ver < existing_ver {
                return Err(UpdaterError::DowngradeBlocked {
                    current: existing_ver.to_string(),
                    candidate: candidate_ver.to_string(),
                });
            }
            if candidate_ver == existing_ver && existing == *manifest {
                return Ok(false);
            }
        }
        let json = serde_json::to_vec_pretty(manifest)
            .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;
        if json.len() > MAX_MANIFEST_BYTES {
            return Err(UpdaterError::InvalidManifest("manifest exceeds max size".into()));
        }
        let tmp = self.root.join("latest.json.tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        fs::rename(&tmp, self.manifest_path())?;
        Ok(true)
    }

    /// Verifies `part_path` against `artifact` (size + per-chunk BLAKE3 + full BLAKE3 + SHA-256)
    /// and atomically commits it into the content-addressed cache + named staged path for apply.
    pub fn commit_verified_artifact(
        &self,
        version: &str,
        artifact: &ReleaseArtifact,
        part_path: &Path,
    ) -> Result<PathBuf, UpdaterError> {
        verify_artifact_file(part_path, artifact)?;
        let content_path = self.artifact_path(&artifact.blake3)?;
        if part_path != content_path && fs::rename(part_path, &content_path).is_err() {
            fs::copy(part_path, &content_path)?;
            let _ = fs::remove_file(part_path);
        }
        let staged_path = self.staged_named_path(version, &artifact.filename());
        if staged_path != content_path {
            let _ = fs::remove_file(&staged_path);
            if fs::hard_link(&content_path, &staged_path).is_err() {
                fs::copy(&content_path, &staged_path)?;
            }
        }
        Ok(staged_path)
    }

    /// Verifies raw bytes in memory (for mirror uploads) and commits them into cache.
    pub fn store_verified_bytes(
        &self,
        version: &str,
        artifact: &ReleaseArtifact,
        bytes: &[u8],
    ) -> Result<PathBuf, UpdaterError> {
        let tmp = self
            .root
            .join("staged")
            .join(format!("upload-{}.part", &artifact.blake3[..16.min(artifact.blake3.len())]));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        let res = self.commit_verified_artifact(version, artifact, &tmp);
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res
    }

    /// Returns the verified staged file path if this exact artifact is already cached & intact.
    pub fn verified_staged_path(
        &self,
        version: &str,
        artifact: &ReleaseArtifact,
    ) -> Option<PathBuf> {
        let content_path = self.artifact_path(&artifact.blake3).ok()?;
        if !content_path.is_file() {
            return None;
        }
        if verify_artifact_file(&content_path, artifact).is_err() {
            let _ = fs::remove_file(&content_path);
            return None;
        }
        let staged = self.staged_named_path(version, &artifact.filename());
        if !staged.is_file() && fs::hard_link(&content_path, &staged).is_err() {
            let _ = fs::copy(&content_path, &staged);
        }
        Some(if staged.is_file() { staged } else { content_path })
    }

    pub fn has_artifact(&self, blake3_hex: &str) -> bool {
        self.artifact_path(blake3_hex)
            .map(|p| p.is_file())
            .unwrap_or(false)
    }

    /// Removes cached artifact `.bin` files whose BLAKE3 digests are not in `keep_blake3`
    /// so `mirror_releases = true` nodes keep bounded disk usage across upgrades.
    pub fn prune_unreferenced_artifacts(&self, keep_blake3: &[String]) -> usize {
        let keep: std::collections::HashSet<String> = keep_blake3
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect();
        let mut removed = 0usize;
        if let Ok(entries) = fs::read_dir(self.root.join("artifacts")) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !keep.contains(&stem) && fs::remove_file(&p).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    /// Reads a bounded chunk `(total_size, bytes)` of a cached release artifact for P2P/HTTP seeding.
    pub fn read_chunk(
        &self,
        blake3_hex: &str,
        offset: u64,
        len: u32,
    ) -> Result<(u64, Vec<u8>), UpdaterError> {
        let path = self.artifact_path(blake3_hex)?;
        let mut f = File::open(&path)?;
        let total = f.metadata()?.len();
        if offset >= total {
            return Ok((total, Vec::new()));
        }
        let capped = (len.min(MAX_SERVED_RELEASE_CHUNK) as u64).min(total - offset) as usize;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; capped];
        f.read_exact(&mut buf)?;
        Ok((total, buf))
    }
}
