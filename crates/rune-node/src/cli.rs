use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use clap::{Parser, Subcommand, ValueEnum};
use rune_proto::{NodeRuneLink, PublicKeyBytes, RuneId, RuneLink};

use crate::{
    config::{ByteSize, NodeConfig},
    error::NodeError,
    keys::NodeKeyPair,
    storage::NodeStorage,
};

#[derive(Parser, Debug)]
#[command(name = "rune-node", version, about = "Rune self-hosted / public blind node")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum InitMode {
    Private,
    Public,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Initialize `node.toml`, generate `node.key` (0600), prepare SQLite, and print `rune://node/...`.
    Init {
        /// Path where `node.toml` will be saved.
        #[arg(long, default_value = "./node.toml")]
        config: PathBuf,

        /// Data directory for `node.key`, `rune-node.db`, and `blobs/`.
        #[arg(long, default_value = "./rune-node-data")]
        data_dir: PathBuf,

        /// Operating mode preset (`private` or `public`).
        #[arg(long, value_enum)]
        mode: Option<InitMode>,

        /// Optional owner `RuneId` (64-char hex Ed25519 pubkey).
        #[arg(long)]
        owner: Option<String>,

        /// Maximum disk quota (e.g. `10GB`, `500MB`).
        #[arg(long)]
        max_disk: Option<String>,

        /// Maximum single stored blob size (e.g. `25MB`, `256MB`).
        #[arg(long)]
        max_blob: Option<String>,

        /// Optional public HTTPS API URL (e.g. `https://node.example.org`).
        #[arg(long)]
        api_url: Option<String>,

        /// Optional public relay URL.
        #[arg(long)]
        relay_url: Option<String>,

        /// Skip interactive prompts and use flags / defaults.
        #[arg(long)]
        non_interactive: bool,

        /// Overwrite existing `node.toml` if present.
        #[arg(long)]
        force: bool,
    },

    /// Print node identity, `rune://node/...` link, and current storage statistics.
    Info {
        #[arg(long, default_value = "./node.toml")]
        config: PathBuf,
    },

    /// Create an atomic online SQLite snapshot (`VACUUM INTO`) of encrypted node data.
    Snapshot {
        #[arg(long, default_value = "./node.toml")]
        config: PathBuf,

        /// Destination file path for the snapshot `.db`.
        #[arg(long)]
        out: PathBuf,
    },

    /// Run `rune-node` (Step 1 verifies config, keys, and SQLite; Step 2+ starts axum & iroh).
    Run {
        #[arg(long, default_value = "./node.toml")]
        config: PathBuf,
    },

    /// One-command self-update (hybrid GitHub + P2P mirror, Ed25519 + BLAKE3/SHA-256 verified).
    Update {
        /// Path to `node.toml` (auto-detects `/etc/rune-node/node.toml` or `./node.toml` if omitted).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Only check if a signed newer version is available without replacing the binary.
        #[arg(long)]
        check_only: bool,

        /// Optional custom HTTPS URL for `latest.json`.
        #[arg(long)]
        manifest_url: Option<String>,

        /// Optional peer `rune-node` URL or `rune://node/...` link for P2P fallback.
        #[arg(long = "peer-node")]
        peer_nodes: Vec<String>,

        /// Systemd service name to restart after updating (auto-detects `rune-node.service` if active).
        #[arg(long)]
        restart_service: Option<String>,

        /// Do not restart systemd service after swapping the binary.
        #[arg(long)]
        no_restart: bool,
    },
}

/// Output returned by `init_node` so callers (CLI and tests) can inspect generated artifacts.
#[derive(Debug)]
pub struct InitResult {
    pub config: NodeConfig,
    pub node_link: String,
    pub node_id_hex: String,
}

#[derive(Debug)]
pub struct InitOptions {
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub mode: InitMode,
    pub owner: Option<RuneId>,
    pub max_disk: Option<ByteSize>,
    pub max_blob: Option<ByteSize>,
    pub api_url: Option<String>,
    pub relay_url: Option<String>,
    pub force: bool,
}

/// Performs complete node initialization (`node.toml`, `node.key`, SQLite schema, `blobs/`).
pub async fn init_node(opts: InitOptions) -> Result<InitResult, NodeError> {
    if opts.config_path.exists() && !opts.force {
        return Err(NodeError::Conflict(format!(
            "{} already exists (pass --force to overwrite)",
            opts.config_path.display()
        )));
    }

    let mut cfg = match opts.mode {
        InitMode::Private => NodeConfig::private_preset(opts.data_dir, opts.owner),
        InitMode::Public => NodeConfig::public_preset(opts.data_dir, opts.owner),
    };
    if let Some(d) = opts.max_disk {
        cfg.limits.max_disk_bytes = d;
    }
    if let Some(b) = opts.max_blob {
        cfg.storage.max_stored_blob_bytes = b;
    }
    if let Some(api) = opts.api_url {
        cfg.node.public_api_url = Some(api);
    }
    if let Some(relay) = opts.relay_url {
        cfg.node.public_relay_url = Some(relay);
    }

    cfg.validate()?;
    cfg.save_toml(&opts.config_path)?;

    let kp = NodeKeyPair::load_or_generate(&cfg.key_path())?;
    let _storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir()).await?;

    let node_id = kp.node_id();
    let link = RuneLink::Node(NodeRuneLink {
        endpoint: cfg.to_endpoint(node_id),
        is_public: cfg.is_public_node(),
        access_ticket: None,
    })
    .encode()?;

    Ok(InitResult {
        config: cfg,
        node_link: link,
        node_id_hex: node_id.0.to_hex(),
    })
}

pub fn build_node_link(cfg: &NodeConfig, kp: &NodeKeyPair) -> Result<String, NodeError> {
    let node_id = kp.node_id();
    let link = RuneLink::Node(NodeRuneLink {
        endpoint: cfg.to_endpoint(node_id),
        is_public: cfg.is_public_node(),
        access_ticket: None,
    })
    .encode()?;
    Ok(link)
}

pub async fn run_cli(cli: Cli) -> Result<(), NodeError> {
    match cli.command {
        Command::Init {
            config,
            data_dir,
            mode,
            owner,
            max_disk,
            max_blob,
            api_url,
            relay_url,
            non_interactive,
            force,
        } => {
            let answers = if non_interactive {
                let parsed_owner = owner
                    .as_deref()
                    .map(PublicKeyBytes::from_hex)
                    .transpose()?
                    .map(RuneId);
                let parsed_disk = max_disk
                    .as_deref()
                    .map(ByteSize::parse_str)
                    .transpose()
                    .map_err(NodeError::Config)?;
                InteractiveInitAnswers {
                    mode: mode.unwrap_or(InitMode::Private),
                    owner: parsed_owner,
                    max_disk: parsed_disk,
                    api_url,
                }
            } else {
                interactive_init_prompts(mode, owner, max_disk, api_url)?
            };

            let parsed_blob = max_blob
                .as_deref()
                .map(ByteSize::parse_str)
                .transpose()
                .map_err(NodeError::Config)?;

            let res = init_node(InitOptions {
                config_path: config.clone(),
                data_dir,
                mode: answers.mode,
                owner: answers.owner,
                max_disk: answers.max_disk,
                max_blob: parsed_blob,
                api_url: answers.api_url,
                relay_url,
                force,
            })
            .await?;

            println!("Initialized rune-node successfully!");
            println!("  Config:  {}", config.display());
            println!("  NodeId:  {}", res.node_id_hex);
            println!("  Link:    {}", res.node_link);
            Ok(())
        }
        Command::Info { config } => print_node_info(&config).await,
        Command::Snapshot { config, out } => {
            let cfg = NodeConfig::load_toml(&config)?;
            let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir()).await?;
            storage.create_snapshot(&out).await?;
            println!("Snapshot written atomically to {}", out.display());
            Ok(())
        }
        Command::Run { config } => {
            let cfg = NodeConfig::load_toml(&config)?;
            let kp = NodeKeyPair::load_or_generate(&cfg.key_path())?;
            let kp_for_p2p = NodeKeyPair::from_secret_bytes(kp.to_secret_bytes());
            let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir()).await?;
            let (jm, sync, fk) = storage.verify_pragmas().await?;
            let link = build_node_link(&cfg, &kp)?;
            let listen_addr = cfg.node.listen_http.clone();
            let quic_bind: std::net::SocketAddr = cfg
                .node
                .listen_quic
                .parse()
                .map_err(|e| NodeError::Config(format!("invalid node.listen_quic '{}': {e}", cfg.node.listen_quic)))?;
            let custom_relays: Vec<iroh::RelayUrl> = cfg
                .node
                .public_relay_url
                .as_deref()
                .and_then(|s| s.parse().ok())
                .into_iter()
                .collect();

            let auto_update_enabled = cfg.node.auto_update;
            let auto_update_interval = cfg.node.auto_update_interval_secs.max(300);
            let cfg_for_updater = cfg.clone();
            let config_path_for_updater = config.clone();

            let service = crate::service::NodeService::new(cfg, kp, storage);
            let embedded_turn = match crate::turn::EmbeddedTurnServer::start_from_config(&cfg_for_updater).await {
                Ok(Some(turn_srv)) => {
                    let rt = turn_srv.runtime_info();
                    service.set_turn_runtime(Some(rt.clone()));
                    tracing::info!(
                        bind = %turn_srv.bound_addr(),
                        public_host = %rt.public_host,
                        public_port = rt.public_port,
                        tcp_enabled = rt.tcp_enabled,
                        realm = %rt.realm,
                        allow_private_peers = cfg_for_updater.effective_turn_allow_private_peers(),
                        "embedded STUN/TURN media relay started"
                    );
                    println!(
                        "rune-node STUN/TURN: udp{}://{} (public {}:{})",
                        if rt.tcp_enabled { "+tcp" } else { "" },
                        turn_srv.bound_addr(),
                        rt.public_host,
                        rt.public_port
                    );
                    Some(turn_srv)
                }
                Ok(None) => {
                    tracing::debug!("embedded STUN/TURN disabled or no public_api_url/public_ip configured");
                    None
                }
                Err(e) => {
                    tracing::warn!(error = %e, "embedded STUN/TURN failed to bind; continuing without TURN relay");
                    None
                }
            };
            let p2p_server = crate::p2p::NodeP2pServer::bind(
                service.clone(),
                &kp_for_p2p,
                Some(quic_bind),
                custom_relays,
            )
            .await?;
            let p2p_endpoint = p2p_server.endpoint().clone();
            let p2p_addr = p2p_server.endpoint_addr();

            tracing::info!(
                node_id = %service.node_id().0,
                listen_http = %listen_addr,
                iroh_id = %p2p_addr.id,
                journal_mode = %jm,
                synchronous = sync,
                foreign_keys = fk,
                auto_update = auto_update_enabled,
                mirror_releases = cfg_for_updater.node.mirror_releases,
                "starting rune-node HTTP/WS + iroh QUIC server"
            );
            println!("rune-node HTTP/WS: http://{listen_addr}");
            println!("rune-node iroh ID: {}", p2p_addr.id);
            println!("rune-node link:    {link}");

            let (update_restart_tx, mut update_restart_rx) = tokio::sync::oneshot::channel::<()>();
            let auto_update_task = if auto_update_enabled || cfg_for_updater.node.mirror_releases {
                Some(tokio::spawn(async move {
                    let mut restart_tx = Some(update_restart_tx);
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(auto_update_interval));
                    // Wait 60s after boot before the first background check
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    loop {
                        interval.tick().await;
                        let can_self_swap = auto_update_enabled
                            && std::env::current_exe()
                                .map(|p| crate::updater::is_target_binary_writable(&p))
                                .unwrap_or(false);
                        let Ok(opts) = crate::updater::NodeUpdateOptions::from_config(
                            Some(config_path_for_updater.clone()),
                            Some(&cfg_for_updater),
                            None,
                            vec![],
                            !can_self_swap,
                            None,
                        ) else {
                            continue;
                        };
                        match crate::updater::run_node_update(opts).await {
                            Ok(crate::updater::NodeUpdateOutcome::Updated {
                                previous_version,
                                new_version,
                                source,
                                ..
                            }) => {
                                tracing::info!(
                                    from = %previous_version,
                                    to = %new_version,
                                    source = %source,
                                    "rune-node auto-updated; exiting for supervisor restart"
                                );
                                if let Some(tx) = restart_tx.take() {
                                    let _ = tx.send(());
                                }
                                break;
                            }
                            Ok(crate::updater::NodeUpdateOutcome::UpdateAvailable {
                                latest_version,
                                source,
                                ..
                            }) => {
                                tracing::info!(
                                    latest = %latest_version,
                                    source = %source,
                                    "signed rune-node update available (run `sudo rune-node update` or enable rune-node-update.timer)"
                                );
                            }
                            Ok(crate::updater::NodeUpdateOutcome::UpToDate {
                                latest_version,
                                mirror_synced,
                                ..
                            }) => {
                                tracing::debug!(
                                    version = %latest_version,
                                    mirror_synced,
                                    "rune-node up to date"
                                );
                            }
                            Err(e) => {
                                tracing::debug!(error = %e, "background update check skipped");
                            }
                        }
                    }
                }))
            } else {
                None
            };

            let p2p_task = tokio::spawn(p2p_server.run_accept_loop());
            let app = crate::api::build_router(service);
            let listener = tokio::net::TcpListener::bind(&listen_addr).await?;
            let restart_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let restart_flag = std::sync::Arc::clone(&restart_requested);
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = &mut update_restart_rx => {
                            restart_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                })
                .await?;

            if let Some(h) = auto_update_task {
                h.abort();
            }
            if let Some(turn_srv) = embedded_turn {
                let _ = turn_srv.close().await;
            }
            p2p_endpoint.close().await;
            let _ = p2p_task.await;
            if restart_requested.load(std::sync::atomic::Ordering::SeqCst) {
                // Non-zero exit so systemd `Restart=on-failure` or Docker restarts straight into the new binary.
                std::process::exit(75);
            }
            Ok(())
        }
        Command::Update {
            config,
            check_only,
            manifest_url,
            peer_nodes,
            restart_service,
            no_restart,
        } => {
            let resolved_config = config.or_else(|| {
                let etc = PathBuf::from("/etc/rune-node/node.toml");
                if etc.is_file() {
                    Some(etc)
                } else {
                    let local = PathBuf::from("./node.toml");
                    local.is_file().then_some(local)
                }
            });
            let cfg_opt = match &resolved_config {
                Some(p) => Some(NodeConfig::load_toml(p)?),
                None => None,
            };
            let effective_restart = if no_restart || check_only {
                None
            } else if let Some(svc) = restart_service {
                Some(svc)
            } else if crate::updater::is_systemd_service_active("rune-node.service") {
                Some("rune-node.service".to_string())
            } else {
                None
            };

            let opts = crate::updater::NodeUpdateOptions::from_config(
                resolved_config,
                cfg_opt.as_ref(),
                manifest_url,
                peer_nodes,
                check_only,
                effective_restart,
            )?;

            match crate::updater::run_node_update(opts).await? {
                crate::updater::NodeUpdateOutcome::UpToDate {
                    current_version,
                    latest_version,
                    source,
                    mirror_synced,
                } => {
                    println!(
                        "rune-node is up to date (v{current_version}, latest v{latest_version} via {source}, mirror_synced={mirror_synced})."
                    );
                }
                crate::updater::NodeUpdateOutcome::UpdateAvailable {
                    current_version,
                    latest_version,
                    source,
                    artifact_key,
                    size_bytes,
                    changelog,
                } => {
                    println!(
                        "Verified update available: v{current_version} -> v{latest_version} ({artifact_key}, {size_bytes} bytes via {source})"
                    );
                    if !changelog.is_empty() {
                        println!("Changelog: {changelog}");
                    }
                    println!("Run `sudo rune-node update` to install.");
                }
                crate::updater::NodeUpdateOutcome::Updated {
                    previous_version,
                    new_version,
                    source,
                    binary_path,
                    db_backup_path,
                    service_restarted,
                    mirror_synced,
                } => {
                    println!(
                        "Updated rune-node: v{previous_version} -> v{new_version} (via {source}, Ed25519 + BLAKE3 + SHA-256 verified)"
                    );
                    println!("  Binary:  {}", binary_path.display());
                    if let Some(bak) = db_backup_path {
                        println!("  Backup:  {}", bak.display());
                    }
                    if let Some(svc) = service_restarted {
                        println!("  Service: restarted {svc}");
                    }
                    if mirror_synced > 0 {
                        println!("  Mirror:  synced {mirror_synced} verified release artifacts");
                    }
                }
            }
            Ok(())
        }
    }
}

async fn print_node_info(config_path: &Path) -> Result<(), NodeError> {
    let cfg = NodeConfig::load_toml(config_path)?;
    let kp = NodeKeyPair::load(&cfg.key_path())?;
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir()).await?;
    let stats = storage.stats().await?;
    let link = build_node_link(&cfg, &kp)?;

    println!("NodeId:         {}", kp.node_id().0);
    println!("Rune link:      {link}");
    println!("Relay mode:     {:?}", cfg.relay.mode);
    println!("Storage mode:   {:?}", cfg.storage.mode);
    println!(
        "Embedded TURN:  {} (udp {}, ports {}..={})",
        if cfg.turn.enabled { "enabled" } else { "disabled" },
        cfg.turn.listen_udp,
        cfg.turn.min_port,
        cfg.turn.max_port
    );
    println!("Max disk:       {}", cfg.limits.max_disk_bytes);
    println!("Max blob:       {}", cfg.storage.max_stored_blob_bytes);
    println!("Guilds:         {}/{}", stats.guild_count, cfg.storage.max_guilds);
    println!("Envelopes:      {}", stats.envelope_count);
    println!("Blobs:          {} ({} bytes)", stats.blob_count, stats.total_blob_bytes);
    println!("Vaults:         {}", stats.vault_count);
    println!("Tombstones:     {}", stats.tombstone_count);
    Ok(())
}

fn prompt_line(label: &str) -> Result<String, NodeError> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

struct InteractiveInitAnswers {
    mode: InitMode,
    owner: Option<RuneId>,
    max_disk: Option<ByteSize>,
    api_url: Option<String>,
}

fn interactive_init_prompts(
    mode_flag: Option<InitMode>,
    owner_flag: Option<String>,
    max_disk_flag: Option<String>,
    api_url_flag: Option<String>,
) -> Result<InteractiveInitAnswers, NodeError> {
    let mode = match mode_flag {
        Some(m) => m,
        None => {
            let ans = prompt_line("1/4 Node mode [private/public] (default: private): ")?;
            match ans.to_ascii_lowercase().as_str() {
                "public" => InitMode::Public,
                "" | "private" => InitMode::Private,
                other => return Err(NodeError::Config(format!("invalid mode '{other}'"))),
            }
        }
    };

    let owner_str = match owner_flag {
        Some(o) => o,
        None => prompt_line("2/4 Owner RuneId hex (optional, press Enter to skip): ")?,
    };
    let owner = if owner_str.is_empty() {
        None
    } else {
        Some(RuneId(PublicKeyBytes::from_hex(&owner_str)?))
    };

    let disk_str = match max_disk_flag {
        Some(d) => d,
        None => prompt_line("3/4 Max disk quota (e.g. 10GB, default: 10GB): ")?,
    };
    let max_disk = if disk_str.is_empty() {
        None
    } else {
        Some(ByteSize::parse_str(&disk_str).map_err(NodeError::Config)?)
    };

    let api_str = match api_url_flag {
        Some(a) => a,
        None => prompt_line("4/4 Public HTTPS domain/URL (optional, press Enter for IP only): ")?,
    };
    let api_url = if api_str.is_empty() {
        None
    } else {
        Some(api_str)
    };

    Ok(InteractiveInitAnswers {
        mode,
        owner,
        max_disk,
        api_url,
    })
}
