use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::Path,
};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{error::UpdaterError, semver::SemVer};

/// Default HTTPS URL for the signed `latest.json` stable release manifest on GitHub Releases.
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/CbIRNik/rune/releases/latest/download/latest.json";

/// Opt-in HTTPS URL for the signed `canary.json` pre-release test manifest on GitHub Releases.
pub const CANARY_MANIFEST_URL: &str =
    "https://github.com/CbIRNik/rune/releases/download/canary/canary.json";

/// Default chunk size (256 KiB) for streaming per-chunk BLAKE3 verification over P2P & HTTP mirrors.
pub const DEFAULT_CHUNK_SIZE: u32 = 256 * 1024;

/// Maximum accepted size of `latest.json` (256 KiB, enough for all platforms + 256 KiB chunk hashes).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

const DOMAIN_RELEASE_MANIFEST: &[u8] = b"rune:v1:release-manifest:";

/// Trusted compiled Ed25519 public key entry (supports seamless key rotation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedReleaseKey {
    pub key_id: String,
    pub pubkey_bytes: [u8; 32],
}

impl TrustedReleaseKey {
    pub fn from_hex(key_id: impl Into<String>, hex_str: &str) -> Result<Self, UpdaterError> {
        let raw = hex::decode(hex_str.trim())
            .map_err(|_| UpdaterError::InvalidManifest("invalid trusted pubkey hex".into()))?;
        let pubkey_bytes: [u8; 32] = raw
            .try_into()
            .map_err(|_| UpdaterError::InvalidManifest("trusted pubkey must be 32 bytes".into()))?;
        Ok(Self {
            key_id: key_id.into(),
            pubkey_bytes,
        })
    }
}

/// Built-in trusted Ed25519 release verification keys (`ARCHITECTURE.md §11.2`).
/// Private signing keys are kept offline by the maintainer and never checked into git.
pub fn builtin_trusted_keys() -> Vec<TrustedReleaseKey> {
    vec![
        TrustedReleaseKey::from_hex(
            "rune-release-2026-01",
            "ab081e3db6c930941c2d53c96f6784b088d6378fea01faefb97d86590d425a7b",
        )
        .expect("compiled release public key must be valid 32-byte hex"),
    ]
}

/// Single platform release artifact descriptor inside `latest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub url: String,
    pub size_bytes: u64,
    /// Full-file 64-hex BLAKE3 digest.
    pub blake3: String,
    /// Full-file 64-hex SHA-256 digest.
    pub sha256: String,
    /// Chunk size in bytes for streaming per-chunk BLAKE3 verification during P2P transfer.
    #[serde(default = "default_chunk_size")]
    pub chunk_size: u32,
    /// Ordered 64-hex BLAKE3 digests for each `chunk_size` slice of the artifact.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunk_hashes: Vec<String>,
}

fn default_chunk_size() -> u32 {
    DEFAULT_CHUNK_SIZE
}

impl ReleaseArtifact {
    pub fn expected_chunk_count(&self) -> usize {
        if self.size_bytes == 0 || self.chunk_size == 0 {
            return 0;
        }
        self.size_bytes.div_ceil(self.chunk_size as u64) as usize
    }

    /// Verifies a single downloaded chunk immediately on arrival (prevents malicious P2P peers
    /// from poisoning downloads before the full file completes).
    pub fn verify_chunk(&self, chunk_index: usize, bytes: &[u8]) -> Result<(), UpdaterError> {
        if self.chunk_hashes.is_empty() {
            return Ok(());
        }
        let expected = self.chunk_hashes.get(chunk_index).ok_or_else(|| {
            UpdaterError::InvalidManifest(format!("chunk index {chunk_index} out of bounds"))
        })?;
        let actual = blake3::hash(bytes).to_hex().to_string();
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(UpdaterError::ChunkHashMismatch {
                chunk_index,
                expected: expected.clone(),
                actual,
            });
        }
        Ok(())
    }

    pub fn filename(&self) -> String {
        self.url
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.split('?').next().unwrap_or(s).to_string())
            .unwrap_or_else(|| format!("rune-update-{}.bin", &self.blake3[..12.min(self.blake3.len())]))
    }
}

/// Offline Ed25519-signed release manifest (`latest.json`) distributed via GitHub Releases AND P2P.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub min_protocol_version: u32,
    pub published_at: String,
    pub changelog: String,
    pub artifacts: BTreeMap<String, ReleaseArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key_id: Option<String>,
    pub signature_ed25519: String,
}

#[derive(Serialize)]
struct CanonicalManifestSignable<'a> {
    version: &'a str,
    min_protocol_version: u32,
    published_at: &'a str,
    changelog: &'a str,
    artifacts: &'a BTreeMap<String, ReleaseArtifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_key_id: &'a Option<String>,
}

impl ReleaseManifest {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, UpdaterError> {
        let signable = CanonicalManifestSignable {
            version: &self.version,
            min_protocol_version: self.min_protocol_version,
            published_at: &self.published_at,
            changelog: &self.changelog,
            artifacts: &self.artifacts,
            signing_key_id: &self.signing_key_id,
        };
        let json = serde_json::to_vec(&signable)
            .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_RELEASE_MANIFEST.len() + json.len());
        out.extend_from_slice(DOMAIN_RELEASE_MANIFEST);
        out.extend_from_slice(&json);
        Ok(out)
    }

    pub fn parsed_version(&self) -> Result<SemVer, UpdaterError> {
        SemVer::parse(&self.version)
    }

    /// Signs this manifest offline using the maintainer's 32-byte Ed25519 private seed.
    pub fn sign(&mut self, signing_key: &SigningKey, key_id: Option<String>) -> Result<(), UpdaterError> {
        let _ = self.parsed_version()?;
        self.signing_key_id = key_id;
        let msg = self.canonical_signing_bytes()?;
        let sig: Signature = signing_key.sign(&msg);
        self.signature_ed25519 = hex::encode(sig.to_bytes());
        Ok(())
    }

    /// Verifies manifest structure, Ed25519 signature against `trusted_keys`, and digest syntax.
    pub fn verify_signature(&self, trusted_keys: &[TrustedReleaseKey]) -> Result<String, UpdaterError> {
        let _ = self.parsed_version()?;
        if self.artifacts.is_empty() {
            return Err(UpdaterError::InvalidManifest("manifest contains no artifacts".into()));
        }
        for (platform, art) in &self.artifacts {
            if art.size_bytes == 0 {
                return Err(UpdaterError::InvalidManifest(format!(
                    "artifact '{platform}' has zero size"
                )));
            }
            if !is_hex64(&art.blake3) || !is_hex64(&art.sha256) {
                return Err(UpdaterError::InvalidManifest(format!(
                    "artifact '{platform}' has malformed blake3/sha256 digest"
                )));
            }
            if !art.chunk_hashes.is_empty() {
                if art.chunk_size == 0 || art.chunk_hashes.len() != art.expected_chunk_count() {
                    return Err(UpdaterError::InvalidManifest(format!(
                        "artifact '{platform}' chunk_hashes count does not match size_bytes/chunk_size"
                    )));
                }
                if !art.chunk_hashes.iter().all(|h| is_hex64(h)) {
                    return Err(UpdaterError::InvalidManifest(format!(
                        "artifact '{platform}' contains malformed chunk hash"
                    )));
                }
            }
        }

        let sig_bytes: [u8; 64] = hex::decode(self.signature_ed25519.trim())
            .map_err(|_| UpdaterError::InvalidSignature)?
            .try_into()
            .map_err(|_| UpdaterError::InvalidSignature)?;
        let sig = Signature::from_bytes(&sig_bytes);
        let msg = self.canonical_signing_bytes()?;

        let candidates: Vec<&TrustedReleaseKey> = if let Some(ref kid) = self.signing_key_id {
            let matching: Vec<&TrustedReleaseKey> =
                trusted_keys.iter().filter(|k| k.key_id == *kid).collect();
            if matching.is_empty() {
                return Err(UpdaterError::UntrustedKey);
            }
            matching
        } else {
            trusted_keys.iter().collect()
        };

        for key in candidates {
            if let Ok(vk) = VerifyingKey::from_bytes(&key.pubkey_bytes)
                && vk.verify(&msg, &sig).is_ok()
            {
                return Ok(key.key_id.clone());
            }
        }
        Err(UpdaterError::InvalidSignature)
    }

    /// Verifies both the Ed25519 signature AND strict anti-downgrade (`manifest.version > current_version`).
    pub fn verify_upgrade(
        &self,
        current_version: &str,
        trusted_keys: &[TrustedReleaseKey],
    ) -> Result<(SemVer, String), UpdaterError> {
        let key_id = self.verify_signature(trusted_keys)?;
        let current = SemVer::parse(current_version)?;
        let candidate = self.parsed_version()?;
        if candidate <= current {
            return Err(UpdaterError::DowngradeBlocked {
                current: current.to_string(),
                candidate: candidate.to_string(),
            });
        }
        Ok((candidate, key_id))
    }

    /// Picks the best desktop/GUI artifact matching the current OS & CPU architecture.
    pub fn select_artifact_for_current_platform(&self) -> Result<(String, &ReleaseArtifact), UpdaterError> {
        select_artifact_for_keys(&self.artifacts, current_platform_artifact_keys())
    }

    /// Picks the best headless `rune-node` artifact matching the current server OS & CPU architecture.
    pub fn select_node_artifact_for_current_platform(
        &self,
    ) -> Result<(String, &ReleaseArtifact), UpdaterError> {
        select_artifact_for_keys(&self.artifacts, current_node_platform_artifact_keys())
    }

    /// Looks up any artifact inside this manifest by its 64-hex BLAKE3 digest.
    pub fn find_artifact_by_blake3(&self, blake3_hex: &str) -> Option<(&str, &ReleaseArtifact)> {
        self.artifacts
            .iter()
            .find(|(_, a)| a.blake3.eq_ignore_ascii_case(blake3_hex))
            .map(|(k, a)| (k.as_str(), a))
    }
}

pub fn select_artifact_for_keys<'a>(
    artifacts: &'a BTreeMap<String, ReleaseArtifact>,
    keys: &[&str],
) -> Result<(String, &'a ReleaseArtifact), UpdaterError> {
    for &key in keys {
        if let Some(art) = artifacts.get(key) {
            return Ok((key.to_string(), art));
        }
    }
    Err(UpdaterError::UnsupportedPlatform(keys.join(", ")))
}

pub fn current_platform_artifact_keys() -> &'static [&'static str] {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["macos-universal-dmg", "macos-aarch64-dmg"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["macos-universal-dmg", "macos-x86_64-dmg"]
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        &["linux-x86_64-tar", "linux-x86_64-appimage", "linux-x86_64-deb"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["linux-aarch64-tar", "linux-aarch64-appimage", "linux-aarch64-deb"]
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        &["windows-x86_64-zip"]
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        &["android-arm64-apk", "android-universal-apk"]
    }
    #[cfg(all(target_os = "android", target_arch = "x86_64"))]
    {
        &["android-x86_64-apk", "android-universal-apk"]
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64"),
        all(target_os = "android", target_arch = "x86_64"),
    )))]
    {
        &["universal-tar"]
    }
}

pub fn current_node_platform_artifact_keys() -> &'static [&'static str] {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        &["rune-node-linux-x86_64"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["rune-node-linux-aarch64"]
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        &["rune-node-linux-x86_64", "rune-node-linux-aarch64"]
    }
}

/// Computes `size_bytes`, full `blake3`, full `sha256`, and 256 KiB `chunk_hashes` for a release file.
pub fn compute_artifact_metadata(
    path: &Path,
    url: String,
    chunk_size: u32,
) -> Result<ReleaseArtifact, UpdaterError> {
    let chunk_size = chunk_size.max(16 * 1024);
    let mut file = File::open(path)?;
    let mut full_b3 = blake3::Hasher::new();
    let mut full_sha = Sha256::new();
    let mut chunk_hashes = Vec::new();
    let mut total_bytes: u64 = 0;

    let mut buf = vec![0u8; chunk_size as usize];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = file.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        let slice = &buf[..filled];
        total_bytes += filled as u64;
        full_b3.update(slice);
        full_sha.update(slice);
        chunk_hashes.push(blake3::hash(slice).to_hex().to_string());
    }

    Ok(ReleaseArtifact {
        url,
        size_bytes: total_bytes,
        blake3: full_b3.finalize().to_hex().to_string(),
        sha256: hex::encode(full_sha.finalize()),
        chunk_size,
        chunk_hashes,
    })
}

/// Streams a local file from disk verifying exact size, every chunk's BLAKE3, full BLAKE3, and full SHA-256.
pub fn verify_artifact_file(path: &Path, expected: &ReleaseArtifact) -> Result<(), UpdaterError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() != expected.size_bytes {
        return Err(UpdaterError::SizeMismatch {
            expected: expected.size_bytes,
            actual: meta.len(),
        });
    }
    let chunk_size = expected.chunk_size.max(16 * 1024) as usize;
    let mut file = File::open(path)?;
    let mut full_b3 = blake3::Hasher::new();
    let mut full_sha = Sha256::new();
    let mut buf = vec![0u8; chunk_size];
    let mut chunk_index = 0usize;
    let mut total = 0u64;

    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = file.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        let slice = &buf[..filled];
        expected.verify_chunk(chunk_index, slice)?;
        full_b3.update(slice);
        full_sha.update(slice);
        total += filled as u64;
        chunk_index += 1;
    }

    if total != expected.size_bytes {
        return Err(UpdaterError::SizeMismatch {
            expected: expected.size_bytes,
            actual: total,
        });
    }

    let actual_b3 = full_b3.finalize().to_hex().to_string();
    if !actual_b3.eq_ignore_ascii_case(&expected.blake3) {
        return Err(UpdaterError::HashMismatch {
            algorithm: "BLAKE3",
            expected: expected.blake3.clone(),
            actual: actual_b3,
        });
    }

    let actual_sha = hex::encode(full_sha.finalize());
    if !actual_sha.eq_ignore_ascii_case(&expected.sha256) {
        return Err(UpdaterError::HashMismatch {
            algorithm: "SHA-256",
            expected: expected.sha256.clone(),
            actual: actual_sha,
        });
    }

    Ok(())
}

/// Verifies raw BLAKE3 and SHA-256 digests of an artifact file (used by `rune apply-update` helper).
pub fn verify_file_digests(
    path: &Path,
    expected_blake3: &str,
    expected_sha256: &str,
) -> Result<u64, UpdaterError> {
    let mut file = File::open(path)?;
    let mut full_b3 = blake3::Hasher::new();
    let mut full_sha = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        full_b3.update(&buf[..n]);
        full_sha.update(&buf[..n]);
        total += n as u64;
    }
    let actual_b3 = full_b3.finalize().to_hex().to_string();
    if !actual_b3.eq_ignore_ascii_case(expected_blake3) {
        return Err(UpdaterError::HashMismatch {
            algorithm: "BLAKE3",
            expected: expected_blake3.to_string(),
            actual: actual_b3,
        });
    }
    let actual_sha = hex::encode(full_sha.finalize());
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(UpdaterError::HashMismatch {
            algorithm: "SHA-256",
            expected: expected_sha256.to_string(),
            actual: actual_sha,
        });
    }
    Ok(total)
}

/// Loads a 32-byte Ed25519 signing key from a 64-hex string or a 64-hex text file.
pub fn parse_signing_key_hex(hex_str: &str) -> Result<SigningKey, UpdaterError> {
    let bytes: [u8; 32] = hex::decode(hex_str.trim())
        .map_err(|_| UpdaterError::InvalidManifest("signing key must contain 64 hex chars".into()))?
        .try_into()
        .map_err(|_| UpdaterError::InvalidManifest("signing key must be exactly 32 bytes".into()))?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// Loads a 32-byte Ed25519 signing key from a 64-hex text file (kept offline by maintainer).
pub fn load_signing_key_file(path: &Path) -> Result<SigningKey, UpdaterError> {
    let raw = std::fs::read_to_string(path)?;
    parse_signing_key_hex(&raw)
}

/// Scans `artifacts_dir` for Rune release files, computes `size_bytes`, full `BLAKE3`,
/// full `SHA-256`, and 256 KiB `chunk_hashes`, signs `latest.json` with Ed25519, verifies
/// the resulting signature, and writes `out_path`.
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_manifest_for_dir(
    signing_key: &SigningKey,
    key_id: Option<String>,
    version: String,
    min_protocol_version: u32,
    published_at: String,
    changelog: String,
    base_download_url: &str,
    artifacts_dir: &Path,
) -> Result<ReleaseManifest, UpdaterError> {
    let base = base_download_url.trim_end_matches('/');
    let mut artifacts = BTreeMap::new();
    for entry in std::fs::read_dir(artifacts_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(key) = infer_artifact_key(fname) {
            let url = format!("{base}/{fname}");
            let meta = compute_artifact_metadata(&path, url, DEFAULT_CHUNK_SIZE)?;
            artifacts.insert(key.to_string(), meta);
        }
    }
    if artifacts.is_empty() {
        return Err(UpdaterError::InvalidManifest(format!(
            "no recognized Rune release artifacts found in {}",
            artifacts_dir.display()
        )));
    }
    let mut manifest = ReleaseManifest {
        version,
        min_protocol_version,
        published_at,
        changelog,
        artifacts,
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    manifest.sign(signing_key, key_id)?;
    let self_vk = TrustedReleaseKey {
        key_id: manifest
            .signing_key_id
            .clone()
            .unwrap_or_else(|| "self".into()),
        pubkey_bytes: signing_key.verifying_key().to_bytes(),
    };
    manifest.verify_signature(&[self_vk])?;
    Ok(manifest)
}

/// Maps well-known Rune release asset filenames to canonical manifest artifact keys.
pub fn infer_artifact_key(filename: &str) -> Option<&'static str> {
    let lower = filename.to_ascii_lowercase();
    if lower.starts_with("rune-node-") {
        if lower.ends_with("-linux-x86_64.tar.gz") {
            return Some("rune-node-linux-x86_64");
        }
        if lower.ends_with("-linux-aarch64.tar.gz") || lower.ends_with("-linux-arm64.tar.gz") {
            return Some("rune-node-linux-aarch64");
        }
        return None;
    }
    if lower.ends_with("-macos-universal.dmg") {
        Some("macos-universal-dmg")
    } else if lower.ends_with("-macos-arm64.dmg") || lower.ends_with("-macos-aarch64.dmg") {
        Some("macos-aarch64-dmg")
    } else if lower.ends_with("-macos-x86_64.dmg") {
        Some("macos-x86_64-dmg")
    } else if lower.ends_with("-linux-x86_64.tar.gz") {
        Some("linux-x86_64-tar")
    } else if lower.ends_with("-linux-x86_64.deb") {
        Some("linux-x86_64-deb")
    } else if lower.ends_with("-linux-x86_64.appimage") {
        Some("linux-x86_64-appimage")
    } else if lower.ends_with("-linux-aarch64.tar.gz") {
        Some("linux-aarch64-tar")
    } else if lower.ends_with("-windows-x86_64.zip") {
        Some("windows-x86_64-zip")
    } else if lower.ends_with("-android-arm64.apk") || lower.ends_with("-android-aarch64.apk") {
        Some("android-arm64-apk")
    } else if lower.ends_with("-android-x86_64.apk") {
        Some("android-x86_64-apk")
    } else if lower.ends_with("-android-universal.apk") || lower.ends_with("-android.apk") {
        Some("android-universal-apk")
    } else if lower.ends_with("-universal.tar.gz") {
        Some("universal-tar")
    } else {
        None
    }
}

pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
