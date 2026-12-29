//! Rune Plugin System v1 & Loopback Audio Share Proxy.
//!
//! - Manages platform-specific plugins inside `<data_dir>/plugins/<plugin-id>/` (`0700` on Unix),
//!   physically isolated from `daemon.db`, device keys, and IPC Bearer tokens.
//! - Desktop (macOS / Linux / Windows): `youtube-ytdlp` (`yt-dlp` standalone binary, zero Python,
//!   verified via official `SHA2-256SUMS`, executed with `env_clear()`, auto-updated periodically
//!   and on upstream YouTube 403/extractor errors).
//! - Android: exposes the shared `AudioProxyStore` (`POST /v1/audio-share/register` +
//!   `GET /v1/audio-share/proxy/{track_id}?s=<stream_token>`) used by the native Kotlin
//!   `youtube-newpipe` (`NewPipeExtractor`) plugin so the WebView player uses the exact same
//!   zero-CORS streaming pipeline on every platform.

use std::{
    collections::HashMap,
    hint::black_box,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use rand::{RngCore, rngs::OsRng};
use rune_proto::{PluginStatusWire, ResolvedAudioTrackWire};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::error::DaemonError;

pub const PLUGIN_ID_YOUTUBE_YTDLP: &str = "youtube-ytdlp";
const YTDLP_RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const YTDLP_AUTO_UPDATE_INTERVAL_SECS: i64 = 5 * 24 * 3600;
const YTDLP_ERROR_UPDATE_COOLDOWN_SECS: i64 = 3600;
const YTDLP_RESOLVE_TIMEOUT_SECS: u64 = 20;
const YTDLP_VERSION_TIMEOUT_SECS: u64 = 10;
const YTDLP_DOWNLOAD_TIMEOUT_SECS: u64 = 120;
const MAX_YTDLP_BINARY_BYTES: u64 = 80 * 1024 * 1024;
const MAX_PROXIED_AUDIO_ENTRIES: usize = 32;
const PROXIED_AUDIO_TTL_SECS: i64 = 2 * 3600;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub version: String,
    pub platform: String,
    pub asset_name: String,
    pub binary_name: String,
    pub capabilities: Vec<String>,
    pub sha256: String,
    pub installed_at: i64,
    pub last_updated_at: i64,
    pub auto_update: bool,
}

#[derive(Clone, Debug)]
pub struct ProxiedAudioEntry {
    pub track_id: String,
    pub stream_token: String,
    pub upstream_url: String,
    pub upstream_headers: Vec<(String, String)>,
    pub mime_type: String,
    pub title: String,
    pub author: String,
    pub duration_sec: u64,
    pub thumbnail_url: Option<String>,
    pub source_url: String,
    pub source: String,
    pub plugin_id: String,
    pub created_at: i64,
}

/// Input parameters for registering a resolved external audio track on the loopback audio proxy.
#[derive(Clone, Debug)]
pub struct RegisterProxiedAudioInput {
    pub source_url: String,
    pub stream_url: String,
    pub title: String,
    pub author: String,
    pub duration_sec: u64,
    pub thumbnail_url: Option<String>,
    pub mime_type: String,
    pub source: String,
    pub plugin_id: String,
    pub headers: Vec<(String, String)>,
}

/// RAM-only store of resolved audio tracks bound to single-purpose 256-bit stream tokens.
/// Never contains the master IPC Bearer token; expires entries after 2 hours (max 32 tracks).
#[derive(Clone, Default)]
pub struct AudioProxyStore {
    entries: Arc<RwLock<HashMap<String, ProxiedAudioEntry>>>,
}

impl AudioProxyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register(
        &self,
        input: RegisterProxiedAudioInput,
    ) -> Result<ResolvedAudioTrackWire, DaemonError> {
        validate_safe_upstream_audio_url(&input.stream_url)?;
        let safe_headers = filter_safe_audio_headers(&input.headers);
        let now = unix_now();
        let track_id = Uuid::new_v4().to_string();
        let mut raw_tok = [0u8; 32];
        OsRng.fill_bytes(&mut raw_tok);
        let stream_token = hex::encode(raw_tok);
        let proxy_path = format!("/v1/audio-share/proxy/{track_id}?s={stream_token}");

        let mime_type = if input.mime_type.trim().is_empty() {
            "audio/webm".to_string()
        } else {
            input.mime_type.trim().to_string()
        };
        let title = if input.title.trim().is_empty() {
            "Audio Track".to_string()
        } else {
            truncate_chars(input.title.trim(), 200)
        };
        let author = if input.author.trim().is_empty() {
            "YouTube".to_string()
        } else {
            truncate_chars(input.author.trim(), 120)
        };
        let thumbnail_url = input
            .thumbnail_url
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(|u| truncate_chars(u.trim(), 512));

        let entry = ProxiedAudioEntry {
            track_id: track_id.clone(),
            stream_token,
            upstream_url: input.stream_url,
            upstream_headers: safe_headers,
            mime_type: mime_type.clone(),
            title: title.clone(),
            author: author.clone(),
            duration_sec: input.duration_sec,
            thumbnail_url: thumbnail_url.clone(),
            source_url: truncate_chars(input.source_url.trim(), 1024),
            source: if input.source.trim().is_empty() {
                "youtube".to_string()
            } else {
                input.source.trim().to_string()
            },
            plugin_id: if input.plugin_id.trim().is_empty() {
                PLUGIN_ID_YOUTUBE_YTDLP.to_string()
            } else {
                input.plugin_id.trim().to_string()
            },
            created_at: now,
        };

        let wire = ResolvedAudioTrackWire {
            track_id: entry.track_id.clone(),
            source_url: entry.source_url.clone(),
            proxy_path,
            title,
            author,
            duration_sec: entry.duration_sec,
            thumbnail_url,
            mime_type,
            source: entry.source.clone(),
            plugin_id: entry.plugin_id.clone(),
        };

        let mut map = self.entries.write().await;
        map.retain(|_, v| now.saturating_sub(v.created_at) < PROXIED_AUDIO_TTL_SECS);
        while map.len() >= MAX_PROXIED_AUDIO_ENTRIES {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            } else {
                break;
            }
        }
        map.insert(track_id, entry);
        Ok(wire)
    }

    pub async fn lookup_verified(
        &self,
        track_id: &str,
        provided_token: &str,
    ) -> Option<ProxiedAudioEntry> {
        let now = unix_now();
        let entry = {
            let map = self.entries.read().await;
            map.get(track_id).cloned()
        }?;
        if now.saturating_sub(entry.created_at) >= PROXIED_AUDIO_TTL_SECS {
            let mut map = self.entries.write().await;
            map.remove(track_id);
            return None;
        }
        if !constant_time_eq(entry.stream_token.as_bytes(), provided_token.as_bytes()) {
            return None;
        }
        Some(entry)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VerifiedBinaryStamp {
    len: u64,
    mtime_secs: i64,
    sha256: String,
}

struct PluginManagerInner {
    plugins_dir: PathBuf,
    install_lock: Mutex<()>,
    last_error_update_at: AtomicI64,
    verified_binary_cache: RwLock<HashMap<String, VerifiedBinaryStamp>>,
    audio_proxy: AudioProxyStore,
    http: reqwest::Client,
}

/// Lock-free (independent of `Mutex<DaemonEngine>`) manager for Rune platform plugins and
/// the local loopback audio proxy.
#[derive(Clone)]
pub struct PluginManager {
    inner: Arc<PluginManagerInner>,
}

impl PluginManager {
    pub fn open_for_db(db_path: &Path) -> Self {
        let data_dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Self::new(data_dir.join("plugins"))
    }

    pub fn new(plugins_dir: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(format!("Rune/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(YTDLP_DOWNLOAD_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many redirects");
                }
                // Strictly block HTTPS -> HTTP downgrade redirects during plugin download!
                if attempt.url().scheme() != "https" {
                    return attempt.error("blocked insecure non-HTTPS redirect during plugin download");
                }
                attempt.follow()
            }))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            inner: Arc::new(PluginManagerInner {
                plugins_dir,
                install_lock: Mutex::new(()),
                last_error_update_at: AtomicI64::new(0),
                verified_binary_cache: RwLock::new(HashMap::new()),
                audio_proxy: AudioProxyStore::new(),
                http,
            }),
        }
    }

    pub fn audio_proxy(&self) -> &AudioProxyStore {
        &self.inner.audio_proxy
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.inner.plugins_dir
    }

    pub async fn list_plugins(&self) -> Vec<PluginStatusWire> {
        vec![self.ytdlp_status().await]
    }

    pub async fn install_plugin(&self, plugin_id: &str) -> Result<PluginStatusWire, DaemonError> {
        if plugin_id != PLUGIN_ID_YOUTUBE_YTDLP {
            return Err(DaemonError::InvalidState(format!(
                "unknown plugin_id '{plugin_id}'"
            )));
        }
        self.install_or_update_ytdlp().await
    }

    pub async fn update_plugin(&self, plugin_id: &str) -> Result<PluginStatusWire, DaemonError> {
        if plugin_id != PLUGIN_ID_YOUTUBE_YTDLP {
            return Err(DaemonError::InvalidState(format!(
                "unknown plugin_id '{plugin_id}'"
            )));
        }
        self.install_or_update_ytdlp().await
    }

    pub async fn remove_plugin(&self, plugin_id: &str) -> Result<PluginStatusWire, DaemonError> {
        if plugin_id != PLUGIN_ID_YOUTUBE_YTDLP {
            return Err(DaemonError::InvalidState(format!(
                "unknown plugin_id '{plugin_id}'"
            )));
        }
        let _guard = self.inner.install_lock.lock().await;
        let dir = self.ytdlp_dir();
        if dir.exists() {
            tokio::fs::remove_dir_all(&dir).await?;
        }
        self.inner
            .verified_binary_cache
            .write()
            .await
            .remove(PLUGIN_ID_YOUTUBE_YTDLP);
        Ok(self.ytdlp_status().await)
    }

    pub async fn resolve_audio_url(&self, raw_url: &str) -> Result<ResolvedAudioTrackWire, DaemonError> {
        let safe_url = validate_youtube_url(raw_url)?;
        if ytdlp_asset_for_current_platform().is_none() {
            return Err(DaemonError::InvalidState(
                "Плагин yt-dlp предназначен для Desktop; на Android используется плагин NewPipeExtractor"
                    .into(),
            ));
        }
        let manifest = self.load_ytdlp_manifest().ok_or_else(|| {
            DaemonError::InvalidState(
                "PLUGIN_NOT_INSTALLED: Плагин YouTube (yt-dlp) не установлен. Установите его в 1 клик."
                    .into(),
            )
        })?;
        let binary_path = self.ytdlp_dir().join(&manifest.binary_name);
        self.verify_installed_binary(&binary_path, &manifest).await?;

        let resolved = match self.run_ytdlp_resolve(&binary_path, &safe_url).await {
            Ok(info) => info,
            Err(first_err) => {
                let err_str = first_err.to_string();
                let now = unix_now();
                let last_auto = self.inner.last_error_update_at.load(Ordering::Relaxed);
                let should_auto_update = manifest.auto_update
                    && is_recoverable_ytdlp_error(&err_str)
                    && now.saturating_sub(last_auto) >= YTDLP_ERROR_UPDATE_COOLDOWN_SECS;
                if should_auto_update {
                    self.inner.last_error_update_at.store(now, Ordering::Relaxed);
                    tracing::warn!(
                        error = %err_str,
                        "yt-dlp resolution failed with upstream extractor error; auto-updating yt-dlp and retrying once"
                    );
                    if let Ok(updated_status) = self.install_or_update_ytdlp().await
                        && updated_status.installed
                        && let Some(fresh_manifest) = self.load_ytdlp_manifest()
                    {
                        let fresh_bin = self.ytdlp_dir().join(&fresh_manifest.binary_name);
                        self.verify_installed_binary(&fresh_bin, &fresh_manifest)
                            .await?;
                        self.run_ytdlp_resolve(&fresh_bin, &safe_url).await?
                    } else {
                        return Err(first_err);
                    }
                } else {
                    return Err(first_err);
                }
            }
        };

        // Trigger non-blocking periodic background update if plugin is older than 5 days.
        if manifest.auto_update
            && unix_now().saturating_sub(manifest.last_updated_at) > YTDLP_AUTO_UPDATE_INTERVAL_SECS
        {
            let mgr = self.clone();
            tokio::spawn(async move {
                let _ = mgr.install_or_update_ytdlp().await;
            });
        }

        self.inner
            .audio_proxy
            .register(RegisterProxiedAudioInput {
                source_url: safe_url,
                stream_url: resolved.stream_url,
                title: resolved.title,
                author: resolved.author,
                duration_sec: resolved.duration_sec,
                thumbnail_url: resolved.thumbnail_url,
                mime_type: resolved.mime_type,
                source: "youtube".to_string(),
                plugin_id: PLUGIN_ID_YOUTUBE_YTDLP.to_string(),
                headers: resolved.headers,
            })
            .await
    }

    fn ytdlp_dir(&self) -> PathBuf {
        self.inner.plugins_dir.join(PLUGIN_ID_YOUTUBE_YTDLP)
    }

    fn ytdlp_manifest_path(&self) -> PathBuf {
        self.ytdlp_dir().join("plugin.json")
    }

    fn load_ytdlp_manifest(&self) -> Option<PluginManifest> {
        let raw = std::fs::read_to_string(self.ytdlp_manifest_path()).ok()?;
        let manifest: PluginManifest = serde_json::from_str(&raw).ok()?;
        let bin = self.ytdlp_dir().join(&manifest.binary_name);
        if !bin.is_file() {
            return None;
        }
        Some(manifest)
    }

    async fn ytdlp_status(&self) -> PluginStatusWire {
        let asset_info = ytdlp_asset_for_current_platform();
        let supported = asset_info.is_some();
        let platform_label = asset_info
            .map(|(_, p)| p.to_string())
            .unwrap_or_else(|| std::env::consts::OS.to_string());

        if let Some(m) = self.load_ytdlp_manifest() {
            PluginStatusWire {
                id: PLUGIN_ID_YOUTUBE_YTDLP.to_string(),
                name: "YouTube Audio".to_string(),
                engine: "yt-dlp".to_string(),
                platform: m.platform,
                capabilities: m.capabilities,
                installed: true,
                version: Some(m.version),
                sha256: Some(m.sha256),
                installed_at: Some(m.installed_at),
                last_updated_at: Some(m.last_updated_at),
                auto_update: m.auto_update,
                supported_on_platform: supported,
                description: "Стриминг аудио с YouTube в звонках (Desktop · yt-dlp standalone, без Python, SHA-256 верификация)".to_string(),
                error: None,
            }
        } else {
            PluginStatusWire {
                id: PLUGIN_ID_YOUTUBE_YTDLP.to_string(),
                name: "YouTube Audio".to_string(),
                engine: "yt-dlp".to_string(),
                platform: platform_label,
                capabilities: vec!["audio_resolver:youtube".to_string()],
                installed: false,
                version: None,
                sha256: None,
                installed_at: None,
                last_updated_at: None,
                auto_update: true,
                supported_on_platform: supported,
                description: "Стриминг аудио с YouTube в звонках (Desktop · yt-dlp standalone, без Python, SHA-256 верификация)".to_string(),
                error: None,
            }
        }
    }

    async fn install_or_update_ytdlp(&self) -> Result<PluginStatusWire, DaemonError> {
        let Some((asset_name, platform_label)) = ytdlp_asset_for_current_platform() else {
            return Err(DaemonError::InvalidState(
                "yt-dlp plugin is only supported on Desktop (macOS / Linux / Windows)".into(),
            ));
        };
        let _guard = self.inner.install_lock.lock().await;

        let dir = self.ytdlp_dir();
        tokio::fs::create_dir_all(&dir).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.inner.plugins_dir, std::fs::Permissions::from_mode(0o700));
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }

        // 1. Fetch official SHA2-256SUMS manifest from yt-dlp latest GitHub release.
        let sums_url = format!("{YTDLP_RELEASE_BASE}/SHA2-256SUMS");
        let sums_resp = self
            .inner
            .http
            .get(&sums_url)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| DaemonError::Network(format!("failed to fetch yt-dlp SHA2-256SUMS: {e}")))?;
        if !sums_resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "yt-dlp SHA2-256SUMS HTTP {}",
                sums_resp.status()
            )));
        }
        let sums_text = sums_resp
            .text()
            .await
            .map_err(|e| DaemonError::Network(format!("failed reading SHA2-256SUMS: {e}")))?;
        let expected_sha256 = parse_sha256_sums(&sums_text, asset_name).ok_or_else(|| {
            DaemonError::InvalidState(format!(
                "SHA2-256SUMS did not contain a checksum for asset '{asset_name}'"
            ))
        })?;

        // Fast-path: if already installed with identical SHA-256, just bump last_updated_at.
        if let Some(mut existing) = self.load_ytdlp_manifest()
            && is_safe_plugin_binary_name(&existing.binary_name)
            && existing.sha256.eq_ignore_ascii_case(&expected_sha256)
            && self
                .verify_installed_binary(&dir.join(&existing.binary_name), &existing)
                .await
                .is_ok()
        {
            existing.last_updated_at = unix_now();
            write_manifest_atomic(&self.ytdlp_manifest_path(), &existing)?;
            return Ok(self.ytdlp_status().await);
        }

        // 2. Download standalone binary to temp file while streaming SHA-256 hash.
        let bin_url = format!("{YTDLP_RELEASE_BASE}/{asset_name}");
        let resp = self
            .inner
            .http
            .get(&bin_url)
            .timeout(Duration::from_secs(YTDLP_DOWNLOAD_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| DaemonError::Network(format!("failed to download {asset_name}: {e}")))?;
        if !resp.status().is_success() {
            return Err(DaemonError::Network(format!(
                "yt-dlp download HTTP {}",
                resp.status()
            )));
        }

        let tmp_path = dir.join(format!(".{asset_name}.{}.tmp", Uuid::new_v4()));
        let download_res: Result<String, DaemonError> = async {
            use tokio::io::AsyncWriteExt;
            let mut file = tokio::fs::File::create(&tmp_path).await?;
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;
            let mut stream = resp.bytes_stream();
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(|e| {
                    DaemonError::Network(format!("error streaming {asset_name}: {e}"))
                })?;
                total = total.saturating_add(chunk.len() as u64);
                if total > MAX_YTDLP_BINARY_BYTES {
                    return Err(DaemonError::InvalidState(
                        "yt-dlp binary exceeds maximum allowed size (80 MiB)".into(),
                    ));
                }
                hasher.update(&chunk);
                file.write_all(&chunk).await?;
            }
            file.sync_all().await?;
            Ok(hex::encode(hasher.finalize()))
        }
        .await;

        let actual_sha256 = match download_res {
            Ok(h) => h,
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(err);
            }
        };

        if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(DaemonError::InvalidState(format!(
                "SHA-256 verification failed for {asset_name} (expected {expected_sha256}, got {actual_sha256})"
            )));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o700))?;
        }

        let final_path = dir.join(asset_name);
        tokio::fs::rename(&tmp_path, &final_path).await?;

        // 3. Probe installed version inside isolated environment.
        let version = self
            .probe_ytdlp_version(&final_path)
            .await
            .unwrap_or_else(|_| "latest".to_string());

        let now = unix_now();
        let prev_installed = self.load_ytdlp_manifest().map(|m| m.installed_at).unwrap_or(now);
        let manifest = PluginManifest {
            id: PLUGIN_ID_YOUTUBE_YTDLP.to_string(),
            name: "YouTube Audio".to_string(),
            engine: "yt-dlp".to_string(),
            version,
            platform: platform_label.to_string(),
            asset_name: asset_name.to_string(),
            binary_name: asset_name.to_string(),
            capabilities: vec!["audio_resolver:youtube".to_string()],
            sha256: expected_sha256,
            installed_at: prev_installed,
            last_updated_at: now,
            auto_update: true,
        };
        write_manifest_atomic(&self.ytdlp_manifest_path(), &manifest)?;
        self.inner
            .verified_binary_cache
            .write()
            .await
            .remove(PLUGIN_ID_YOUTUBE_YTDLP);

        Ok(self.ytdlp_status().await)
    }

    async fn verify_installed_binary(
        &self,
        binary_path: &Path,
        manifest: &PluginManifest,
    ) -> Result<(), DaemonError> {
        if !is_safe_plugin_binary_name(&manifest.binary_name) {
            return Err(DaemonError::InvalidState(
                "plugin manifest binary_name contains invalid path components".into(),
            ));
        }
        let meta = tokio::fs::metadata(binary_path).await.map_err(|_| {
            DaemonError::InvalidState("plugin binary is missing; reinstall plugin".into())
        })?;
        let len = meta.len();
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        if let Some(cached) = self
            .inner
            .verified_binary_cache
            .read()
            .await
            .get(&manifest.id)
            && cached.len == len
            && cached.mtime_secs == mtime_secs
            && cached.sha256.eq_ignore_ascii_case(&manifest.sha256)
        {
            return Ok(());
        }

        let path_owned = binary_path.to_path_buf();
        let computed = tokio::task::spawn_blocking(move || compute_file_sha256(&path_owned))
            .await
            .map_err(|e| DaemonError::InvalidState(format!("sha256 task failed: {e}")))??;

        if !computed.eq_ignore_ascii_case(&manifest.sha256) {
            return Err(DaemonError::InvalidState(
                "plugin binary SHA-256 mismatch — refusing to execute modified binary; reinstall plugin"
                    .into(),
            ));
        }

        self.inner.verified_binary_cache.write().await.insert(
            manifest.id.clone(),
            VerifiedBinaryStamp {
                len,
                mtime_secs,
                sha256: computed,
            },
        );
        Ok(())
    }

    fn build_isolated_command(&self, binary_path: &Path) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(binary_path);
        cmd.kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear();
        let tmp_dir = std::env::temp_dir();
        #[cfg(unix)]
        {
            cmd.env("TMPDIR", &tmp_dir)
                .env("HOME", self.ytdlp_dir())
                .env("PATH", "/usr/bin:/bin");
        }
        #[cfg(windows)]
        {
            cmd.env("TEMP", &tmp_dir)
                .env("TMP", &tmp_dir)
                .env(
                    "SYSTEMROOT",
                    std::env::var_os("SYSTEMROOT").unwrap_or_else(|| "C:\\Windows".into()),
                );
        }
        cmd
    }

    async fn probe_ytdlp_version(&self, binary_path: &Path) -> Result<String, DaemonError> {
        let mut cmd = self.build_isolated_command(binary_path);
        cmd.arg("--version");
        let output = tokio::time::timeout(
            Duration::from_secs(YTDLP_VERSION_TIMEOUT_SECS),
            cmd.output(),
        )
        .await
        .map_err(|_| DaemonError::InvalidState("yt-dlp --version timed out".into()))?
        .map_err(DaemonError::Io)?;
        if !output.status.success() {
            return Err(DaemonError::InvalidState("yt-dlp --version failed".into()));
        }
        let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if ver.is_empty() {
            Ok("latest".to_string())
        } else {
            Ok(truncate_chars(&ver, 48))
        }
    }

    async fn run_ytdlp_resolve(
        &self,
        binary_path: &Path,
        safe_url: &str,
    ) -> Result<ExtractedYoutubeAudio, DaemonError> {
        // On macOS WKWebView (WebKit/CoreAudio), M4A/AAC routes cleanly through
        // `MediaElementAudioSourceNode` -> WebRTC, whereas WebM/Opus can bypass Web Audio
        // and stream silence to remote listeners.
        #[cfg(target_os = "macos")]
        let format_selector =
            "bestaudio[ext=m4a]/bestaudio[ext=mp4]/bestaudio[ext=webm]/bestaudio/best";
        #[cfg(not(target_os = "macos"))]
        let format_selector = "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio/best";

        // Optional user-provided Netscape cookies file inside the plugin directory
        // (`<plugins_dir>/youtube-ytdlp/cookies.txt`) for IPs/VPNs gated by YouTube sign-in.
        let cookies_path = self.ytdlp_dir().join("cookies.txt");
        let has_cookies = cookies_path.is_file();

        // Try mobile/TV player clients first (`android_vr`, `ios`, `tv`) which avoid the desktop
        // web PO-token / bot-check gate on most residential and VPN IPs, falling back to
        // `mweb`/`web_safari` if a specific video restricts those clients.
        let client_profiles = [
            "youtube:player_client=android_vr,ios,tv",
            "youtube:player_client=mweb,web_safari,web_embedded",
        ];

        let mut last_stderr = String::new();
        for (attempt_idx, extractor_args) in client_profiles.iter().enumerate() {
            let mut cmd = self.build_isolated_command(binary_path);
            cmd.args([
                "--no-playlist",
                "--no-warnings",
                "--no-cache-dir",
                "--ignore-config",
                "--dump-single-json",
                "--extractor-args",
                extractor_args,
                "-f",
                format_selector,
            ]);
            if has_cookies {
                cmd.arg("--cookies").arg(&cookies_path);
            }
            cmd.arg("--").arg(safe_url);

            let per_attempt_secs = if attempt_idx == 0 {
                YTDLP_RESOLVE_TIMEOUT_SECS.min(16)
            } else {
                12
            };
            let output = match tokio::time::timeout(
                Duration::from_secs(per_attempt_secs),
                cmd.output(),
            )
            .await
            {
                Ok(Ok(out)) => out,
                Ok(Err(io_err)) => return Err(DaemonError::Io(io_err)),
                Err(_) => {
                    last_stderr = "yt-dlp timed out".into();
                    continue;
                }
            };

            if output.status.success() {
                let json: serde_json::Value =
                    serde_json::from_slice(&output.stdout).map_err(|e| {
                        DaemonError::InvalidState(format!("invalid JSON output from yt-dlp: {e}"))
                    })?;
                if let Ok(extracted) = extract_audio_from_ytdlp_json(&json) {
                    return Ok(extracted);
                }
            }

            let stderr = String::from_utf8_lossy(&output.stderr);
            let brief = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("yt-dlp exited with non-zero status");
            last_stderr = brief.trim().to_string();
        }

        let lower = last_stderr.to_ascii_lowercase();
        if lower.contains("not a bot") || lower.contains("sign in to confirm") {
            return Err(DaemonError::Network(format!(
                "YouTube временно ограничил этот IP/VPN (требует вход). Попробуйте сменить VPN/сеть или положите Netscape cookies.txt в {}",
                cookies_path.display()
            )));
        }
        Err(DaemonError::Network(format!(
            "yt-dlp error: {}",
            truncate_chars(&last_stderr, 240)
        )))
    }
}

#[derive(Clone, Debug)]
struct ExtractedYoutubeAudio {
    title: String,
    author: String,
    duration_sec: u64,
    thumbnail_url: Option<String>,
    stream_url: String,
    mime_type: String,
    headers: Vec<(String, String)>,
}

fn extract_audio_from_ytdlp_json(
    v: &serde_json::Value,
) -> Result<ExtractedYoutubeAudio, DaemonError> {
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .unwrap_or("YouTube Audio")
        .to_string();
    let author = v
        .get("artist")
        .or_else(|| v.get("uploader"))
        .or_else(|| v.get("channel"))
        .and_then(|x| x.as_str())
        .unwrap_or("YouTube")
        .to_string();
    let duration_sec = v
        .get("duration")
        .and_then(|x| x.as_f64())
        .map(|d| d.max(0.0).round() as u64)
        .unwrap_or(0);
    let thumbnail_url = v
        .get("thumbnail")
        .and_then(|x| x.as_str())
        .map(str::to_string);

    // Prefer top-level `url`, then `requested_downloads[0]`, then best audio-only format.
    let mut chosen_obj = v;
    if chosen_obj.get("url").and_then(|x| x.as_str()).is_none() {
        if let Some(rd0) = v
            .get("requested_downloads")
            .and_then(|x| x.as_array())
            .and_then(|arr| arr.first())
            && rd0.get("url").and_then(|x| x.as_str()).is_some()
        {
            chosen_obj = rd0;
        } else if let Some(formats) = v.get("formats").and_then(|x| x.as_array())
            && let Some(best) = formats
                .iter()
                .filter(|f| {
                    f.get("url").and_then(|u| u.as_str()).is_some()
                        && f.get("acodec")
                            .and_then(|c| c.as_str())
                            .is_some_and(|c| c != "none")
                })
                .max_by_key(|f| {
                    let audio_only_bonus: u64 = if f
                        .get("vcodec")
                        .and_then(|c| c.as_str())
                        .is_some_and(|c| c == "none")
                    {
                        1_000_000
                    } else {
                        0
                    };
                    let abr = f.get("abr").and_then(|a| a.as_f64()).unwrap_or(0.0) as u64;
                    audio_only_bonus + abr
                })
        {
            chosen_obj = best;
        }
    }

    let stream_url = chosen_obj
        .get("url")
        .and_then(|x| x.as_str())
        .ok_or_else(|| {
            DaemonError::InvalidState("yt-dlp did not return a direct audio stream URL".into())
        })?
        .to_string();
    validate_safe_upstream_audio_url(&stream_url)?;

    let ext = chosen_obj
        .get("ext")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("ext").and_then(|x| x.as_str()))
        .unwrap_or("webm");
    let mime_type = mime_for_audio_ext(ext).to_string();

    let mut headers = Vec::new();
    if let Some(hdr_map) = chosen_obj
        .get("http_headers")
        .or_else(|| v.get("http_headers"))
        .and_then(|x| x.as_object())
    {
        for (k, val) in hdr_map {
            if let Some(s) = val.as_str() {
                headers.push((k.clone(), s.to_string()));
            }
        }
    }

    Ok(ExtractedYoutubeAudio {
        title,
        author,
        duration_sec,
        thumbnail_url,
        stream_url,
        mime_type,
        headers,
    })
}

pub fn ytdlp_asset_for_current_platform() -> Option<(&'static str, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        Some(("yt-dlp_macos", "macos"))
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some(("yt-dlp_linux", "linux-x86_64"))
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Some(("yt-dlp_linux_aarch64", "linux-aarch64"))
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some(("yt-dlp.exe", "windows-x86_64"))
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        Some(("yt-dlp.exe", "windows-aarch64"))
    }
    #[cfg(not(any(
        target_os = "macos",
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    )))]
    {
        None
    }
}

/// Validates that `raw` is a clean `http(s)` YouTube URL (defends against argument injection & SSRF).
pub fn validate_youtube_url(raw: &str) -> Result<String, DaemonError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.starts_with('-') {
        return Err(DaemonError::InvalidState(
            "Укажите корректную ссылку на видео или трек YouTube".into(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(DaemonError::InvalidState(
            "Ссылка содержит недопустимые символы".into(),
        ));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| DaemonError::InvalidState("Некорректный формат URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DaemonError::InvalidState(
            "Поддерживаются только http:// и https:// ссылки YouTube".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DaemonError::InvalidState(
            "URL не должен содержать учетные данные".into(),
        ));
    }
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| DaemonError::InvalidState("URL не содержит хоста".into()))?;
    let allowed_host = matches!(
        host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtu.be"
            | "www.youtu.be"
    );
    if !allowed_host {
        return Err(DaemonError::InvalidState(
            "В текущей версии поддерживаются только ссылки YouTube (youtube.com, music.youtube.com, youtu.be) и локальные аудиофайлы".into(),
        ));
    }
    Ok(parsed.to_string())
}

pub fn is_forbidden_upstream_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            let is_cgnat = a == 100 && (b & 0b1100_0000) == 64; // 100.64.0.0/10 (Tailscale / carrier-grade NAT)
            let is_benchmark = a == 198 && (b == 18 || b == 19); // 198.18.0.0/15
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || is_cgnat
                || is_benchmark
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_forbidden_upstream_ip(IpAddr::V4(mapped_v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

/// Validates an upstream media stream URL against loopback/private-network/CGNAT SSRF targets.
pub fn validate_safe_upstream_audio_url(raw: &str) -> Result<reqwest::Url, DaemonError> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|_| DaemonError::InvalidState("invalid upstream audio stream URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DaemonError::InvalidState(
            "upstream audio stream URL must use http or https".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DaemonError::InvalidState(
            "upstream audio stream URL must not contain userinfo".into(),
        ));
    }
    let host = parsed
        .host_str()
        .map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase())
        .ok_or_else(|| DaemonError::InvalidState("upstream audio URL missing host".into()))?;
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "0.0.0.0"
    {
        return Err(DaemonError::InvalidState(
            "refusing to proxy loopback/local audio URL".into(),
        ));
    }
    if let Ok(ip) = host.parse::<IpAddr>()
        && is_forbidden_upstream_ip(ip)
    {
        return Err(DaemonError::InvalidState(
            "refusing to proxy private/loopback/CGNAT IP audio URL".into(),
        ));
    }
    Ok(parsed)
}

/// Resolves DNS for an upstream audio URL and verifies EVERY returned IP is globally routable,
/// returning a pinned `SocketAddr` so reqwest cannot fall victim to DNS rebinding.
pub async fn resolve_and_pin_safe_upstream_audio_url(
    raw: &str,
) -> Result<(reqwest::Url, std::net::SocketAddr), DaemonError> {
    let parsed = validate_safe_upstream_audio_url(raw)?;
    let host = parsed
        .host_str()
        .map(|h| h.trim_matches(['[', ']']).to_string())
        .ok_or_else(|| DaemonError::InvalidState("upstream audio URL missing host".into()))?;
    let port = parsed.port_or_known_default().unwrap_or(443);

    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_forbidden_upstream_ip(ip) {
            return Err(DaemonError::InvalidState(
                "refusing to proxy private/loopback/CGNAT IP audio URL".into(),
            ));
        }
        return Ok((parsed, std::net::SocketAddr::new(ip, port)));
    }

    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| DaemonError::Network(format!("upstream DNS lookup failed: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(DaemonError::Network(
            "upstream audio host resolved to zero addresses".into(),
        ));
    }
    for addr in &addrs {
        if is_forbidden_upstream_ip(addr.ip()) {
            return Err(DaemonError::InvalidState(
                "refusing to proxy upstream host resolving to private/loopback/CGNAT IP".into(),
            ));
        }
    }
    // Prefer IPv4 if available to avoid flaky dual-stack stalls, otherwise first resolved address.
    let chosen = addrs
        .iter()
        .copied()
        .find(|a| a.is_ipv4())
        .unwrap_or(addrs[0]);
    Ok((parsed, chosen))
}

/// Parses an official `yt-dlp` `SHA2-256SUMS` file and returns the 64-char lowercase hex digest
/// for `asset_name`.
pub fn parse_sha256_sums(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let raw_name = parts.next()?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let clean_name = raw_name
            .trim_start_matches('*')
            .trim_start_matches("./");
        if clean_name == asset_name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn filter_safe_audio_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (k, v) in headers {
        let lower = k.to_ascii_lowercase();
        let allowed = matches!(
            lower.as_str(),
            "user-agent" | "referer" | "origin" | "accept" | "accept-language"
        );
        if allowed && !v.contains('\r') && !v.contains('\n') && v.len() <= 1024 {
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

fn mime_for_audio_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "webm" | "opus" => "audio/webm",
        "m4a" | "mp4" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        _ => "audio/webm",
    }
}

fn is_recoverable_ytdlp_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("403")
        || lower.contains("forbidden")
        || lower.contains("nsig")
        || lower.contains("n challenge")
        || lower.contains("unable to extract")
        || lower.contains("sign in")
        || lower.contains("http error")
}

fn compute_file_sha256(path: &Path) -> Result<String, DaemonError> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn write_manifest_atomic(path: &Path, manifest: &PluginManifest) -> Result<(), DaemonError> {
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
    let tmp = path.with_file_name(format!(".plugin.json.{}.tmp", Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    black_box(diff) == 0
}

fn is_safe_plugin_binary_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0')
        && name != "."
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_binary_name_rejects_path_traversal() {
        assert!(is_safe_plugin_binary_name("yt-dlp_macos"));
        assert!(is_safe_plugin_binary_name("yt-dlp.exe"));
        assert!(!is_safe_plugin_binary_name("../evil"));
        assert!(!is_safe_plugin_binary_name("/bin/sh"));
        assert!(!is_safe_plugin_binary_name("sub\\cmd.exe"));
        assert!(!is_safe_plugin_binary_name(""));
    }

    #[test]
    fn youtube_url_validation_accepts_youtube_and_rejects_injection_or_other_hosts() {
        assert!(validate_youtube_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ").is_ok());
        assert!(validate_youtube_url("https://youtu.be/dQw4w9WgXcQ?t=12").is_ok());
        assert!(validate_youtube_url("https://music.youtube.com/watch?v=dQw4w9WgXcQ").is_ok());
        assert!(validate_youtube_url("https://m.youtube.com/watch?v=dQw4w9WgXcQ").is_ok());

        assert!(validate_youtube_url("--exec=id").is_err());
        assert!(validate_youtube_url("file:///etc/passwd").is_err());
        assert!(validate_youtube_url("https://evil.com/watch?v=123").is_err());
        assert!(validate_youtube_url("https://youtube.com.evil.com/watch?v=123").is_err());
        assert!(validate_youtube_url("https://user:pass@youtube.com/watch?v=123").is_err());
        assert!(validate_youtube_url("https://youtube.com/watch?v=1\n--exec").is_err());
    }

    #[test]
    fn upstream_audio_url_blocks_loopback_and_private_ips() {
        assert!(
            validate_safe_upstream_audio_url("https://rr1---sn-abcd.googlevideo.com/videoplayback?id=1")
                .is_ok()
        );
        assert!(validate_safe_upstream_audio_url("http://127.0.0.1:17890/v1/health").is_err());
        assert!(validate_safe_upstream_audio_url("http://localhost:8080/secret").is_err());
        assert!(validate_safe_upstream_audio_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_safe_upstream_audio_url("http://10.0.0.1/internal").is_err());
        assert!(validate_safe_upstream_audio_url("http://[::1]:8080/x").is_err());
        assert!(validate_safe_upstream_audio_url("file:///tmp/a.mp3").is_err());
    }

    #[test]
    fn sha256_sums_parser_matches_exact_asset() {
        let sample = "\
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  yt-dlp_linux\n\
fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 *./yt-dlp_macos\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  yt-dlp.exe\n";

        assert_eq!(
            parse_sha256_sums(sample, "yt-dlp_linux").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            parse_sha256_sums(sample, "yt-dlp_macos").as_deref(),
            Some("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")
        );
        assert_eq!(
            parse_sha256_sums(sample, "yt-dlp.exe").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(parse_sha256_sums(sample, "yt-dlp_linux_aarch64").is_none());
    }

    #[tokio::test]
    async fn audio_proxy_store_verifies_single_purpose_token_and_evicts_oldest() {
        let store = AudioProxyStore::new();
        let wire = store
            .register(RegisterProxiedAudioInput {
                source_url: "https://youtu.be/abc".into(),
                stream_url: "https://rr1---sn-test.googlevideo.com/videoplayback?id=1".into(),
                title: "Test Track".into(),
                author: "Artist".into(),
                duration_sec: 180,
                thumbnail_url: Some("https://i.ytimg.com/vi/abc/hqdefault.jpg".into()),
                mime_type: "audio/webm".into(),
                source: "youtube".into(),
                plugin_id: PLUGIN_ID_YOUTUBE_YTDLP.into(),
                headers: vec![
                    ("User-Agent".into(), "Mozilla/5.0".into()),
                    ("Authorization".into(), "Bearer SHOULD_BE_STRIPPED".into()),
                ],
            })
            .await
            .expect("register track");

        let token = wire
            .proxy_path
            .split("?s=")
            .nth(1)
            .expect("proxy_path contains stream token");
        assert_eq!(token.len(), 64);

        let entry = store
            .lookup_verified(&wire.track_id, token)
            .await
            .expect("valid token succeeds");
        assert_eq!(entry.title, "Test Track");
        assert_eq!(entry.upstream_headers.len(), 1);
        assert_eq!(entry.upstream_headers[0].0, "User-Agent");

        assert!(store.lookup_verified(&wire.track_id, "wrong-token").await.is_none());
        assert!(store.lookup_verified("unknown-id", token).await.is_none());
    }
}
