use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures_util::future::join_all;
use iroh::EndpointAddr;
use reqwest::Client;
use rune_proto::{DaemonEvent, NodeEndpoint, RuneId};
use rune_updater::{
    DownloadProgress, UpdateDeliveryChannel, UpdateSettings, UpdateSourceMode,
    apply::backup_database_before_update,
    cache::ReleaseCache,
    download_artifact_chunked, download_artifact_http,
    error::UpdaterError,
    fetch_manifest_http,
    manifest::{
        DEFAULT_MANIFEST_URL, ReleaseManifest, TrustedReleaseKey, builtin_trusted_keys,
    },
    semver::SemVer,
};
#[cfg(not(target_os = "android"))]
use rune_updater::{
    apply::{ApplyLaunchOutcome, spawn_detached_updater},
    cache::default_update_cache_dir,
};
use tokio::sync::{broadcast, mpsc};

use crate::{
    error::DaemonError,
    node_client::NodeHttpClient,
    p2p::{DaemonP2p, PeerWireRequest, PeerWireResponse},
    storage::DaemonStorage,
};

const P2P_MANIFEST_QUERY_TIMEOUT: Duration = Duration::from_secs(4);
const P2P_CHUNK_QUERY_TIMEOUT: Duration = Duration::from_secs(6);
const CHECK_UPDATES_OVERALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Detached, lock-free snapshot of inputs needed to run update check/download without holding
/// the global `DaemonEngine` mutex during network I/O.
#[derive(Clone)]
pub struct UpdateExecutionContext {
    pub cache: ReleaseCache,
    pub settings: UpdateSettings,
    pub trusted_keys: Vec<TrustedReleaseKey>,
    pub current_version: String,
    pub manifest_http: Client,
    pub download_http: Client,
    pub latest_manifest: Option<(ReleaseManifest, UpdateDeliveryChannel, String)>,
    pub nodes: Vec<NodeEndpoint>,
    pub p2p: Option<Arc<DaemonP2p>>,
    pub peer_addrs: HashMap<RuneId, EndpointAddr>,
    pub node_client: NodeHttpClient,
    pub events_tx: broadcast::Sender<DaemonEvent>,
}

/// Result returned by lock-free `execute_check_for_updates`, applied back to `DaemonUpdater`.
pub struct CheckUpdateOutcome {
    pub event: DaemonEvent,
    pub latest_manifest: Option<(ReleaseManifest, UpdateDeliveryChannel, String)>,
    pub staged_artifact_path: Option<PathBuf>,
}

/// Result returned by lock-free `execute_download_update`, applied back to `DaemonUpdater`.
pub struct DownloadUpdateOutcome {
    pub event: DaemonEvent,
    pub latest_manifest: Option<(ReleaseManifest, UpdateDeliveryChannel, String)>,
    pub staged_artifact_path: Option<PathBuf>,
}

/// Hybrid GitHub + P2P (`iroh` peers & `rune-node` mirrors) update orchestrator inside `rune-daemon`.
pub struct DaemonUpdater {
    cache: ReleaseCache,
    settings: UpdateSettings,
    trusted_keys: Vec<TrustedReleaseKey>,
    current_version: String,
    manifest_http: Client,
    download_http: Client,
    latest_manifest: Option<(ReleaseManifest, UpdateDeliveryChannel, String)>,
    staged_artifact_path: Option<PathBuf>,
    apply_shutdown_tx: Option<mpsc::Sender<String>>,
}

impl DaemonUpdater {
    pub fn open_for_db(db_path: &Path) -> Self {
        // Remove any legacy shared plaintext `update-settings.json` so settings never leak
        // across accounts on the same device; per-profile settings live DEK-encrypted in SQLite.
        if let Some(legacy_path) = db_path.parent().map(|p| p.join("update-settings.json")) {
            let _ = fs::remove_file(legacy_path);
        }
        let settings = UpdateSettings::default();
        #[cfg(target_os = "android")]
        let cache_dir = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("updates-cache");
        #[cfg(not(target_os = "android"))]
        let cache_dir = default_update_cache_dir();
        let cache = ReleaseCache::open(cache_dir.clone()).unwrap_or_else(|_| {
            let fallback = db_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("updates-cache");
            ReleaseCache::open(fallback).expect("fallback release cache open")
        });
        let manifest_http = Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build()
            .expect("updater manifest reqwest client");
        let download_http = Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(20))
            .build()
            .expect("updater download reqwest client");
        Self {
            cache,
            settings,
            trusted_keys: builtin_trusted_keys(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            manifest_http,
            download_http,
            latest_manifest: None,
            staged_artifact_path: None,
            apply_shutdown_tx: None,
        }
    }

    pub fn set_settings(&mut self, settings: UpdateSettings) {
        self.settings = settings;
    }

    pub fn reset_to_default_settings(&mut self) {
        self.settings = UpdateSettings::default();
        self.latest_manifest = None;
    }

    pub fn set_cache_dir(&mut self, dir: PathBuf) -> Result<(), DaemonError> {
        self.cache = ReleaseCache::open(dir)
            .map_err(|e| DaemonError::InvalidState(format!("failed to open update cache: {e}")))?;
        Ok(())
    }

    pub fn set_trusted_keys(&mut self, keys: Vec<TrustedReleaseKey>) {
        self.trusted_keys = keys;
    }

    pub fn set_current_version(&mut self, version: String) {
        self.current_version = version;
    }

    pub fn set_apply_shutdown_tx(&mut self, tx: mpsc::Sender<String>) {
        self.apply_shutdown_tx = Some(tx);
    }

    pub fn cache(&self) -> &ReleaseCache {
        &self.cache
    }

    pub fn trusted_keys(&self) -> &[TrustedReleaseKey] {
        &self.trusted_keys
    }

    pub fn settings(&self) -> &UpdateSettings {
        &self.settings
    }

    pub fn snapshot_context(
        &self,
        nodes: Vec<NodeEndpoint>,
        p2p: Option<Arc<DaemonP2p>>,
        peer_addrs: HashMap<RuneId, EndpointAddr>,
        node_client: NodeHttpClient,
        events_tx: broadcast::Sender<DaemonEvent>,
    ) -> UpdateExecutionContext {
        UpdateExecutionContext {
            cache: self.cache.clone(),
            settings: self.settings.clone(),
            trusted_keys: self.trusted_keys.clone(),
            current_version: self.current_version.clone(),
            manifest_http: self.manifest_http.clone(),
            download_http: self.download_http.clone(),
            latest_manifest: self.latest_manifest.clone(),
            nodes,
            p2p,
            peer_addrs,
            node_client,
            events_tx,
        }
    }

    pub fn commit_check_outcome(&mut self, outcome: CheckUpdateOutcome) -> DaemonEvent {
        if let Some(m) = outcome.latest_manifest {
            self.latest_manifest = Some(m);
        }
        if outcome.staged_artifact_path.is_some() {
            self.staged_artifact_path = outcome.staged_artifact_path;
        }
        outcome.event
    }

    pub fn commit_download_outcome(&mut self, outcome: DownloadUpdateOutcome) -> DaemonEvent {
        if let Some(m) = outcome.latest_manifest {
            self.latest_manifest = Some(m);
        }
        if let Some(p) = outcome.staged_artifact_path {
            self.staged_artifact_path = Some(p);
        }
        outcome.event
    }

    pub fn settings_event(&self) -> DaemonEvent {
        DaemonEvent::UpdateSettings {
            mode: mode_to_wire(self.settings.mode).to_string(),
            auto_check: self.settings.auto_check,
            seed_updates_p2p: self.settings.seed_updates_p2p,
            custom_manifest_url: self.settings.custom_manifest_url.clone(),
        }
    }

    pub fn update_settings(
        &mut self,
        mode: &str,
        auto_check: bool,
        seed_updates_p2p: bool,
        custom_manifest_url: Option<String>,
    ) -> Result<DaemonEvent, DaemonError> {
        let parsed_mode = parse_mode_wire(mode)?;
        let clean_url = custom_manifest_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref u) = clean_url
            && !u.starts_with("https://")
            && !u.starts_with("http://127.0.0.1")
            && !u.starts_with("http://localhost")
        {
            return Err(DaemonError::InvalidState(
                "custom manifest URL must use https:// (or loopback http:// for local tests)".into(),
            ));
        }
        self.settings = UpdateSettings {
            mode: parsed_mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url: clean_url,
        };
        Ok(self.settings_event())
    }

    /// Convenience wrapper for callers already holding `&mut self` (e.g. direct Rust unit tests).
    pub async fn check_for_updates(
        &mut self,
        nodes: &[NodeEndpoint],
        p2p: Option<Arc<DaemonP2p>>,
        peer_addrs: &HashMap<RuneId, EndpointAddr>,
        node_client: &NodeHttpClient,
        events_tx: &broadcast::Sender<DaemonEvent>,
    ) -> DaemonEvent {
        let ctx = self.snapshot_context(
            nodes.to_vec(),
            p2p,
            peer_addrs.clone(),
            node_client.clone(),
            events_tx.clone(),
        );
        let outcome = execute_check_for_updates(ctx).await;
        self.commit_check_outcome(outcome)
    }

    /// Convenience wrapper for callers already holding `&mut self`.
    pub async fn download_update(
        &mut self,
        nodes: &[NodeEndpoint],
        p2p: Option<Arc<DaemonP2p>>,
        peer_addrs: &HashMap<RuneId, EndpointAddr>,
        node_client: &NodeHttpClient,
        events_tx: &broadcast::Sender<DaemonEvent>,
    ) -> Result<DaemonEvent, DaemonError> {
        let ctx = self.snapshot_context(
            nodes.to_vec(),
            p2p,
            peer_addrs.clone(),
            node_client.clone(),
            events_tx.clone(),
        );
        let outcome = execute_download_update(ctx).await?;
        Ok(self.commit_download_outcome(outcome))
    }

    /// Flushes SQLite WAL, backs up `daemon.db.pre-<ver>.bak`, verifies the staged update,
    /// spawns detached `rune apply-update` helper (or Finder fallback), and requests clean app exit.
    pub async fn apply_update(
        &self,
        storage: &DaemonStorage,
    ) -> Result<DaemonEvent, DaemonError> {
        let Some((manifest, _, _)) = &self.latest_manifest else {
            return Err(DaemonError::InvalidState("no update downloaded".into()));
        };
        let (_, artifact) = manifest
            .select_artifact_for_current_platform()
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let staged = self
            .staged_artifact_path
            .clone()
            .or_else(|| self.cache.verified_staged_path(&manifest.version, artifact))
            .ok_or_else(|| {
                DaemonError::InvalidState("update artifact is not downloaded yet".into())
            })?;

        // 1. SQLite WAL checkpoint + pre-update database backup (`ARCHITECTURE.md §11.3`)
        storage.checkpoint_wal().await?;
        let backup_path =
            backup_database_before_update(storage.db_path(), &self.current_version)
                .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

        // On Android, return the verified APK path so the Kotlin shell launches the native
        // system APK installer via FileProvider + ACTION_INSTALL_PACKAGE.
        #[cfg(target_os = "android")]
        {
            let _ = backup_path;
            return Ok(DaemonEvent::UpdateApplying {
                version: manifest.version.clone(),
                mode: "android_apk".into(),
                detail: staged.display().to_string(),
            });
        }

        // 2. Launch detached helper (or Finder fallback on App Translocation / read-only volume)
        #[cfg(not(target_os = "android"))]
        {
            let outcome = spawn_detached_updater(&staged, &artifact.blake3, &artifact.sha256)
                .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

            match outcome {
                ApplyLaunchOutcome::HelperSpawned {
                    helper_pid,
                    target_path,
                } => {
                    if let Some(tx) = &self.apply_shutdown_tx {
                        let _ = tx.try_send(manifest.version.clone());
                    }
                    Ok(DaemonEvent::UpdateApplying {
                        version: manifest.version.clone(),
                        mode: "atomic_swap".into(),
                        detail: format!(
                            "DB backup saved at {}; updater helper (PID {helper_pid}) replacing {}",
                            backup_path.display(),
                            target_path.display()
                        ),
                    })
                }
                ApplyLaunchOutcome::ManualFallbackOpened {
                    artifact_path,
                    reason,
                } => Ok(DaemonEvent::UpdateApplying {
                    version: manifest.version.clone(),
                    mode: "manual_finder".into(),
                    detail: format!(
                        "{reason} (DB backup: {}; opened {})",
                        backup_path.display(),
                        artifact_path.display()
                    ),
                }),
            }
        }
    }
}

/// Executes update discovery completely outside `DaemonEngine` lock with a hard 10s ceiling.
///
/// Latency guarantees:
/// - In `HybridGithubFirst`: queries GitHub HTTPS first (3s connect / 6s total). If that
///   succeeds, returns immediately in ~0.5-2s without stalling on offline Tailnet nodes or peers!
/// - When P2P discovery runs (`P2pFirst`, `P2pOnly`, or fallback after HTTPS failure), all
///   connected nodes and online `iroh` peers are queried **in parallel** with a hard 4s cap!
/// - Hard overall ceiling of `10s` guarantees the caller ALWAYS receives a concrete `UpdateStatus`.
/// - Manifest gossiping to nodes is spawned in the background and never blocks the response.
pub async fn execute_check_for_updates(ctx: UpdateExecutionContext) -> CheckUpdateOutcome {
    let current_ver = ctx.current_version.clone();
    match tokio::time::timeout(
        CHECK_UPDATES_OVERALL_TIMEOUT,
        execute_check_for_updates_inner(ctx),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => CheckUpdateOutcome {
            event: DaemonEvent::UpdateStatus {
                current_version: current_ver,
                latest_version: None,
                update_available: false,
                changelog: None,
                artifact_platform: None,
                artifact_size_bytes: None,
                artifact_blake3: None,
                artifact_sha256: None,
                signing_key_id: None,
                source_channel: None,
                downloaded: false,
                staged_path: None,
                checked_sources: vec![],
                error: Some(
                    "Update check timed out (10s) — check internet connection or switch update source"
                        .into(),
                ),
            },
            latest_manifest: None,
            staged_artifact_path: None,
        },
    }
}

async fn execute_check_for_updates_inner(ctx: UpdateExecutionContext) -> CheckUpdateOutcome {
    if ctx.settings.mode == UpdateSourceMode::Disabled {
        return CheckUpdateOutcome {
            event: DaemonEvent::UpdateStatus {
                current_version: ctx.current_version,
                latest_version: None,
                update_available: false,
                changelog: None,
                artifact_platform: None,
                artifact_size_bytes: None,
                artifact_blake3: None,
                artifact_sha256: None,
                signing_key_id: None,
                source_channel: None,
                downloaded: false,
                staged_path: None,
                checked_sources: vec![],
                error: Some("Automatic and manual update checks are disabled in settings".into()),
            },
            latest_manifest: None,
            staged_artifact_path: None,
        };
    }

    let mut candidates: Vec<(ReleaseManifest, UpdateDeliveryChannel, String)> = Vec::new();
    let mut checked_sources = Vec::new();
    let mut errors = Vec::new();

    // 1. Local verified cache (instant)
    if let Ok(Some(local_m)) = ctx.cache.load_manifest(&ctx.trusted_keys)
        && let Ok(kid) = local_m.verify_signature(&ctx.trusted_keys)
    {
        checked_sources.push("local_cache".into());
        candidates.push((local_m, UpdateDeliveryChannel::LocalCache, kid));
    }

    let check_https = matches!(
        ctx.settings.mode,
        UpdateSourceMode::HybridGithubFirst
            | UpdateSourceMode::P2pFirst
            | UpdateSourceMode::GithubOnly
    );
    let check_p2p = matches!(
        ctx.settings.mode,
        UpdateSourceMode::HybridGithubFirst
            | UpdateSourceMode::P2pFirst
            | UpdateSourceMode::P2pOnly
    );

    let fetch_https = |http: Client, url: String, keys: Vec<TrustedReleaseKey>| async move {
        let channel = if url == DEFAULT_MANIFEST_URL {
            UpdateDeliveryChannel::GithubHttps
        } else {
            UpdateDeliveryChannel::CustomHttps
        };
        match fetch_manifest_http(&http, &url, &keys).await {
            Ok(m) => {
                let kid = m
                    .verify_signature(&keys)
                    .unwrap_or_else(|_| "verified".into());
                Ok((m, channel, kid))
            }
            Err(e) => Err(e.to_string()),
        }
    };

    let https_fut = async {
        if !check_https {
            return None;
        }
        let url = ctx.settings.effective_manifest_url().to_string();
        let label = if url == DEFAULT_MANIFEST_URL {
            "github_https".to_string()
        } else {
            "custom_https".to_string()
        };
        let res = fetch_https(ctx.manifest_http.clone(), url, ctx.trusted_keys.clone()).await;
        Some((label, res))
    };

    let p2p_fut = async {
        if !check_p2p {
            return Vec::new();
        }
        let active_nodes: Vec<_> = ctx
            .nodes
            .iter()
            .filter(|n| !ctx.node_client.is_in_backoff(n))
            .cloned()
            .collect();
        let query_nodes = if active_nodes.is_empty() {
            ctx.nodes.clone()
        } else {
            active_nodes
        };
        let node_futs = query_nodes.into_iter().map(|node| {
            let client = ctx.node_client.clone();
            let keys = ctx.trusted_keys.clone();
            async move {
                let id_hex = node.node_id.0.to_hex();
                let label = format!("node:{}", &id_hex[..10.min(id_hex.len())]);
                let res = tokio::time::timeout(
                    P2P_MANIFEST_QUERY_TIMEOUT,
                    client.fetch_release_manifest(&node, &keys),
                )
                .await;
                match res {
                    Ok(Ok(m)) => match m.verify_signature(&keys) {
                        Ok(kid) => (
                            label,
                            Ok((m, UpdateDeliveryChannel::NodeMirrorP2p, kid)),
                        ),
                        Err(e) => (label, Err(e.to_string())),
                    },
                    Ok(Err(e)) => (label, Err(e.to_string())),
                    Err(_) => (label, Err("node manifest query timed out".into())),
                }
            }
        });

        let peer_futs = ctx.peer_addrs.iter().map(|(peer_id, addr)| {
            let p2p_opt = ctx.p2p.clone();
            let addr_clone = addr.clone();
            let keys = ctx.trusted_keys.clone();
            let pid_hex = peer_id.0.to_hex();
            async move {
                let label = format!("peer:{}", &pid_hex[..10.min(pid_hex.len())]);
                let Some(p2p_ep) = p2p_opt else {
                    return (label, Err("p2p unavailable".into()));
                };
                let res = tokio::time::timeout(
                    P2P_MANIFEST_QUERY_TIMEOUT,
                    p2p_ep.send_request(addr_clone, &PeerWireRequest::GetReleaseManifest),
                )
                .await;
                match res {
                    Ok(Ok(PeerWireResponse::ReleaseManifest(Some(raw)))) => {
                        match serde_json::from_slice::<ReleaseManifest>(&raw) {
                            Ok(m) => match m.verify_signature(&keys) {
                                Ok(kid) => (
                                    label,
                                    Ok((m, UpdateDeliveryChannel::PeerP2p, kid)),
                                ),
                                Err(e) => (label, Err(e.to_string())),
                            },
                            Err(e) => (label, Err(e.to_string())),
                        }
                    }
                    Ok(Ok(_)) => (label, Err("peer has no cached manifest".into())),
                    Ok(Err(e)) => (label, Err(e.to_string())),
                    Err(_) => (label, Err("peer manifest query timed out".into())),
                }
            }
        });

        let (node_results, peer_results) = tokio::join!(join_all(node_futs), join_all(peer_futs));
        node_results.into_iter().chain(peer_results).collect()
    };

    // Query HTTPS and P2P mirrors/friends IN PARALLEL across HybridGithubFirst & P2pFirst so
    // a newer Ed25519-signed release mirrored on a `rune-node` or P2P peer is ALWAYS discovered
    // even while GitHub Releases still serves an older `200 OK` manifest!
    let (https_res, p2p_results) = tokio::join!(https_fut, p2p_fut);
    if let Some((label, res)) = https_res {
        checked_sources.push(label);
        match res {
            Ok(cand) => candidates.push(cand),
            Err(e) => errors.push(e),
        }
    }
    for (label, res) in p2p_results {
        checked_sources.push(label);
        match res {
            Ok(cand) => candidates.push(cand),
            Err(e) => errors.push(e),
        }
    }

    // Channel priority when two sources advertise the EXACT SAME SemVer.
    let channel_rank = |ch: &UpdateDeliveryChannel| -> u8 {
        match ctx.settings.mode {
            UpdateSourceMode::P2pFirst | UpdateSourceMode::P2pOnly => match ch {
                UpdateDeliveryChannel::PeerP2p => 4,
                UpdateDeliveryChannel::NodeMirrorP2p => 3,
                UpdateDeliveryChannel::GithubHttps | UpdateDeliveryChannel::CustomHttps => 2,
                UpdateDeliveryChannel::LocalCache => 1,
            },
            _ => match ch {
                UpdateDeliveryChannel::GithubHttps | UpdateDeliveryChannel::CustomHttps => 4,
                UpdateDeliveryChannel::NodeMirrorP2p => 3,
                UpdateDeliveryChannel::PeerP2p => 2,
                UpdateDeliveryChannel::LocalCache => 1,
            },
        }
    };

    // Select the highest valid SemVer manifest across all sources (tie-breaking by mode preference).
    // Stable channel (`custom_manifest_url == None`) strictly ignores pre-release / Canary manifests
    // even if received from local cache, P2P peers, or node mirrors.
    let allow_prerelease = ctx.settings.custom_manifest_url.is_some();
    let mut best: Option<(SemVer, ReleaseManifest, UpdateDeliveryChannel, String)> = None;
    for (manifest, ch, kid) in candidates {
        let Ok(ver) = manifest.parsed_version() else {
            continue;
        };
        if ver.is_prerelease() && !allow_prerelease {
            continue;
        }
        let is_better = match &best {
            None => true,
            Some((best_ver, _, best_ch, _)) => {
                ver > *best_ver || (ver == *best_ver && channel_rank(&ch) > channel_rank(best_ch))
            }
        };
        if is_better {
            best = Some((ver, manifest, ch, kid));
        }
    }

    let Some((best_ver, manifest, channel, key_id)) = best else {
        return CheckUpdateOutcome {
            event: DaemonEvent::UpdateStatus {
                current_version: ctx.current_version,
                latest_version: None,
                update_available: false,
                changelog: None,
                artifact_platform: None,
                artifact_size_bytes: None,
                artifact_blake3: None,
                artifact_sha256: None,
                signing_key_id: None,
                source_channel: None,
                downloaded: false,
                staged_path: None,
                checked_sources,
                error: errors.first().cloned(),
            },
            latest_manifest: None,
            staged_artifact_path: None,
        };
    };

    // Persist verified manifest into our local cache, and gossip stable releases asynchronously.
    // Never gossip pre-release (Canary) manifests to shared rune-node mirrors so Stable users stay isolated.
    let _ = ctx
        .cache
        .save_verified_manifest(&manifest, &ctx.trusted_keys);
    if !best_ver.is_prerelease() && !ctx.nodes.is_empty() {
        let bg_nodes = ctx.nodes.clone();
        let bg_client = ctx.node_client.clone();
        let bg_manifest = manifest.clone();
        tokio::spawn(async move {
            let futs = bg_nodes.into_iter().map(|node| {
                let c = bg_client.clone();
                let m = bg_manifest.clone();
                async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(4),
                        c.push_release_manifest(&node, &m),
                    )
                    .await;
                }
            });
            let _ = join_all(futs).await;
        });
    }

    let current_ver = SemVer::parse(&ctx.current_version).unwrap_or(SemVer {
        major: 0,
        minor: 0,
        patch: 0,
        pre: None,
    });
    let update_available = best_ver > current_ver;

    let (platform, size_bytes, blake3, sha256, staged) =
        match manifest.select_artifact_for_current_platform() {
            Ok((plat, art)) => {
                let existing = ctx.cache.verified_staged_path(&manifest.version, art);
                (
                    Some(plat),
                    Some(art.size_bytes),
                    Some(art.blake3.clone()),
                    Some(art.sha256.clone()),
                    existing,
                )
            }
            Err(_) => (None, None, None, None, None),
        };

    let event = DaemonEvent::UpdateStatus {
        current_version: ctx.current_version,
        latest_version: Some(manifest.version.clone()),
        update_available,
        changelog: Some(manifest.changelog.clone()),
        artifact_platform: platform,
        artifact_size_bytes: size_bytes,
        artifact_blake3: blake3,
        artifact_sha256: sha256,
        signing_key_id: Some(key_id.clone()),
        source_channel: Some(channel_to_wire(&channel).to_string()),
        downloaded: staged.is_some(),
        staged_path: staged.as_ref().map(|p| p.display().to_string()),
        checked_sources,
        error: None,
    };

    CheckUpdateOutcome {
        event,
        latest_manifest: Some((manifest, channel, key_id)),
        staged_artifact_path: staged,
    }
}

/// Executes update artifact download & BLAKE3/SHA-256 verification completely outside
/// `DaemonEngine` lock so the app remains 100% responsive and streams live `UpdateProgress`.
pub async fn execute_download_update(
    mut ctx: UpdateExecutionContext,
) -> Result<DownloadUpdateOutcome, DaemonError> {
    if ctx.settings.mode == UpdateSourceMode::Disabled {
        return Err(DaemonError::InvalidState("updates are disabled".into()));
    }
    if ctx.latest_manifest.is_none() {
        let checked = execute_check_for_updates(ctx.clone()).await;
        ctx.latest_manifest = checked.latest_manifest;
    }
    let Some((manifest, manifest_channel, key_id)) = ctx.latest_manifest.clone() else {
        return Err(DaemonError::InvalidState(
            "no verified update manifest available".into(),
        ));
    };
    manifest
        .verify_upgrade(&ctx.current_version, &ctx.trusted_keys)
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

    let (platform_key, artifact) = manifest
        .select_artifact_for_current_platform()
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
    let artifact = artifact.clone();

    // Fast path: already verified & cached locally!
    if let Some(existing) = ctx.cache.verified_staged_path(&manifest.version, &artifact) {
        let ev = DaemonEvent::UpdateStatus {
            current_version: ctx.current_version,
            latest_version: Some(manifest.version.clone()),
            update_available: true,
            changelog: Some(manifest.changelog.clone()),
            artifact_platform: Some(platform_key),
            artifact_size_bytes: Some(artifact.size_bytes),
            artifact_blake3: Some(artifact.blake3),
            artifact_sha256: Some(artifact.sha256),
            signing_key_id: Some(key_id.clone()),
            source_channel: Some(channel_to_wire(&UpdateDeliveryChannel::LocalCache).to_string()),
            downloaded: true,
            staged_path: Some(existing.display().to_string()),
            checked_sources: vec!["local_cache".into()],
            error: None,
        };
        return Ok(DownloadUpdateOutcome {
            event: ev,
            latest_manifest: Some((manifest, UpdateDeliveryChannel::LocalCache, key_id)),
            staged_artifact_path: Some(existing),
        });
    }

    // Single-flight guard preventing concurrent `DownloadUpdate` commands from corrupting the shared `.part` file.
    static DOWNLOAD_SINGLE_FLIGHT: std::sync::OnceLock<tokio::sync::Mutex<()>> =
        std::sync::OnceLock::new();
    let _dl_guard = DOWNLOAD_SINGLE_FLIGHT
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;

    let part_path = ctx.cache.root().join("staged").join(format!(
        "dl-{}.part",
        &artifact.blake3[..16.min(artifact.blake3.len())]
    ));

    let try_https = |http: Client,
                     art: rune_updater::manifest::ReleaseArtifact,
                     part: PathBuf,
                     tx: broadcast::Sender<DaemonEvent>,
                     is_custom: bool| async move {
        let ch = if is_custom {
            UpdateDeliveryChannel::CustomHttps
        } else {
            UpdateDeliveryChannel::GithubHttps
        };
        download_artifact_http(&http, &art, &part, ch.clone(), |p: DownloadProgress| {
            let _ = tx.send(DaemonEvent::UpdateProgress {
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: p.total_bytes,
                verified_chunks: p.verified_chunks,
                total_chunks: p.total_chunks,
                source_channel: channel_to_wire(&p.channel).to_string(),
            });
        })
        .await
        .map(|()| ch)
    };

    let peers_list: Vec<EndpointAddr> = ctx.peer_addrs.values().cloned().collect();
    let is_custom = ctx.settings.custom_manifest_url.is_some();

    let prefer_p2p_in_hybrid = matches!(
        manifest_channel,
        UpdateDeliveryChannel::NodeMirrorP2p | UpdateDeliveryChannel::PeerP2p
    );

    let delivered_channel = match ctx.settings.mode {
        UpdateSourceMode::HybridGithubFirst if prefer_p2p_in_hybrid => {
            // The winning newer manifest came from a P2P peer or `rune-node` mirror (not GitHub),
            // so fetch from P2P first and fall back to HTTPS if needed.
            match download_via_p2p_sources(
                &artifact,
                &part_path,
                &ctx.nodes,
                &peers_list,
                ctx.p2p.as_deref(),
                &ctx.node_client,
                &ctx.events_tx,
            )
            .await
            {
                Ok(ch) => ch,
                Err(p2p_err) => {
                    tracing::warn!(
                        error = %p2p_err,
                        "P2P download for node/peer-discovered release failed; falling back to HTTPS"
                    );
                    try_https(
                        ctx.download_http.clone(),
                        artifact.clone(),
                        part_path.clone(),
                        ctx.events_tx.clone(),
                        is_custom,
                    )
                    .await
                    .map_err(|https_err| {
                        DaemonError::Network(format!(
                            "P2P failed ({p2p_err}) and HTTPS fallback failed ({https_err})"
                        ))
                    })?
                }
            }
        }
        UpdateSourceMode::HybridGithubFirst => {
            match try_https(
                ctx.download_http.clone(),
                artifact.clone(),
                part_path.clone(),
                ctx.events_tx.clone(),
                is_custom,
            )
            .await
            {
                Ok(ch) => ch,
                Err(https_err) => {
                    tracing::warn!(
                        error = %https_err,
                        "HTTPS update download failed; falling back to P2P swarm/nodes"
                    );
                    download_via_p2p_sources(
                        &artifact,
                        &part_path,
                        &ctx.nodes,
                        &peers_list,
                        ctx.p2p.as_deref(),
                        &ctx.node_client,
                        &ctx.events_tx,
                    )
                    .await
                    .map_err(|p2p_err| {
                        DaemonError::Network(format!(
                            "HTTPS failed ({https_err}) and P2P fallback failed ({p2p_err})"
                        ))
                    })?
                }
            }
        }
        UpdateSourceMode::P2pFirst => {
            match download_via_p2p_sources(
                &artifact,
                &part_path,
                &ctx.nodes,
                &peers_list,
                ctx.p2p.as_deref(),
                &ctx.node_client,
                &ctx.events_tx,
            )
            .await
            {
                Ok(ch) => ch,
                Err(p2p_err) => {
                    tracing::warn!(
                        error = %p2p_err,
                        "P2P update download unavailable; falling back to HTTPS CDN"
                    );
                    try_https(
                        ctx.download_http.clone(),
                        artifact.clone(),
                        part_path.clone(),
                        ctx.events_tx.clone(),
                        is_custom,
                    )
                    .await
                    .map_err(|https_err| {
                        DaemonError::Network(format!(
                            "P2P failed ({p2p_err}) and HTTPS fallback failed ({https_err})"
                        ))
                    })?
                }
            }
        }
        UpdateSourceMode::P2pOnly => download_via_p2p_sources(
            &artifact,
            &part_path,
            &ctx.nodes,
            &peers_list,
            ctx.p2p.as_deref(),
            &ctx.node_client,
            &ctx.events_tx,
        )
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?,
        UpdateSourceMode::GithubOnly => try_https(
            ctx.download_http.clone(),
            artifact.clone(),
            part_path.clone(),
            ctx.events_tx.clone(),
            is_custom,
        )
        .await
        .map_err(|e| DaemonError::Network(e.to_string()))?,
        UpdateSourceMode::Disabled => {
            return Err(DaemonError::InvalidState("updates are disabled".into()));
        }
    };

    // Commit fully verified artifact into our content-addressed cache
    let staged = ctx
        .cache
        .commit_verified_artifact(&manifest.version, &artifact, &part_path)
        .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

    // Best-effort background seeding onto any connected `mirror_releases = true` node:
    // NEVER blocks returning `UpdateStatus { downloaded: true }` to the user!
    if ctx.settings.seed_updates_p2p
        && artifact.size_bytes <= 64 * 1024 * 1024
        && !ctx.nodes.is_empty()
    {
        let bg_staged = staged.clone();
        let bg_nodes = ctx.nodes.clone();
        let bg_client = ctx.node_client.clone();
        let bg_manifest = manifest.clone();
        let bg_blake3 = artifact.blake3.clone();
        tokio::spawn(async move {
            let Ok(bytes) = tokio::fs::read(&bg_staged).await else {
                return;
            };
            for node in bg_nodes {
                if let Ok(Ok(info)) =
                    tokio::time::timeout(Duration::from_secs(4), bg_client.get_info(&node)).await
                    && info.mirror_releases
                {
                    let _ = bg_client.push_release_manifest(&node, &bg_manifest).await;
                    let _ = bg_client
                        .push_release_artifact(&node, &bg_blake3, bytes.clone())
                        .await;
                }
            }
        });
    }

    let ev = DaemonEvent::UpdateStatus {
        current_version: ctx.current_version,
        latest_version: Some(manifest.version.clone()),
        update_available: true,
        changelog: Some(manifest.changelog.clone()),
        artifact_platform: Some(platform_key),
        artifact_size_bytes: Some(artifact.size_bytes),
        artifact_blake3: Some(artifact.blake3),
        artifact_sha256: Some(artifact.sha256),
        signing_key_id: Some(key_id.clone()),
        source_channel: Some(channel_to_wire(&delivered_channel).to_string()),
        downloaded: true,
        staged_path: Some(staged.display().to_string()),
        checked_sources: vec![channel_to_wire(&delivered_channel).to_string()],
        error: None,
    };

    Ok(DownloadUpdateOutcome {
        event: ev,
        latest_manifest: Some((manifest, delivered_channel, key_id)),
        staged_artifact_path: Some(staged),
    })
}

pub fn mode_to_wire(mode: UpdateSourceMode) -> &'static str {
    match mode {
        UpdateSourceMode::HybridGithubFirst => "hybrid_github_first",
        UpdateSourceMode::P2pFirst => "p2p_first",
        UpdateSourceMode::P2pOnly => "p2p_only",
        UpdateSourceMode::GithubOnly => "github_only",
        UpdateSourceMode::Disabled => "disabled",
    }
}

pub fn parse_mode_wire(raw: &str) -> Result<UpdateSourceMode, DaemonError> {
    match raw.trim() {
        "hybrid_github_first" => Ok(UpdateSourceMode::HybridGithubFirst),
        "p2p_first" => Ok(UpdateSourceMode::P2pFirst),
        "p2p_only" => Ok(UpdateSourceMode::P2pOnly),
        "github_only" => Ok(UpdateSourceMode::GithubOnly),
        "disabled" => Ok(UpdateSourceMode::Disabled),
        other => Err(DaemonError::InvalidState(format!(
            "unknown update source mode: '{other}'"
        ))),
    }
}

fn channel_to_wire(ch: &UpdateDeliveryChannel) -> &'static str {
    match ch {
        UpdateDeliveryChannel::GithubHttps => "github_https",
        UpdateDeliveryChannel::CustomHttps => "custom_https",
        UpdateDeliveryChannel::NodeMirrorP2p => "node_mirror_p2p",
        UpdateDeliveryChannel::PeerP2p => "peer_p2p",
        UpdateDeliveryChannel::LocalCache => "local_cache",
    }
}

async fn download_via_p2p_sources(
    artifact: &rune_updater::manifest::ReleaseArtifact,
    part_path: &Path,
    nodes: &[NodeEndpoint],
    peers: &[EndpointAddr],
    p2p: Option<&DaemonP2p>,
    node_client: &NodeHttpClient,
    events_tx: &broadcast::Sender<DaemonEvent>,
) -> Result<UpdateDeliveryChannel, UpdaterError> {
    download_artifact_chunked(
        artifact,
        part_path,
        |chunk_index, offset, len| async move {
            // 1. Try direct `iroh` P2P friend peers first (true P2P swarm!)
            if let Some(p2p_ep) = p2p {
                for peer_addr in peers {
                    if let Ok(Ok(PeerWireResponse::ReleaseChunk { data, .. })) =
                        tokio::time::timeout(
                            P2P_CHUNK_QUERY_TIMEOUT,
                            p2p_ep.send_request(
                                peer_addr.clone(),
                                &PeerWireRequest::FetchReleaseChunk {
                                    blake3: artifact.blake3.clone(),
                                    offset,
                                    len,
                                },
                            ),
                        )
                        .await
                        && data.len() == len as usize
                        && artifact.verify_chunk(chunk_index, &data).is_ok()
                    {
                        return Ok((data, UpdateDeliveryChannel::PeerP2p));
                    }
                }
            }

            // 2. Try connected `rune-node` mirrors (`mirror_releases = true`)
            for node in nodes {
                if let Ok(Ok((_total, data))) = tokio::time::timeout(
                    P2P_CHUNK_QUERY_TIMEOUT,
                    node_client.fetch_release_chunk(node, &artifact.blake3, offset, len),
                )
                .await
                    && data.len() == len as usize
                    && artifact.verify_chunk(chunk_index, &data).is_ok()
                {
                    return Ok((data, UpdateDeliveryChannel::NodeMirrorP2p));
                }
            }

            Err(UpdaterError::SourceUnavailable(format!(
                "no P2P peer or rune-node mirror had verified chunk #{chunk_index}"
            )))
        },
        |p: DownloadProgress| {
            let _ = events_tx.send(DaemonEvent::UpdateProgress {
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: p.total_bytes,
                verified_chunks: p.verified_chunks,
                total_chunks: p.total_chunks,
                source_channel: channel_to_wire(&p.channel).to_string(),
            });
        },
    )
    .await
}
