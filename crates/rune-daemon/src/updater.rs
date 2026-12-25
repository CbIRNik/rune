use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use iroh::EndpointAddr;
use reqwest::Client;
use rune_proto::{DaemonEvent, NodeEndpoint, RuneId};
use rune_updater::{
    DownloadProgress, UpdateDeliveryChannel, UpdateSettings, UpdateSourceMode,
    apply::{ApplyLaunchOutcome, backup_database_before_update, spawn_detached_updater},
    cache::{ReleaseCache, default_update_cache_dir},
    download_artifact_chunked, download_artifact_http,
    error::UpdaterError,
    fetch_manifest_http,
    manifest::{
        DEFAULT_MANIFEST_URL, ReleaseManifest, TrustedReleaseKey, builtin_trusted_keys,
    },
    semver::SemVer,
};
use tokio::sync::{broadcast, mpsc};

use crate::{
    error::DaemonError,
    node_client::NodeHttpClient,
    p2p::{DaemonP2p, PeerWireRequest, PeerWireResponse},
    storage::DaemonStorage,
};

/// Hybrid GitHub + P2P (`iroh` peers & `rune-node` mirrors) update orchestrator inside `rune-daemon`.
pub struct DaemonUpdater {
    cache: ReleaseCache,
    settings: UpdateSettings,
    settings_path: PathBuf,
    trusted_keys: Vec<TrustedReleaseKey>,
    current_version: String,
    http: Client,
    latest_manifest: Option<(ReleaseManifest, UpdateDeliveryChannel, String)>,
    staged_artifact_path: Option<PathBuf>,
    apply_shutdown_tx: Option<mpsc::Sender<String>>,
}

impl DaemonUpdater {
    pub fn open_for_db(db_path: &Path) -> Self {
        let settings_path = db_path
            .parent()
            .map(|p| p.join("update-settings.json"))
            .unwrap_or_else(|| PathBuf::from("update-settings.json"));
        let settings = load_settings(&settings_path).unwrap_or_default();
        let cache_dir = default_update_cache_dir();
        let cache = ReleaseCache::open(cache_dir.clone()).unwrap_or_else(|_| {
            let fallback = db_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("updates-cache");
            ReleaseCache::open(fallback).expect("fallback release cache open")
        });
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("updater reqwest client");
        Self {
            cache,
            settings,
            settings_path,
            trusted_keys: builtin_trusted_keys(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            http,
            latest_manifest: None,
            staged_artifact_path: None,
            apply_shutdown_tx: None,
        }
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
        let _ = save_settings(&self.settings_path, &self.settings);
        Ok(self.settings_event())
    }

    /// Checks all permitted channels (GitHub/Custom HTTPS + connected `rune-node` mirrors +
    /// online `iroh` P2P friend peers + local cache) for an Ed25519-verified newer version.
    pub async fn check_for_updates(
        &mut self,
        nodes: &[NodeEndpoint],
        p2p: Option<&DaemonP2p>,
        peer_addrs: &HashMap<RuneId, EndpointAddr>,
        node_client: &NodeHttpClient,
    ) -> DaemonEvent {
        if self.settings.mode == UpdateSourceMode::Disabled {
            return DaemonEvent::UpdateStatus {
                current_version: self.current_version.clone(),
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
            };
        }

        let mut candidates: Vec<(ReleaseManifest, UpdateDeliveryChannel, String)> = Vec::new();
        let mut checked_sources = Vec::new();
        let mut errors = Vec::new();

        // 1. Local cache (if an update was previously gossiped/downloaded)
        if let Ok(Some(local_m)) = self.cache.load_manifest(&self.trusted_keys)
            && let Ok(kid) = local_m.verify_signature(&self.trusted_keys)
        {
            checked_sources.push("local_cache".into());
            candidates.push((local_m, UpdateDeliveryChannel::LocalCache, kid));
        }

        // Order channels according to mode
        let check_https = matches!(
            self.settings.mode,
            UpdateSourceMode::HybridGithubFirst
                | UpdateSourceMode::P2pFirst
                | UpdateSourceMode::GithubOnly
        );
        let check_p2p = matches!(
            self.settings.mode,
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

        if check_https && self.settings.mode != UpdateSourceMode::P2pFirst {
            let url = self.settings.effective_manifest_url().to_string();
            checked_sources.push(if url == DEFAULT_MANIFEST_URL {
                "github_https".into()
            } else {
                "custom_https".into()
            });
            match fetch_https(self.http.clone(), url, self.trusted_keys.clone()).await {
                Ok(c) => candidates.push(c),
                Err(e) => errors.push(e),
            }
        }

        if check_p2p {
            // Query connected `rune-node`s (`/v1/updates/latest`)
            for node in nodes {
                let id_hex = node.node_id.0.to_hex();
                checked_sources.push(format!("node:{}", &id_hex[..10.min(id_hex.len())]));
                match node_client
                    .fetch_release_manifest(node, &self.trusted_keys)
                    .await
                {
                    Ok(m) => {
                        if let Ok(kid) = m.verify_signature(&self.trusted_keys) {
                            candidates.push((m, UpdateDeliveryChannel::NodeMirrorP2p, kid));
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }

            // Query online P2P friend peers (`iroh` QUIC `PeerWireRequest::GetReleaseManifest`)
            if let Some(p2p_ep) = p2p {
                for (peer_id, addr) in peer_addrs {
                    let pid_hex = peer_id.0.to_hex();
                    checked_sources.push(format!("peer:{}", &pid_hex[..10.min(pid_hex.len())]));
                    match p2p_ep
                        .send_request(addr.clone(), &PeerWireRequest::GetReleaseManifest)
                        .await
                    {
                        Ok(PeerWireResponse::ReleaseManifest(Some(raw))) => {
                            if let Ok(m) = serde_json::from_slice::<ReleaseManifest>(&raw)
                                && let Ok(kid) = m.verify_signature(&self.trusted_keys)
                            {
                                candidates.push((m, UpdateDeliveryChannel::PeerP2p, kid));
                            }
                        }
                        Ok(_) => {}
                        Err(e) => errors.push(e.to_string()),
                    }
                }
            }
        }

        if check_https && self.settings.mode == UpdateSourceMode::P2pFirst && candidates.is_empty()
        {
            let url = self.settings.effective_manifest_url().to_string();
            checked_sources.push(if url == DEFAULT_MANIFEST_URL {
                "github_https".into()
            } else {
                "custom_https".into()
            });
            match fetch_https(self.http.clone(), url, self.trusted_keys.clone()).await {
                Ok(c) => candidates.push(c),
                Err(e) => errors.push(e),
            }
        }

        // Select the highest valid SemVer manifest across all sources
        let mut best: Option<(SemVer, ReleaseManifest, UpdateDeliveryChannel, String)> = None;
        for (manifest, ch, kid) in candidates {
            let Ok(ver) = manifest.parsed_version() else {
                continue;
            };
            let is_better = match &best {
                None => true,
                Some((best_ver, _, _, _)) => ver > *best_ver,
            };
            if is_better {
                best = Some((ver, manifest, ch, kid));
            }
        }

        let Some((best_ver, manifest, channel, key_id)) = best else {
            return DaemonEvent::UpdateStatus {
                current_version: self.current_version.clone(),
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
            };
        };

        // Persist verified manifest into our local cache (and gossip to mirror-enabled nodes!)
        let _ = self
            .cache
            .save_verified_manifest(&manifest, &self.trusted_keys);
        for node in nodes {
            let _ = node_client.push_release_manifest(node, &manifest).await;
        }

        let current_ver = SemVer::parse(&self.current_version).unwrap_or(SemVer {
            major: 0,
            minor: 0,
            patch: 0,
            pre: None,
        });
        let update_available = best_ver > current_ver;

        let (platform, size_bytes, blake3, sha256, staged) =
            match manifest.select_artifact_for_current_platform() {
                Ok((plat, art)) => {
                    let existing = self.cache.verified_staged_path(&manifest.version, art);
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

        self.latest_manifest = Some((manifest.clone(), channel.clone(), key_id.clone()));
        self.staged_artifact_path = staged.clone();

        DaemonEvent::UpdateStatus {
            current_version: self.current_version.clone(),
            latest_version: Some(manifest.version),
            update_available,
            changelog: Some(manifest.changelog),
            artifact_platform: platform,
            artifact_size_bytes: size_bytes,
            artifact_blake3: blake3,
            artifact_sha256: sha256,
            signing_key_id: Some(key_id),
            source_channel: Some(channel_to_wire(&channel).to_string()),
            downloaded: staged.is_some(),
            staged_path: staged.map(|p| p.display().to_string()),
            checked_sources,
            error: None,
        }
    }

    /// Downloads & cryptographically verifies (`Ed25519` + per-chunk `BLAKE3` + full `BLAKE3` + `SHA-256`)
    /// the release artifact for the current OS/arch using the configured hybrid strategy.
    pub async fn download_update(
        &mut self,
        nodes: &[NodeEndpoint],
        p2p: Option<&DaemonP2p>,
        peer_addrs: &HashMap<RuneId, EndpointAddr>,
        node_client: &NodeHttpClient,
        events_tx: &broadcast::Sender<DaemonEvent>,
    ) -> Result<DaemonEvent, DaemonError> {
        if self.settings.mode == UpdateSourceMode::Disabled {
            return Err(DaemonError::InvalidState("updates are disabled".into()));
        }
        if self.latest_manifest.is_none() {
            let _ = self
                .check_for_updates(nodes, p2p, peer_addrs, node_client)
                .await;
        }
        let Some((manifest, _, key_id)) = self.latest_manifest.clone() else {
            return Err(DaemonError::InvalidState(
                "no verified update manifest available".into(),
            ));
        };
        manifest
            .verify_upgrade(&self.current_version, &self.trusted_keys)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

        let (platform_key, artifact) = manifest
            .select_artifact_for_current_platform()
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let artifact = artifact.clone();

        // Fast path: already verified & cached locally!
        if let Some(existing) = self.cache.verified_staged_path(&manifest.version, &artifact) {
            self.staged_artifact_path = Some(existing.clone());
            return Ok(DaemonEvent::UpdateStatus {
                current_version: self.current_version.clone(),
                latest_version: Some(manifest.version),
                update_available: true,
                changelog: Some(manifest.changelog),
                artifact_platform: Some(platform_key),
                artifact_size_bytes: Some(artifact.size_bytes),
                artifact_blake3: Some(artifact.blake3),
                artifact_sha256: Some(artifact.sha256),
                signing_key_id: Some(key_id),
                source_channel: Some(channel_to_wire(&UpdateDeliveryChannel::LocalCache).to_string()),
                downloaded: true,
                staged_path: Some(existing.display().to_string()),
                checked_sources: vec!["local_cache".into()],
                error: None,
            });
        }

        let part_path = self.cache.root().join("staged").join(format!(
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

        let peers_list: Vec<EndpointAddr> = peer_addrs.values().cloned().collect();
        let is_custom = self.settings.custom_manifest_url.is_some();

        let delivered_channel = match self.settings.mode {
            UpdateSourceMode::HybridGithubFirst => {
                match try_https(
                    self.http.clone(),
                    artifact.clone(),
                    part_path.clone(),
                    events_tx.clone(),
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
                            nodes,
                            &peers_list,
                            p2p,
                            node_client,
                            events_tx,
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
                    nodes,
                    &peers_list,
                    p2p,
                    node_client,
                    events_tx,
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
                            self.http.clone(),
                            artifact.clone(),
                            part_path.clone(),
                            events_tx.clone(),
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
                nodes,
                &peers_list,
                p2p,
                node_client,
                events_tx,
            )
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?,
            UpdateSourceMode::GithubOnly => try_https(
                self.http.clone(),
                artifact.clone(),
                part_path.clone(),
                events_tx.clone(),
                is_custom,
            )
            .await
            .map_err(|e| DaemonError::Network(e.to_string()))?,
            UpdateSourceMode::Disabled => {
                return Err(DaemonError::InvalidState("updates are disabled".into()));
            }
        };

        // Commit fully verified artifact into our content-addressed cache (enabling immediate P2P seeding!)
        let staged = self
            .cache
            .commit_verified_artifact(&manifest.version, &artifact, &part_path)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        self.staged_artifact_path = Some(staged.clone());

        // Best-effort: seed the verified artifact onto any connected `mirror_releases = true` node
        // (skipped if larger than 64 MiB in memory to keep daemon RAM lean).
        if self.settings.seed_updates_p2p
            && artifact.size_bytes <= 64 * 1024 * 1024
            && let Ok(bytes) = fs::read(&staged)
        {
            for node in nodes {
                if let Ok(info) = node_client.get_info(node).await
                    && info.mirror_releases
                {
                    let _ = node_client.push_release_manifest(node, &manifest).await;
                    let _ = node_client
                        .push_release_artifact(node, &artifact.blake3, bytes.clone())
                        .await;
                }
            }
        }

        Ok(DaemonEvent::UpdateStatus {
            current_version: self.current_version.clone(),
            latest_version: Some(manifest.version),
            update_available: true,
            changelog: Some(manifest.changelog),
            artifact_platform: Some(platform_key),
            artifact_size_bytes: Some(artifact.size_bytes),
            artifact_blake3: Some(artifact.blake3),
            artifact_sha256: Some(artifact.sha256),
            signing_key_id: Some(key_id),
            source_channel: Some(channel_to_wire(&delivered_channel).to_string()),
            downloaded: true,
            staged_path: Some(staged.display().to_string()),
            checked_sources: vec![channel_to_wire(&delivered_channel).to_string()],
            error: None,
        })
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

        // 2. Launch detached helper (or Finder fallback on App Translocation / read-only volume)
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

fn load_settings(path: &Path) -> Option<UpdateSettings> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_settings(path: &Path, settings: &UpdateSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(settings)?;
    fs::write(path, json)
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
                    if let Ok(PeerWireResponse::ReleaseChunk { data, .. }) = p2p_ep
                        .send_request(
                            peer_addr.clone(),
                            &PeerWireRequest::FetchReleaseChunk {
                                blake3: artifact.blake3.clone(),
                                offset,
                                len,
                            },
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
                if let Ok((_total, data)) = node_client
                    .fetch_release_chunk(node, &artifact.blake3, offset, len)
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
