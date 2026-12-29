use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use reqwest::Client;
use rune_proto::RuneLink;
use rune_updater::{
    UpdateDeliveryChannel,
    cache::ReleaseCache,
    download_artifact_chunked, download_artifact_http,
    error::UpdaterError,
    fetch_manifest_http,
    manifest::{
        DEFAULT_MANIFEST_URL, ReleaseArtifact, ReleaseManifest, TrustedReleaseKey,
        builtin_trusted_keys,
    },
    semver::SemVer,
};

use crate::{config::NodeConfig, error::NodeError, storage::NodeStorage};

/// Options controlling `rune-node update` and background auto-update.
#[derive(Clone, Debug)]
pub struct NodeUpdateOptions {
    pub config_path: Option<PathBuf>,
    pub current_version: String,
    pub manifest_url: String,
    pub peer_mirror_urls: Vec<String>,
    pub trusted_keys: Vec<TrustedReleaseKey>,
    pub target_binary: PathBuf,
    pub check_only: bool,
    pub sync_mirror: bool,
    pub restart_service: Option<String>,
    /// Skip invoking `--version` smoke check on the extracted binary (used in unit tests with dummy binaries).
    pub skip_exec_smoke_test: bool,
}

impl NodeUpdateOptions {
    pub fn from_config(
        config_path: Option<PathBuf>,
        cfg: Option<&NodeConfig>,
        manifest_url_override: Option<String>,
        extra_peers: Vec<String>,
        check_only: bool,
        restart_service: Option<String>,
    ) -> Result<Self, NodeError> {
        let target_binary = std::env::current_exe()?;
        let manifest_url = manifest_url_override
            .or_else(|| cfg.and_then(|c| c.node.update_manifest_url.clone()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());

        let mut raw_peers = Vec::new();
        if let Some(c) = cfg {
            raw_peers.extend(c.node.update_peer_nodes.iter().cloned());
            raw_peers.extend(c.node.mirror_to.iter().cloned());
        }
        raw_peers.extend(extra_peers);
        let peer_mirror_urls = resolve_peer_mirror_urls(&raw_peers);

        Ok(Self {
            config_path,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            manifest_url,
            peer_mirror_urls,
            trusted_keys: builtin_trusted_keys(),
            target_binary,
            check_only,
            sync_mirror: cfg.map(|c| c.node.mirror_releases).unwrap_or(false),
            restart_service,
            skip_exec_smoke_test: false,
        })
    }
}

/// Result of running a hybrid `rune-node` update check / apply cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeUpdateOutcome {
    UpToDate {
        current_version: String,
        latest_version: String,
        source: String,
        mirror_synced: usize,
    },
    UpdateAvailable {
        current_version: String,
        latest_version: String,
        source: String,
        artifact_key: String,
        size_bytes: u64,
        changelog: String,
    },
    Updated {
        previous_version: String,
        new_version: String,
        source: String,
        binary_path: PathBuf,
        db_backup_path: Option<PathBuf>,
        service_restarted: Option<String>,
        mirror_synced: usize,
    },
}

/// Converts a list of `http(s)://...` URLs and `rune://node/...` links into clean base HTTP URLs.
pub fn resolve_peer_mirror_urls(entries: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in entries {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let url_opt = if trimmed.starts_with("rune://") {
            match RuneLink::decode(trimmed) {
                Ok(RuneLink::Node(n)) => n.endpoint.api_url,
                _ => None,
            }
        } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            Some(trimmed.to_string())
        } else {
            None
        };
        if let Some(u) = url_opt {
            let clean = u.trim_end_matches('/').to_string();
            if !clean.is_empty() && !out.contains(&clean) {
                out.push(clean);
            }
        }
    }
    out
}

/// Fetches and Ed25519-verifies the highest available `ReleaseManifest` across GitHub/custom HTTPS
/// AND any configured peer `rune-node` mirrors (`/v1/updates/latest`).
pub async fn fetch_latest_manifest_hybrid(
    http: &Client,
    manifest_url: &str,
    peer_mirror_urls: &[String],
    trusted_keys: &[TrustedReleaseKey],
) -> Result<(ReleaseManifest, UpdateDeliveryChannel), NodeError> {
    let mut candidates: Vec<(SemVer, ReleaseManifest, UpdateDeliveryChannel)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let allow_prerelease = manifest_url != DEFAULT_MANIFEST_URL;

    // 1. Try HTTPS manifest URL (GitHub Releases or custom mirror)
    match fetch_manifest_http(http, manifest_url, trusted_keys).await {
        Ok(m) => {
            if let Ok(v) = m.parsed_version()
                && (!v.is_prerelease() || allow_prerelease)
            {
                let ch = if manifest_url == DEFAULT_MANIFEST_URL {
                    UpdateDeliveryChannel::GithubHttps
                } else {
                    UpdateDeliveryChannel::CustomHttps
                };
                candidates.push((v, m, ch));
            }
        }
        Err(e) => errors.push(format!("https({manifest_url}): {e}")),
    }

    // 2. Try every peer `rune-node` P2P mirror (`GET /v1/updates/latest`)
    for peer_base in peer_mirror_urls {
        let url = format!("{peer_base}/v1/updates/latest");
        match fetch_manifest_http(http, &url, trusted_keys).await {
            Ok(m) => {
                if let Ok(v) = m.parsed_version()
                    && (!v.is_prerelease() || allow_prerelease)
                {
                    candidates.push((v, m, UpdateDeliveryChannel::NodeMirrorP2p));
                }
            }
            Err(e) => errors.push(format!("peer({peer_base}): {e}")),
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((_, best_manifest, ch)) = candidates.into_iter().next() {
        Ok((best_manifest, ch))
    } else {
        Err(NodeError::ServiceUnavailable(format!(
            "failed to fetch verified latest.json from all sources: {}",
            errors.join("; ")
        )))
    }
}

/// Downloads a verified release artifact from HTTPS first, automatically falling back to
/// chunked `BLAKE3`-verified downloads from peer `rune-node` mirrors if HTTPS fails.
pub async fn download_artifact_hybrid(
    http: &Client,
    artifact: &ReleaseArtifact,
    peer_mirror_urls: &[String],
    dest_part_path: &Path,
) -> Result<UpdateDeliveryChannel, NodeError> {
    let https_res = download_artifact_http(
        http,
        artifact,
        dest_part_path,
        UpdateDeliveryChannel::GithubHttps,
        |_| {},
    )
    .await;
    if https_res.is_ok() {
        return Ok(UpdateDeliveryChannel::GithubHttps);
    }
    let https_err = https_res.unwrap_err();
    if peer_mirror_urls.is_empty() {
        return Err(NodeError::ServiceUnavailable(format!(
            "HTTPS artifact download failed ({https_err}) and no P2P mirror nodes configured"
        )));
    }

    tracing::warn!(
        error = %https_err,
        mirrors = peer_mirror_urls.len(),
        "HTTPS artifact download failed; falling back to P2P rune-node mirrors"
    );

    download_artifact_chunked(
        artifact,
        dest_part_path,
        |chunk_index, offset, len| {
            let b3 = artifact.blake3.clone();
            let art = artifact.clone();
            let mirrors = peer_mirror_urls.to_vec();
            let client = http.clone();
            async move {
                for base in &mirrors {
                    let url = format!("{base}/v1/updates/artifacts/{b3}?offset={offset}&len={len}");
                    let Ok(resp) = client
                        .get(&url)
                        .timeout(Duration::from_secs(15))
                        .send()
                        .await
                    else {
                        continue;
                    };
                    if !resp.status().is_success() {
                        continue;
                    }
                    let Ok(bytes) = resp.bytes().await else {
                        continue;
                    };
                    if bytes.len() == len as usize && art.verify_chunk(chunk_index, &bytes).is_ok()
                    {
                        return Ok((bytes.to_vec(), UpdateDeliveryChannel::NodeMirrorP2p));
                    }
                }
                Err(UpdaterError::SourceUnavailable(format!(
                    "no peer rune-node mirror had verified chunk #{chunk_index}"
                )))
            }
        },
        |_| {},
    )
    .await
    .map_err(|p2p_err| {
        NodeError::ServiceUnavailable(format!(
            "HTTPS failed ({https_err}) and P2P mirror fallback failed ({p2p_err})"
        ))
    })
}

/// Syncs `latest.json` and all referenced release artifacts into `<data_dir>/releases/` when
/// `mirror_releases = true`, pruning obsolete artifacts from older releases to bound disk space.
pub async fn sync_mirror_cache(
    http: &Client,
    cfg: &NodeConfig,
    manifest: &ReleaseManifest,
    peer_mirror_urls: &[String],
    trusted_keys: &[TrustedReleaseKey],
) -> Result<usize, NodeError> {
    if !cfg.node.mirror_releases {
        return Ok(0);
    }
    let cache = ReleaseCache::open(cfg.releases_dir())
        .map_err(|e| NodeError::BadRequest(e.to_string()))?;
    cache
        .save_verified_manifest(manifest, trusted_keys)
        .map_err(|e| NodeError::BadRequest(e.to_string()))?;

    let mut synced = 0usize;
    let mut keep_hashes = Vec::with_capacity(manifest.artifacts.len());

    for (plat, art) in &manifest.artifacts {
        keep_hashes.push(art.blake3.clone());
        if cache.verified_staged_path(&manifest.version, art).is_some() {
            continue;
        }
        let part = cache.root().join("staged").join(format!(
            "mirror-{}.part",
            &art.blake3[..16.min(art.blake3.len())]
        ));
        match download_artifact_hybrid(http, art, peer_mirror_urls, &part).await {
            Ok(_) => {
                if cache
                    .commit_verified_artifact(&manifest.version, art, &part)
                    .is_ok()
                {
                    synced += 1;
                    tracing::info!(platform = %plat, version = %manifest.version, "mirrored verified release artifact");
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                tracing::warn!(platform = %plat, error = %e, "skipped mirroring release artifact");
            }
        }
    }

    let pruned = cache.prune_unreferenced_artifacts(&keep_hashes);
    if pruned > 0 {
        tracing::info!(pruned, "pruned obsolete release artifacts from mirror cache");
    }

    // Ensure `rune` user owns mirrored release files if `rune-node update` ran under sudo/root.
    #[cfg(unix)]
    fix_unix_dir_ownership(&cfg.releases_dir(), &cfg.node.data_dir);

    Ok(synced)
}

/// Runs a complete 1-command hybrid update cycle for `rune-node`.
pub async fn run_node_update(opts: NodeUpdateOptions) -> Result<NodeUpdateOutcome, NodeError> {
    let http = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| NodeError::ServiceUnavailable(e.to_string()))?;

    let cfg_opt = match &opts.config_path {
        Some(p) if p.is_file() => Some(NodeConfig::load_toml(p)?),
        _ => None,
    };

    let (manifest, manifest_channel) = fetch_latest_manifest_hybrid(
        &http,
        &opts.manifest_url,
        &opts.peer_mirror_urls,
        &opts.trusted_keys,
    )
    .await?;

    let current_ver = SemVer::parse(&opts.current_version)
        .map_err(|e| NodeError::BadRequest(e.to_string()))?;
    let latest_ver = manifest
        .parsed_version()
        .map_err(|e| NodeError::BadRequest(e.to_string()))?;

    let mut mirror_synced = 0usize;
    if opts.sync_mirror
        && !opts.check_only
        && let Some(ref cfg) = cfg_opt
    {
        mirror_synced = sync_mirror_cache(
            &http,
            cfg,
            &manifest,
            &opts.peer_mirror_urls,
            &opts.trusted_keys,
        )
        .await
        .unwrap_or(0);
    }

    if latest_ver <= current_ver {
        return Ok(NodeUpdateOutcome::UpToDate {
            current_version: current_ver.to_string(),
            latest_version: latest_ver.to_string(),
            source: channel_label(&manifest_channel).to_string(),
            mirror_synced,
        });
    }

    let (artifact_key, artifact) = manifest
        .select_node_artifact_for_current_platform()
        .map_err(|e| NodeError::BadRequest(e.to_string()))?;

    if opts.check_only {
        return Ok(NodeUpdateOutcome::UpdateAvailable {
            current_version: current_ver.to_string(),
            latest_version: latest_ver.to_string(),
            source: channel_label(&manifest_channel).to_string(),
            artifact_key,
            size_bytes: artifact.size_bytes,
            changelog: manifest.changelog.clone(),
        });
    }

    // Download & cryptographically verify (per-chunk BLAKE3 + full BLAKE3 + SHA-256)
    // Use private mode-0700 randomized temp directory (prevents `/tmp` symlink TOCTOU).
    let stage_tmp = tempfile::Builder::new()
        .prefix("rune-node-update-")
        .rand_bytes(12)
        .tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(stage_tmp.path(), fs::Permissions::from_mode(0o700));
    }
    let stage_dir = stage_tmp.path().to_path_buf();
    let part_path = stage_dir.join(artifact.filename());

    let dl_channel =
        download_artifact_hybrid(&http, artifact, &opts.peer_mirror_urls, &part_path).await?;

    // Automatic online SQLite snapshot before binary swap (`VACUUM INTO`)
    let db_backup_path = if let Some(ref cfg) = cfg_opt
        && cfg.db_path().is_file()
    {
        let backup_dir = cfg.node.data_dir.join("backups");
        let _ = fs::create_dir_all(&backup_dir);
        let safe_ver: String = opts
            .current_version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let snap_path = backup_dir.join(format!("rune-node.db.pre-{safe_ver}.bak"));
        let _ = fs::remove_file(&snap_path);
        match NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir()).await {
            Ok(storage) => match storage.create_snapshot(&snap_path).await {
                Ok(()) => {
                    #[cfg(unix)]
                    fix_unix_dir_ownership(&backup_dir, &cfg.node.data_dir);
                    Some(snap_path)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "pre-update SQLite snapshot failed; continuing safely");
                    None
                }
            },
            Err(_) => None,
        }
    } else {
        None
    };

    // Extract verified `.tar.gz`, smoke-test `--version`, and atomically swap binary with rollback
    let swap_res = install_verified_node_tarball(
        &part_path,
        &stage_dir,
        &opts.target_binary,
        opts.skip_exec_smoke_test,
    );
    let _ = fs::remove_dir_all(&stage_dir);
    swap_res?;

    // Restart systemd unit cleanly if requested/detected
    let service_restarted = if let Some(ref unit) = opts.restart_service {
        restart_systemd_service(unit)?;
        Some(unit.clone())
    } else {
        None
    };

    Ok(NodeUpdateOutcome::Updated {
        previous_version: current_ver.to_string(),
        new_version: latest_ver.to_string(),
        source: channel_label(&dl_channel).to_string(),
        binary_path: opts.target_binary,
        db_backup_path,
        service_restarted,
        mirror_synced,
    })
}

/// Extracts `rune-node` from a verified `.tar.gz` archive, verifies it runs, and performs an
/// atomic same-filesystem `rename` swap over `target_binary` with `.bak` rollback protection.
pub fn install_verified_node_tarball(
    tarball_path: &Path,
    stage_dir: &Path,
    target_binary: &Path,
    skip_exec_smoke_test: bool,
) -> Result<(), NodeError> {
    let extract_dir = stage_dir.join("extract");
    fs::create_dir_all(&extract_dir)?;

    let out = Command::new("tar")
        .arg("-xzf")
        .arg(tarball_path)
        .arg("-C")
        .arg(&extract_dir)
        .output()?;
    if !out.status.success() {
        return Err(NodeError::BadRequest(format!(
            "failed to extract verified tarball: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }

    let extracted_bin = find_rune_node_binary(&extract_dir).ok_or_else(|| {
        NodeError::BadRequest("verified tarball does not contain 'rune-node' binary".into())
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&extracted_bin, fs::Permissions::from_mode(0o755))?;
    }

    if !skip_exec_smoke_test {
        let smoke = Command::new(&extracted_bin).arg("--version").output()?;
        if !smoke.status.success() {
            return Err(NodeError::BadRequest(format!(
                "new rune-node binary failed --version smoke test: {}",
                String::from_utf8_lossy(&smoke.stderr)
            )));
        }
    }

    let parent = target_binary
        .parent()
        .ok_or_else(|| NodeError::BadRequest("target binary has no parent directory".into()))?;
    let file_name = target_binary
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rune-node");
    let staged_same_fs = parent.join(format!(".{file_name}.new-{}", std::process::id()));
    let backup_same_fs = parent.join(format!(".{file_name}.bak-{}", std::process::id()));

    fs::copy(&extracted_bin, &staged_same_fs)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_same_fs, fs::Permissions::from_mode(0o755))?;
    }

    let had_existing = target_binary.exists();
    if had_existing {
        let _ = fs::copy(target_binary, &backup_same_fs);
    }

    if let Err(e) = fs::rename(&staged_same_fs, target_binary) {
        let _ = fs::remove_file(&staged_same_fs);
        if had_existing && backup_same_fs.exists() {
            let _ = fs::rename(&backup_same_fs, target_binary);
        }
        return Err(NodeError::Io(e));
    }

    let _ = fs::remove_file(&backup_same_fs);
    Ok(())
}

fn find_rune_node_binary(root: &Path) -> Option<PathBuf> {
    let direct = root.join("rune-node");
    if direct.is_file() {
        return Some(direct);
    }
    for entry in fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let nested = p.join("rune-node");
            if nested.is_file() {
                return Some(nested);
            }
        }
    }
    None
}

/// Checks if a systemd service unit is currently active (`systemctl is-active --quiet`).
pub fn is_systemd_service_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn restart_systemd_service(unit: &str) -> Result<(), NodeError> {
    let out = Command::new("systemctl")
        .args(["restart", unit])
        .output()?;
    if !out.status.success() {
        return Err(NodeError::ServiceUnavailable(format!(
            "systemctl restart {unit} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

/// Returns true if the current `rune-node` binary directory is writable by this process
/// (e.g. Docker or user-owned install, where in-process auto-update can swap directly).
pub fn is_target_binary_writable(target: &Path) -> bool {
    let Some(parent) = target.parent() else {
        return false;
    };
    let probe = parent.join(format!(".rune-node-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Preserves directory UID/GID matching `reference_dir` when `sudo rune-node update` creates
/// backups or mirror cache files inside `/var/lib/rune-node`.
#[cfg(unix)]
fn fix_unix_dir_ownership(dir: &Path, reference_dir: &Path) {
    use std::os::unix::fs::MetadataExt;
    let Ok(ref_meta) = fs::metadata(reference_dir) else {
        return;
    };
    let spec = format!("{}:{}", ref_meta.uid(), ref_meta.gid());
    let _ = Command::new("chown")
        .arg("-R")
        .arg(spec)
        .arg(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn channel_label(ch: &UpdateDeliveryChannel) -> &'static str {
    match ch {
        UpdateDeliveryChannel::GithubHttps => "github_https",
        UpdateDeliveryChannel::CustomHttps => "custom_https",
        UpdateDeliveryChannel::NodeMirrorP2p => "node_mirror_p2p",
        UpdateDeliveryChannel::PeerP2p => "peer_p2p",
        UpdateDeliveryChannel::LocalCache => "local_cache",
    }
}
