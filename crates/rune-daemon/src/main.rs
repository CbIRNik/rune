//! Rune local user daemon binary:
//! SQLite `WAL + FULL` local state + `Argon2id` device lock + OpenMLS + `iroh` P2P +
//! hardened local IPC (`127.0.0.1` HTTP/WS + optional Unix Domain Socket with `0600` Bearer token).

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use clap::Parser;
use rune_core::lock::KdfParams;
use rune_daemon::{
    engine::DaemonEngine,
    ipc::{
        IpcConfig, IpcState, bind_loopback_tcp, build_ipc_router, generate_and_save_ipc_token,
    },
    storage::DaemonStorage,
};
use rune_proto::IPC_PROTOCOL_VERSION;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "rune-daemon", version, about = "Rune local E2EE/P2P user daemon")]
struct Cli {
    /// Directory storing local encrypted SQLite database and `ipc.token` (`0600`).
    #[arg(long, default_value = "./rune-daemon-data")]
    data_dir: PathBuf,

    /// Loopback TCP port for local HTTP/WS IPC (`127.0.0.1:<port>`, `0` for ephemeral).
    #[arg(long, default_value_t = 17890)]
    ipc_port: u16,

    /// Local UDP port for `iroh` QUIC P2P endpoint (`0` for OS-assigned ephemeral port).
    #[arg(long, default_value_t = 0)]
    p2p_port: u16,

    /// Optional Unix Domain Socket path for local IPC (macOS/Linux, `0600`).
    #[arg(long)]
    bind_uds: Option<PathBuf>,

    /// Additional allowed browser `Origin` headers (repeatable, e.g. `--allow-origin http://localhost:4173`).
    #[arg(long = "allow-origin")]
    allow_origins: Vec<String>,

    /// Disable loopback TCP IPC listener (requires `--bind-uds`).
    #[arg(long, default_value_t = false)]
    no_tcp: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    if cli.no_tcp && cli.bind_uds.is_none() {
        return Err("cannot set --no-tcp without specifying --bind-uds".into());
    }

    std::fs::create_dir_all(&cli.data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cli.data_dir, std::fs::Permissions::from_mode(0o700));
    }

    let db_path = cli.data_dir.join("daemon.db");
    let token_path = cli.data_dir.join("ipc.token");

    let storage = DaemonStorage::open(&db_path).await?;
    let token = generate_and_save_ipc_token(&token_path)?;
    let p2p_bind = Some(SocketAddr::from(([0, 0, 0, 0], cli.p2p_port)));
    let engine = Arc::new(Mutex::new(DaemonEngine::new(
        storage,
        KdfParams::production(),
        p2p_bind,
    )));

    let mut handles = Vec::new();
    let mut shared_state: Option<IpcState> = None;

    if !cli.no_tcp {
        let (listener, bound_addr) = bind_loopback_tcp(cli.ipc_port).await?;
        let ipc_cfg = IpcConfig::default_for_port(bound_addr.port(), cli.allow_origins.clone());
        let state = IpcState::new(Arc::clone(&engine), token.clone(), ipc_cfg);
        shared_state = Some(state.clone());
        let router = build_ipc_router(state);

        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            ipc_version = IPC_PROTOCOL_VERSION,
            addr = %bound_addr,
            token_file = %token_path.display(),
            "rune-daemon TCP IPC listening on loopback"
        );
        handles.push(tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        }));
    }

    #[cfg(unix)]
    let bound_uds_cleanup = if let Some(uds_path) = cli.bind_uds {
        let (uds_listener, bound_uds) = rune_daemon::ipc::bind_uds_0600(&uds_path)?;
        let mut uds_cfg = IpcConfig::default_for_port(cli.ipc_port, cli.allow_origins.clone());
        uds_cfg.allow_uds_without_host = true;
        // Share the single `IpcState` (and single background driver!) when both TCP and UDS are active.
        let state = match shared_state.as_ref() {
            Some(base) => base.with_config(uds_cfg),
            None => IpcState::new(Arc::clone(&engine), token.clone(), uds_cfg),
        };
        let router = build_ipc_router(state);

        tracing::info!(
            uds = %bound_uds.display(),
            token_file = %token_path.display(),
            "rune-daemon UDS IPC listening"
        );
        handles.push(tokio::spawn(async move {
            let _ = axum::serve(uds_listener, router).await;
        }));
        Some(bound_uds)
    } else {
        None
    };

    #[cfg(not(unix))]
    if cli.bind_uds.is_some() {
        return Err("--bind-uds is only supported on Unix platforms".into());
    }

    tokio::signal::ctrl_c().await?;
    tracing::info!("shutting down rune-daemon");
    for h in handles {
        h.abort();
    }
    engine.lock().await.lock_profile().await;
    let _ = std::fs::remove_file(&token_path);
    #[cfg(unix)]
    if let Some(uds) = bound_uds_cleanup {
        let _ = std::fs::remove_file(uds);
    }
    Ok(())
}
