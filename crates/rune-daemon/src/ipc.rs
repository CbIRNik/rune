use std::{
    collections::{HashMap, HashSet},
    hint::black_box,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{
        DefaultBodyLimit, Path as AxumPath, Query, State,
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use iroh::EndpointAddr;
use rand::{RngCore, rngs::OsRng};
use rune_core::{identity::export_profile_backup, keys::SeedWordCount, lock::KdfParams};
use rune_proto::{
    ChannelId, ClientCommand, DaemonEvent, GuildId, GuildMemberSnapshot, GuildSnapshot,
    HydratedMessage, IPC_PROTOCOL_VERSION, PrivacyLevel, PublicKeyBytes, RuneLink,
    WorkspaceSnapshot,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore, broadcast::error::RecvError};
use tower_http::trace::TraceLayer;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    engine::DaemonEngine,
    error::DaemonError,
    plugins::{
        PluginManager, RegisterProxiedAudioInput, resolve_and_pin_safe_upstream_audio_url,
        validate_safe_upstream_audio_url,
    },
    profile::ProfileUnlockResult,
};

const MAX_IPC_HTTP_BODY_BYTES: usize = 32 * 1024 * 1024; // 32 MiB (loopback authenticated file blob uploads)
const MAX_IPC_WS_FRAME_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_CONCURRENT_IPC_WS: usize = 32;
const WS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const WS_PROTOCOL_NAME: &str = "rune-ipc.v1";
const WS_TOKEN_PROTOCOL_PREFIX: &str = "rune-bearer.";

/// Deterministic DM channel ID used for 1-to-1 DM IPC commands.
pub const DEFAULT_DM_CHANNEL_ID: ChannelId = ChannelId(Uuid::nil());

/// Configuration for the local IPC server (`127.0.0.1` HTTP/WS and optional Unix Domain Socket).
#[derive(Clone, Debug)]
pub struct IpcConfig {
    /// Allowed browser `Origin` headers (exact `scheme://host[:port]` matches).
    pub allowed_origins: Vec<String>,
    /// True when serving on a local Unix Domain Socket (allows omitted `Host` header).
    pub allow_uds_without_host: bool,
}

impl IpcConfig {
    /// Strict default allowlist for local Web UI (`apps/web` Tauri/desktop) and loopback IPC port.
    /// Vite/Node dev server origins (`:5173`, `:5174`, `:3000`) are permitted ONLY in debug builds!
    pub fn default_for_port(ipc_port: u16, extra_origins: Vec<String>) -> Self {
        let mut allowed = vec![
            "tauri://localhost".to_string(),
            "https://tauri.localhost".to_string(),
        ];
        #[cfg(debug_assertions)]
        {
            allowed.extend([
                "http://localhost:5173".to_string(),
                "http://127.0.0.1:5173".to_string(),
                "http://localhost:5174".to_string(),
                "http://127.0.0.1:5174".to_string(),
                "http://localhost:3000".to_string(),
                "http://127.0.0.1:3000".to_string(),
            ]);
        }
        if ipc_port > 0 {
            allowed.push(format!("http://127.0.0.1:{ipc_port}"));
            allowed.push(format!("http://localhost:{ipc_port}"));
        }
        allowed.extend(extra_origins);
        Self {
            allowed_origins: allowed,
            allow_uds_without_host: false,
        }
    }
}

/// Shared IPC server state holding the single local `DaemonEngine` and `0600` Bearer token.
#[derive(Clone)]
pub struct IpcState {
    engine: Arc<Mutex<DaemonEngine>>,
    token: Arc<Zeroizing<String>>,
    allowed_origins: Arc<HashSet<String>>,
    allow_uds_without_host: bool,
    ws_slots: Arc<Semaphore>,
    /// Lock-free cached `UpdateExecutionContext` so `CheckForUpdates` / `DownloadUpdate` NEVER
    /// stall even if a slow background node sync briefly holds `Mutex<DaemonEngine>`.
    update_ctx_cache: Arc<tokio::sync::RwLock<Option<crate::updater::UpdateExecutionContext>>>,
    /// Lock-free platform plugin manager & loopback audio proxy store.
    plugins: Option<PluginManager>,
    /// Lock-free local SQLite message reader shared with `DaemonEngine` so opening chats takes ~1 ms!
    local_reader: Option<Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>>>,
    /// Lock-free health status slots so `/v1/health` NEVER blocks on `Mutex<DaemonEngine>`.
    unlocked_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
    p2p_addr_slot: Option<Arc<tokio::sync::RwLock<Option<EndpointAddr>>>>,
    /// Lock-free broadcast sender so WS clients subscribe immediately without locking `DaemonEngine`!
    events_tx: Option<tokio::sync::broadcast::Sender<DaemonEvent>>,
    /// Dedicated HTTP client for streaming upstream audio over `/v1/audio-share/proxy/{track_id}`
    /// with redirect-SSRF protection.
    audio_proxy_http: reqwest::Client,
}

impl IpcState {
    pub fn new(engine: Arc<Mutex<DaemonEngine>>, token: Zeroizing<String>, cfg: IpcConfig) -> Self {
        let allowed_origins = cfg
            .allowed_origins
            .into_iter()
            .filter_map(|o| normalize_origin(&o))
            .collect();
        let (
            initial_ctx,
            initial_plugins,
            initial_reader,
            unlocked_flag,
            p2p_addr_slot,
            events_tx,
            sync_queue_opt,
        ) = engine
            .try_lock()
            .ok()
            .map(|mut eng| {
                let sq = eng.take_sync_queue();
                (
                    Some(eng.snapshot_update_context()),
                    Some(eng.plugins()),
                    Some(eng.local_reader_slot()),
                    Some(eng.unlocked_flag()),
                    Some(eng.p2p_addr_slot()),
                    Some(eng.events_tx()),
                    sq,
                )
            })
            .unwrap_or((None, None, None, None, None, None, None));

        // Spawn the single unified background push driver + inactivity auto-lock timer
        // (executes KeyPackage uploads strictly OUTSIDE `Mutex<DaemonEngine>`!).
        if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            let eng_bg = Arc::clone(&engine);
            rt_handle.spawn(async move {
                let mut q_opt = sync_queue_opt;
                if q_opt.is_none() {
                    q_opt = eng_bg.lock().await.take_sync_queue();
                }
                let Some(q) = q_opt else {
                    // Another `IpcState` already owns the background driver for this engine.
                    return;
                };
                let mut auto_lock_iv = tokio::time::interval(Duration::from_secs(15));
                auto_lock_iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                auto_lock_iv.tick().await;
                loop {
                    tokio::select! {
                        action_opt = q.recv() => {
                            let Some(action) = action_opt else {
                                break;
                            };
                            let mut eng = eng_bg.lock().await;
                            eng.apply_push_action(action).await;
                        }
                        _ = auto_lock_iv.tick() => {
                            let now = unix_now();
                            let prep_kp = {
                                let mut eng = eng_bg.lock().await;
                                let _ = eng.check_auto_lock(now).await;
                                eng.prepare_replenish_key_packages(now).await
                            };
                            if let Some(prep) = prep_kp {
                                tokio::spawn(async move {
                                    DaemonEngine::execute_replenish_key_packages(prep).await;
                                });
                            }
                        }
                    }
                }
            });
        }

        let audio_proxy_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .tcp_nodelay(true)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many redirects");
                }
                if validate_safe_upstream_audio_url(attempt.url().as_str()).is_err() {
                    return attempt.error("blocked redirect to local/private address");
                }
                attempt.follow()
            }))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            engine,
            token: Arc::new(token),
            allowed_origins: Arc::new(allowed_origins),
            allow_uds_without_host: cfg.allow_uds_without_host,
            ws_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_WS)),
            update_ctx_cache: Arc::new(tokio::sync::RwLock::new(initial_ctx)),
            plugins: initial_plugins,
            local_reader: initial_reader,
            unlocked_flag,
            p2p_addr_slot,
            events_tx,
            audio_proxy_http,
        }
    }

    /// Creates a secondary listener handle (e.g. UDS alongside TCP) sharing the same `DaemonEngine`,
    /// token, caches, and single background driver without spawning a duplicate background loop.
    pub fn with_config(&self, cfg: IpcConfig) -> Self {
        let allowed_origins = cfg
            .allowed_origins
            .into_iter()
            .filter_map(|o| normalize_origin(&o))
            .collect();
        let mut cloned = self.clone();
        cloned.allowed_origins = Arc::new(allowed_origins);
        cloned.allow_uds_without_host = cfg.allow_uds_without_host;
        cloned
    }

    pub async fn plugins(&self) -> PluginManager {
        if let Some(p) = &self.plugins {
            return p.clone();
        }
        self.engine.lock().await.plugins()
    }

    pub fn engine(&self) -> &Arc<Mutex<DaemonEngine>> {
        &self.engine
    }

    /// Verifies Host (DNS-rebinding), Origin (CSRF), and constant-time Bearer token for
    /// auxiliary desktop-native loopback HTTP endpoints mounted alongside `/v1/command`.
    pub fn verify_http_security(&self, headers: &HeaderMap) -> Result<Option<String>, StatusCode> {
        verify_request_security(self, headers, false)
    }
}

/// Attaches the strict CORS headers matching `build_ipc_router` to an auxiliary response.
pub fn attach_cors_headers(resp: Response, origin: Option<String>) -> Response {
    attach_cors(resp, origin)
}

/// Public CORS preflight handler for auxiliary desktop-native loopback endpoints.
pub async fn cors_preflight_handler(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    cors_preflight(State(state), headers).await
}

/// Generates a fresh 32-byte cryptographically random Bearer token and writes it atomically
/// to `token_path` with strict `0600` permissions (and `0700` parent directory) on Unix.
pub fn generate_and_save_ipc_token(token_path: &Path) -> Result<Zeroizing<String>, DaemonError> {
    if let Some(parent) = token_path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }

    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token = Zeroizing::new(hex::encode(raw));

    let tmp_path = token_path.with_file_name(format!(".ipc.token.{}.tmp", Uuid::new_v4()));
    write_secret_file_0600(&tmp_path, token.as_bytes())?;
    std::fs::rename(&tmp_path, token_path)?;
    Ok(token)
}

fn write_secret_file_0600(path: &Path, bytes: &[u8]) -> Result<(), DaemonError> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    }
}

/// Builds the hardened `axum::Router` for local `rune-daemon` IPC (HTTP + WS).
pub fn build_ipc_router(state: IpcState) -> Router {
    Router::new()
        .route("/v1/health", get(health_handler).options(cors_preflight))
        .route("/v1/command", post(command_handler).options(cors_preflight))
        .route("/v1/ws", get(ws_handler).options(cors_preflight))
        .route(
            "/v1/audio-share/proxy/{track_id}",
            get(audio_share_proxy_handler).options(cors_preflight),
        )
        .route(
            "/v1/audio-share/register",
            post(audio_share_register_handler).options(cors_preflight),
        )
        .route(
            "/v1/voice/leave-active",
            post(voice_leave_active_handler).options(cors_preflight),
        )
        .route(
            "/v1/voice/sframe-key",
            get(voice_sframe_key_handler).options(cors_preflight),
        )
        .layer(DefaultBodyLimit::max(MAX_IPC_HTTP_BODY_BYTES))
        .layer(
            TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
                // Redact query strings (e.g. `?s=<stream_token>`) from HTTP trace logs!
                tracing::info_span!(
                    "ipc_http",
                    method = %req.method(),
                    path = %req.uri().path(),
                )
            }),
        )
        .with_state(state)
}

/// Builds a standalone loopback audio proxy router to be merged directly onto the embedded
/// WebView UI origin (`apps/desktop` and `apps/android-core`) so `<audio>` elements stream
/// 100% same-origin (preventing macOS WKWebView cross-origin `MediaElementAudioSourceNode` silence).
pub fn build_audio_proxy_router(state: IpcState) -> Router {
    Router::new()
        .route(
            "/v1/audio-share/proxy/{track_id}",
            get(audio_share_proxy_handler).options(cors_preflight),
        )
        .with_state(state)
}

/// Starts the IPC TCP listener strictly on loopback `127.0.0.1:<port>` (NEVER `0.0.0.0`!).
pub async fn bind_loopback_tcp(port: u16) -> Result<(tokio::net::TcpListener, SocketAddr), DaemonError> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await?;
    let addr = listener.local_addr()?;
    Ok((listener, addr))
}

/// Starts an IPC Unix Domain Socket listener with strict `0600` socket permissions (macOS/Linux).
#[cfg(unix)]
pub fn bind_uds_0600(path: &Path) -> Result<(tokio::net::UnixListener, PathBuf), DaemonError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err(DaemonError::InvalidState(
                "refusing to overwrite existing non-socket path for UDS IPC".into(),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, path.to_path_buf()))
}

// -----------------------------------------------------------------------------
// Security Guards: DNS Rebinding (Host), CSWSH (Origin), Bearer Token (CT-eq)
// -----------------------------------------------------------------------------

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

fn validate_host(headers: &HeaderMap, allow_missing_uds: bool) -> Result<(), StatusCode> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host_val) = hosts.next() else {
        return if allow_missing_uds {
            Ok(())
        } else {
            Err(StatusCode::FORBIDDEN)
        };
    };
    // Reject duplicate Host headers (HTTP request smuggling / DNS rebinding bypass defense).
    if hosts.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let Ok(raw) = host_val.to_str() else {
        return Err(StatusCode::FORBIDDEN);
    };
    let host_only = strip_host_port(raw.trim()).ok_or(StatusCode::FORBIDDEN)?;
    let lower = host_only.to_ascii_lowercase();
    if lower == "127.0.0.1" || lower == "localhost" || lower == "[::1]" {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

fn strip_host_port(raw: &str) -> Option<&str> {
    if raw.is_empty() || raw.contains('/') || raw.contains('@') || raw.contains(' ') {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let close = rest.find(']')?;
        let after = &rest[close + 1..];
        if after.is_empty() {
            return Some(&raw[..=close + 1]);
        }
        let port = after.strip_prefix(':')?;
        port.parse::<u16>().ok()?;
        return Some(&raw[..=close + 1]);
    }
    if let Some((h, port)) = raw.rsplit_once(':') {
        port.parse::<u16>().ok()?;
        Some(h)
    } else {
        Some(raw)
    }
}

fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if !matches!(scheme_lower.as_str(), "http" | "https" | "tauri") {
        return None;
    }
    if rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@') || rest.contains(' ') {
        return None;
    }
    let host_part = strip_host_port(rest)?;
    if host_part.is_empty() {
        return None;
    }
    Some(format!("{scheme_lower}://{}", rest.to_ascii_lowercase()))
}

fn validate_origin(headers: &HeaderMap, allowed: &HashSet<String>) -> Result<Option<String>, StatusCode> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(val) = origins.next() else {
        // Native clients (gpui, CLI, UDS) may omit Origin; Bearer token + Host still enforced.
        return Ok(None);
    };
    // Reject duplicate Origin headers.
    if origins.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let Ok(raw) = val.to_str() else {
        return Err(StatusCode::FORBIDDEN);
    };
    let Some(norm) = normalize_origin(raw) else {
        return Err(StatusCode::FORBIDDEN);
    };
    if allowed.contains(&norm) {
        Ok(Some(raw.to_string()))
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

fn extract_bearer_from_auth_header(headers: &HeaderMap) -> Option<&str> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    val.strip_prefix("Bearer ")
}

fn extract_ws_bearer_subprotocol(headers: &HeaderMap) -> Option<&str> {
    let val = headers.get(header::SEC_WEBSOCKET_PROTOCOL)?.to_str().ok()?;
    for item in val.split(',') {
        let trimmed = item.trim();
        if let Some(tok) = trimmed.strip_prefix(WS_TOKEN_PROTOCOL_PREFIX) {
            return Some(tok);
        }
    }
    None
}

fn has_ws_ipc_subprotocol(headers: &HeaderMap) -> bool {
    headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.split(',').any(|p| p.trim() == WS_PROTOCOL_NAME))
}

fn verify_request_security(
    state: &IpcState,
    headers: &HeaderMap,
    allow_ws_subprotocol_token: bool,
) -> Result<Option<String>, StatusCode> {
    // 1. DNS Rebinding guard (Host header).
    validate_host(headers, state.allow_uds_without_host)?;
    // 2. CSWSH / CSRF guard (strict Origin allowlist).
    let origin = validate_origin(headers, &state.allowed_origins)?;
    // 3. Constant-time Bearer token check.
    let provided = extract_bearer_from_auth_header(headers).or_else(|| {
        if allow_ws_subprotocol_token && has_ws_ipc_subprotocol(headers) {
            extract_ws_bearer_subprotocol(headers)
        } else {
            None
        }
    });
    let Some(tok) = provided else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if !constant_time_eq(tok.as_bytes(), state.token.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(origin)
}

fn attach_cors(mut resp: Response, origin: Option<String>) -> Response {
    if let Some(o) = origin
        && let Ok(val) = HeaderValue::from_str(&o)
    {
        let h = resp.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
        h.insert(header::VARY, HeaderValue::from_static("Origin"));
        h.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization, Content-Type, Range"),
        );
        h.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("Content-Range, Accept-Ranges, Content-Length, Content-Type"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, HEAD, POST, OPTIONS"),
        );
    }
    resp
}

// -----------------------------------------------------------------------------
// HTTP & WebSocket Handlers
// -----------------------------------------------------------------------------

async fn cors_preflight(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    if validate_host(&headers, state.allow_uds_without_host).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(origin) = validate_origin(&headers, &state.allowed_origins) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let req_method = headers
        .get(header::ACCESS_CONTROL_REQUEST_METHOD)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<Method>().ok());
    if let Some(m) = req_method
        && !matches!(m, Method::GET | Method::HEAD | Method::POST | Method::OPTIONS)
    {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    attach_cors(StatusCode::NO_CONTENT.into_response(), origin)
}

#[derive(Serialize)]
struct IpcHealthResponse {
    status: &'static str,
    daemon_version: &'static str,
    ipc_version: u32,
    unlocked: bool,
    p2p_addr: Option<EndpointAddr>,
}

async fn health_handler(State(state): State<IpcState>, headers: HeaderMap) -> Response {
    let origin = match verify_request_security(&state, &headers, false) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let (unlocked, p2p_addr) = if let (Some(u), Some(p)) =
        (&state.unlocked_flag, &state.p2p_addr_slot)
    {
        // Lock-free `< 0.05 ms` health check (NEVER waits on Mutex<DaemonEngine>!).
        (
            u.load(std::sync::atomic::Ordering::Relaxed),
            p.read().await.clone(),
        )
    } else {
        let eng = state.engine.lock().await;
        (eng.profiles().active_session().is_some(), eng.p2p_addr())
    };
    let resp = Json(IpcHealthResponse {
        status: "ok",
        daemon_version: env!("CARGO_PKG_VERSION"),
        ipc_version: IPC_PROTOCOL_VERSION,
        unlocked,
        p2p_addr,
    })
    .into_response();
    attach_cors(resp, origin)
}

async fn command_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Authenticate & check Host/Origin BEFORE parsing a single byte of JSON!
    let origin = match verify_request_security(&state, &headers, false) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let cmd: ClientCommand = match serde_json::from_slice(&body) {
        Ok(c) => c,
        Err(e) => {
            let err_events = vec![DaemonEvent::Error {
                code: "invalid_command".into(),
                message: e.to_string(),
            }];
            return attach_cors((StatusCode::BAD_REQUEST, Json(err_events)).into_response(), origin);
        }
    };
    let events = dispatch_command_with_cache(
        &state.engine,
        Some(&state.update_ctx_cache),
        state.local_reader.as_ref(),
        cmd,
        true,
    )
    .await;
    attach_cors(Json(events).into_response(), origin)
}

async fn voice_leave_active_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
) -> Response {
    let origin = match verify_request_security(&state, &headers, false) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let left = {
        let mut eng = state.engine.lock().await;
        eng.leave_active_voice_now().await
    };
    attach_cors(Json(serde_json::json!({ "ok": true, "left": left })).into_response(), origin)
}

#[derive(Deserialize)]
struct SframeKeyQuery {
    room_id: String,
}

async fn voice_sframe_key_handler(
    State(state): State<IpcState>,
    Query(query): Query<SframeKeyQuery>,
    headers: HeaderMap,
) -> Response {
    let origin = match verify_request_security(&state, &headers, false) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let res = {
        let eng = state.engine.lock().await;
        eng.export_sframe_key_b64(&query.room_id)
    };
    match res {
        Ok(key_b64) => attach_cors(
            Json(serde_json::json!({ "ok": true, "key_b64": key_b64 })).into_response(),
            origin,
        ),
        Err(err) => attach_cors(
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response(),
            origin,
        ),
    }
}

#[derive(Deserialize)]
struct AudioProxyQuery {
    s: Option<String>,
}

#[derive(Deserialize)]
struct RegisterProxiedAudioReq {
    source_url: String,
    stream_url: String,
    title: String,
    author: String,
    #[serde(default)]
    duration_sec: u64,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    plugin_id: Option<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
}

async fn audio_share_register_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<RegisterProxiedAudioReq>,
) -> Response {
    let origin = match verify_request_security(&state, &headers, false) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let plugins = state.plugins().await;
    let res = plugins
        .audio_proxy()
        .register(RegisterProxiedAudioInput {
            source_url: req.source_url,
            stream_url: req.stream_url,
            title: req.title,
            author: req.author,
            duration_sec: req.duration_sec,
            thumbnail_url: req.thumbnail_url,
            mime_type: req.mime_type.unwrap_or_else(|| "audio/webm".to_string()),
            source: req.source.unwrap_or_else(|| "youtube".to_string()),
            plugin_id: req.plugin_id.unwrap_or_else(|| "youtube-newpipe".to_string()),
            headers: req.headers.into_iter().collect(),
        })
        .await;
    match res {
        Ok(wire) => attach_cors(Json(wire).into_response(), origin),
        Err(err) => attach_cors(
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response(),
            origin,
        ),
    }
}

async fn audio_share_proxy_handler(
    State(state): State<IpcState>,
    AxumPath(track_id): AxumPath<String>,
    Query(query): Query<AudioProxyQuery>,
    headers: HeaderMap,
) -> Response {
    if validate_host(&headers, state.allow_uds_without_host).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let origin = match validate_origin(&headers, &state.allowed_origins) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let Some(stream_token) = query.s.as_deref() else {
        return attach_cors(StatusCode::UNAUTHORIZED.into_response(), origin);
    };
    let plugins = state.plugins().await;
    let Some(entry) = plugins
        .audio_proxy()
        .lookup_verified(&track_id, stream_token)
        .await
    else {
        return attach_cors(StatusCode::UNAUTHORIZED.into_response(), origin);
    };

    // DNS-pinned SSRF-safe upstream fetch with manual safe redirect validation (max 4 hops).
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut current_url = entry.upstream_url.clone();
    let mut upstream_opt: Option<reqwest::Response> = None;
    for hop in 0..=4 {
        let (parsed_url, pinned_addr) = match resolve_and_pin_safe_upstream_audio_url(&current_url).await {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(error = %err, "blocked unsafe audio proxy upstream URL");
                return attach_cors(StatusCode::FORBIDDEN.into_response(), origin);
            }
        };
        let host_for_pin = parsed_url
            .host_str()
            .map(|h| h.trim_matches(['[', ']']).to_string())
            .unwrap_or_default();
        let pinned_client = match reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .tcp_nodelay(true)
            .redirect(reqwest::redirect::Policy::none())
            .resolve(&host_for_pin, pinned_addr)
            .build()
        {
            Ok(c) => c,
            Err(_) => state.audio_proxy_http.clone(),
        };
        let mut req = pinned_client.get(parsed_url.clone());
        let mut has_ua = false;
        for (k, v) in &entry.upstream_headers {
            if k.eq_ignore_ascii_case("user-agent") {
                has_ua = true;
            }
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                req = req.header(name, val);
            }
        }
        if !has_ua {
            req = req.header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            );
        }
        if let Some(ref range_val) = range_hdr {
            req = req.header(reqwest::header::RANGE, range_val.as_str());
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(error = %err, "audio share proxy upstream fetch failed");
                return attach_cors(StatusCode::BAD_GATEWAY.into_response(), origin);
            }
        };
        if resp.status().is_redirection() {
            if hop >= 4 {
                return attach_cors(StatusCode::BAD_GATEWAY.into_response(), origin);
            }
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return attach_cors(StatusCode::BAD_GATEWAY.into_response(), origin);
            };
            let next_url = match parsed_url.join(loc) {
                Ok(u) => u.to_string(),
                Err(_) => return attach_cors(StatusCode::BAD_GATEWAY.into_response(), origin),
            };
            current_url = next_url;
            continue;
        }
        upstream_opt = Some(resp);
        break;
    }
    let Some(upstream) = upstream_opt else {
        return attach_cors(StatusCode::BAD_GATEWAY.into_response(), origin);
    };

    let status = StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let raw_content_type = upstream
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| entry.mime_type.clone());
    // Strictly allowlist safe media Content-Types so upstream can NEVER reflect text/html or image/svg+xml on the UI origin!
    let normalized_ct = raw_content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let content_type = if normalized_ct.starts_with("audio/")
        || normalized_ct == "video/webm"
        || normalized_ct == "video/mp4"
        || normalized_ct == "application/ogg"
        || normalized_ct == "application/octet-stream"
    {
        normalized_ct
    } else {
        "application/octet-stream".to_string()
    };
    let content_length = upstream
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_range = upstream
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let accept_ranges = upstream
        .headers()
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| "bytes".to_string());

    let stream = upstream.bytes_stream();
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = status;
    let resp_headers = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&content_type) {
        resp_headers.insert(header::CONTENT_TYPE, v);
    }
    if let Some(cl) = content_length
        && let Ok(v) = HeaderValue::from_str(&cl)
    {
        resp_headers.insert(header::CONTENT_LENGTH, v);
    }
    if let Some(cr) = content_range
        && let Ok(v) = HeaderValue::from_str(&cr)
    {
        resp_headers.insert(header::CONTENT_RANGE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&accept_ranges) {
        resp_headers.insert(header::ACCEPT_RANGES, v);
    }
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    attach_cors(resp, origin)
}

async fn ws_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(code) = verify_request_security(&state, &headers, true) {
        return code.into_response();
    }
    let Ok(permit) = Arc::clone(&state.ws_slots).try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut ws = ws.max_message_size(MAX_IPC_WS_FRAME_BYTES);
    // If browser passed `Sec-WebSocket-Protocol: rune-ipc.v1, rune-bearer.<tok>`,
    // negotiate ONLY `rune-ipc.v1` and NEVER echo the token subprotocol back!
    if has_ws_ipc_subprotocol(&headers) {
        ws = ws.protocols([WS_PROTOCOL_NAME]);
    }
    ws.on_upgrade(move |socket| async move {
        let _ws_permit = permit;
        handle_ws_connection(socket, state).await;
    })
}

async fn handle_ws_connection(socket: WebSocket, state: IpcState) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    // 1. Mandatory `Handshake` with `IPC_PROTOCOL_VERSION` check within `WS_HANDSHAKE_TIMEOUT`.
    let first_msg = match tokio::time::timeout(WS_HANDSHAKE_TIMEOUT, ws_rx.next()).await {
        Ok(Some(Ok(msg))) => msg,
        _ => return,
    };
    let text = match first_msg {
        WsMessage::Text(t) => t,
        WsMessage::Close(_) => return,
        _ => {
            let _ = send_ws_event(
                &mut ws_tx,
                &DaemonEvent::Error {
                    code: "handshake_required".into(),
                    message: "first WebSocket frame must be a JSON Handshake command".into(),
                },
            )
            .await;
            return;
        }
    };
    if text.len() > MAX_IPC_WS_FRAME_BYTES {
        return;
    }

    match serde_json::from_str::<ClientCommand>(&text) {
        Ok(ClientCommand::Handshake { ipc_version, .. }) => {
            let compatible = ipc_version == IPC_PROTOCOL_VERSION;
            let ack = DaemonEvent::HandshakeAck {
                daemon_version: env!("CARGO_PKG_VERSION").to_string(),
                ipc_version: IPC_PROTOCOL_VERSION,
                compatible,
            };
            if send_ws_event(&mut ws_tx, &ack).await.is_err() || !compatible {
                return;
            }
        }
        _ => {
            let _ = send_ws_event(
                &mut ws_tx,
                &DaemonEvent::Error {
                    code: "handshake_required".into(),
                    message: "first command on WebSocket IPC must be Handshake".into(),
                },
            )
            .await;
            return;
        }
    }

    // 2. Subscribe to live `DaemonEvent` broadcast stream lock-free so opening WS NEVER stalls on engine lock!
    let mut events_rx = if let Some(tx) = &state.events_tx {
        tx.subscribe()
    } else {
        let eng = state.engine.lock().await;
        eng.subscribe_events()
    };

    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<WsMessage>(256);
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });
    // Single FIFO command worker per WS client: preserves strict command ordering per connection
    // while keeping `events_rx` broadcast delivery 100% non-blocking even during slow commands!
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel::<ClientCommand>(64);
    let cmd_worker = {
        let state_c = state.clone();
        let out_c = out_tx.clone();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                let replies = dispatch_command_with_cache(
                    &state_c.engine,
                    Some(&state_c.update_ctx_cache),
                    state_c.local_reader.as_ref(),
                    cmd,
                    false,
                )
                .await;
                for ev in replies {
                    if let Ok(json) = serde_json::to_string(&ev)
                        && out_c.send(WsMessage::Text(json.into())).await.is_err()
                    {
                        return;
                    }
                }
            }
        })
    };

    loop {
        tokio::select! {
            broadcast_item = events_rx.recv() => {
                match broadcast_item {
                    Ok(ev) => {
                        if let Ok(json) = serde_json::to_string(&ev)
                            && out_tx.send(WsMessage::Text(json.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        let resync = DaemonEvent::ResyncRequired {
                            reason: "ipc_ws_lagged".into(),
                        };
                        if let Ok(json) = serde_json::to_string(&resync)
                            && out_tx.send(WsMessage::Text(json.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            incoming = ws_rx.next() => {
                let Some(frame_res) = incoming else {
                    break;
                };
                let Ok(frame) = frame_res else {
                    break;
                };
                match frame {
                    WsMessage::Text(txt) => {
                        if txt.len() > MAX_IPC_WS_FRAME_BYTES {
                            if let Ok(json) = serde_json::to_string(&DaemonEvent::Error {
                                code: "frame_too_large".into(),
                                message: "IPC frame exceeds 2 MiB limit".into(),
                            }) {
                                let _ = out_tx.send(WsMessage::Text(json.into())).await;
                            }
                            break;
                        }
                        match serde_json::from_str::<ClientCommand>(&txt) {
                            Ok(cmd) => {
                                if cmd_tx.send(cmd).await.is_err() {
                                    break;
                                }
                            }
                            Err(e) => {
                                if let Ok(json) = serde_json::to_string(&DaemonEvent::Error {
                                    code: "invalid_command".into(),
                                    message: e.to_string(),
                                }) && out_tx.send(WsMessage::Text(json.into())).await.is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    WsMessage::Ping(p) => {
                        if out_tx.send(WsMessage::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
    drop(cmd_tx);
    let _ = cmd_worker.await;
    drop(out_tx);
    let _ = writer_task.await;
}

async fn send_ws_event(
    tx: &mut futures_util::stream::SplitSink<WebSocket, WsMessage>,
    ev: &DaemonEvent,
) -> Result<(), ()> {
    let json = serde_json::to_string(ev).map_err(|_| ())?;
    tx.send(WsMessage::Text(json.into())).await.map_err(|_| ())
}

// -----------------------------------------------------------------------------
// Command Router (`ClientCommand` -> `DaemonEngine` -> `DaemonEvent`)
// -----------------------------------------------------------------------------

/// Routes a `ClientCommand` to `DaemonEngine`.
/// When `include_broadcast_events == false` (WebSocket mode), events already published by
/// `DaemonEngine` onto `events_tx` are omitted from the direct return vector to avoid duplicates.
pub async fn dispatch_command(
    engine: &Arc<Mutex<DaemonEngine>>,
    cmd: ClientCommand,
    include_broadcast_events: bool,
) -> Vec<DaemonEvent> {
    dispatch_command_with_cache(engine, None, None, cmd, include_broadcast_events).await
}

async fn dispatch_command_with_cache(
    engine: &Arc<Mutex<DaemonEngine>>,
    update_ctx_cache: Option<&Arc<tokio::sync::RwLock<Option<crate::updater::UpdateExecutionContext>>>>,
    local_reader: Option<&Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>>>,
    cmd: ClientCommand,
    include_broadcast_events: bool,
) -> Vec<DaemonEvent> {
    let res = dispatch_command_inner(
        engine,
        update_ctx_cache,
        local_reader,
        cmd,
        include_broadcast_events,
    )
    .await;
    match res {
        Ok(events) => events,
        Err(err) => vec![daemon_error_to_event(err)],
    }
}

async fn acquire_update_ctx(
    engine: &Arc<Mutex<DaemonEngine>>,
    cache: Option<&Arc<tokio::sync::RwLock<Option<crate::updater::UpdateExecutionContext>>>>,
) -> crate::updater::UpdateExecutionContext {
    if let Ok(eng) = tokio::time::timeout(Duration::from_millis(250), engine.lock()).await {
        let ctx = eng.snapshot_update_context();
        drop(eng);
        if let Some(c) = cache {
            *c.write().await = Some(ctx.clone());
        }
        return ctx;
    }
    if let Some(c) = cache
        && let Some(cached) = c.read().await.clone()
    {
        return cached;
    }
    let eng = engine.lock().await;
    let ctx = eng.snapshot_update_context();
    drop(eng);
    if let Some(c) = cache {
        *c.write().await = Some(ctx.clone());
    }
    ctx
}

async fn dispatch_command_inner(
    engine: &Arc<Mutex<DaemonEngine>>,
    update_ctx_cache: Option<&Arc<tokio::sync::RwLock<Option<crate::updater::UpdateExecutionContext>>>>,
    local_reader: Option<&Arc<tokio::sync::RwLock<Option<crate::profile::LocalMessageReader>>>>,
    cmd: ClientCommand,
    include_broadcast: bool,
) -> Result<Vec<DaemonEvent>, DaemonError> {
    // Fast lock-free SQLite message history read (~1 ms, NEVER waits on slow node syncs!)
    if let ClientCommand::ListMessages {
        scope_id,
        channel_id,
        include_secret,
        limit,
        before_ts,
    } = &cmd
        && let Some(slot) = local_reader
        && let Some(reader) = slot.read().await.clone()
    {
        let now = unix_now();
        let hydrated = reader
            .read_hydrated_history(scope_id, channel_id, *include_secret, now, *limit, *before_ts)
            .await?;
        return Ok(vec![DaemonEvent::MessageHistory {
            scope_id: scope_id.clone(),
            channel_id: *channel_id,
            messages: hydrated,
        }]);
    }

    // Long-running or latency-sensitive network commands execute completely outside
    // `Mutex<DaemonEngine>` so chat, voice, sync, and shutdown NEVER freeze during updates or
    // offline node probes.
    match cmd {
        ClientCommand::CheckForUpdates => {
            let ctx = acquire_update_ctx(engine, update_ctx_cache).await;
            let outcome = crate::updater::execute_check_for_updates(ctx).await;
            let manifest_for_cache = outcome.latest_manifest.clone();
            let ev = if let Ok(mut eng) =
                tokio::time::timeout(Duration::from_millis(500), engine.lock()).await
            {
                let ev = eng.commit_update_check(outcome);
                let fresh = eng.snapshot_update_context();
                drop(eng);
                if let Some(c) = update_ctx_cache {
                    *c.write().await = Some(fresh);
                }
                ev
            } else {
                if let Some(c) = update_ctx_cache
                    && let Some(m) = manifest_for_cache
                    && let Some(slot) = c.write().await.as_mut()
                {
                    slot.latest_manifest = Some(m);
                }
                outcome.event
            };
            Ok(vec![ev])
        }
        ClientCommand::DownloadUpdate => {
            let ctx = acquire_update_ctx(engine, update_ctx_cache).await;
            let outcome = crate::updater::execute_download_update(ctx).await?;
            let ev = {
                let mut eng = engine.lock().await;
                let ev = eng.commit_update_download(outcome).await;
                let fresh = eng.snapshot_update_context();
                drop(eng);
                if let Some(c) = update_ctx_cache {
                    *c.write().await = Some(fresh);
                }
                ev
            };
            Ok(vec![ev])
        }
        ClientCommand::CheckNodeInfo { node } => {
            let client = {
                let eng = engine.lock().await;
                eng.node_client()
            };
            Ok(vec![probe_node_event(&client, &node).await])
        }
        ClientCommand::QueryPeerPresence { peers } => {
            if peers.is_empty() {
                return Ok(vec![DaemonEvent::PeerPresence { online: vec![] }]);
            }
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_presence_query(&peers)?
            };
            let mut online = prep.local_online;
            if let Some(ws) = &prep.node_ws {
                for id in ws.online_peers_snapshot().await {
                    if peers.contains(&id) && !online.contains(&id) {
                        online.push(id);
                    }
                }
            }
            if !prep.nodes.is_empty() && !prep.chunks.is_empty() {
                let mut futs = Vec::with_capacity(prep.nodes.len() * prep.chunks.len());
                for node in &prep.nodes {
                    for (h, b) in &prep.chunks {
                        let c = prep.node_client.clone();
                        let n = node.clone();
                        let hdrs = h.clone();
                        let body = b.clone();
                        futs.push(async move {
                            tokio::time::timeout(
                                std::time::Duration::from_secs(3),
                                c.query_presence_presigned(&n, hdrs, body),
                            )
                            .await
                        });
                    }
                }
                for res in futures_util::future::join_all(futs).await {
                    if let Ok(Ok(ids)) = res {
                        for id in ids {
                            if !online.contains(&id) {
                                online.push(id);
                            }
                        }
                    }
                }
            }
            Ok(vec![DaemonEvent::PeerPresence { online }])
        }
        ClientCommand::SendCallSignal {
            room_id,
            target,
            signal_json,
            node,
        } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_send_call_signal(room_id, target, signal_json, node)?
            };
            let active_nodes: Vec<_> = prep
                .nodes
                .iter()
                .filter(|n| !prep.node_client.is_in_backoff(n))
                .cloned()
                .collect();
            let target_nodes = if active_nodes.is_empty() {
                prep.nodes.clone()
            } else {
                active_nodes
            };

            // Resolve verified target X25519 device keys outside `Mutex<DaemonEngine>` when not
            // already cached (e.g. non-friend guild voice room participants) so signaling is
            // ALWAYS strictly E2EE (`rune_sig_e2ee == 2`) with ZERO plaintext downgrade!
            let mut target_keys = prep.target_x25519_keys.clone();
            if target_keys.is_empty() {
                let probe_futs = target_nodes.iter().take(4).map(|n| {
                    let c = prep.node_client.clone();
                    let n_c = n.clone();
                    let rid = prep.room_id.clone();
                    let t_id = prep.target;
                    let id_copy =
                        rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                    async move {
                        let card_res = tokio::time::timeout(
                            Duration::from_millis(1200),
                            c.get_user_profile(&n_c, &t_id, Some(&id_copy), None),
                        )
                        .await;
                        let states_res = tokio::time::timeout(
                            Duration::from_millis(1200),
                            c.get_room_voice_states(&n_c, &id_copy, &rid),
                        )
                        .await;
                        (card_res, states_res)
                    }
                });
                let mut found_cards = Vec::new();
                let mut found_states = Vec::new();
                for (card_res, states_res) in futures_util::future::join_all(probe_futs).await {
                    if let Ok(Ok(Some(card))) = card_res
                        && card.rune_id == prep.target
                        && rune_core::identity::verify_user_profile_card(&card).is_ok()
                    {
                        let revoked: Vec<_> = card
                            .revoked_devices
                            .iter()
                            .map(|r| r.device_pubkey)
                            .collect();
                        for d in &card.devices {
                            if !revoked.contains(&d.device_pubkey)
                                && !target_keys.contains(&d.device_x25519_pubkey)
                            {
                                target_keys.push(d.device_x25519_pubkey);
                            }
                        }
                        found_cards.push(card);
                    }
                    if let Ok(Ok(states)) = states_res {
                        for st in states {
                            if st.rune_id == prep.target
                                && rune_core::voice::verify_voice_state(&st).is_ok()
                            {
                                let xk = st.device_cert.device_x25519_pubkey;
                                if !target_keys.contains(&xk) {
                                    target_keys.push(xk);
                                }
                                found_states.push(st);
                            }
                        }
                    }
                }
                if !found_cards.is_empty() || !found_states.is_empty() {
                    let mut eng = engine.lock().await;
                    if eng.profiles().session_epoch() == prep.session_epoch {
                        for c in &found_cards {
                            eng.cache_peer_profile_keys(c);
                        }
                        for st in &found_states {
                            eng.cache_voice_state_key(st);
                        }
                    }
                }
            }

            let wire_signal_json = prep.seal_for_keys(&target_keys)?;

            let mut in_flight: futures_util::stream::FuturesUnordered<_> = target_nodes
                .into_iter()
                .map(|n| {
                    let c = prep.node_client.clone();
                    let rid = prep.room_id.clone();
                    let sig = wire_signal_json.clone();
                    let id_copy =
                        rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                    async move {
                        let res = tokio::time::timeout(
                            Duration::from_millis(1800),
                            c.post_call_signal(&n, &id_copy, &rid, &prep.target, &sig),
                        )
                        .await;
                        if res.is_err() {
                            c.note_timeout_for_node(&n);
                        }
                        res
                    }
                })
                .collect();
            let mut delivered_any = false;
            let mut last_err = None;
            while let Some(res) = in_flight.next().await {
                match res {
                    Ok(Ok(())) => {
                        delivered_any = true;
                        // Return immediately once the first healthy node accepts the signal;
                        // drain secondary replicas in background so dead nodes NEVER stall calls!
                        if !in_flight.is_empty() {
                            tokio::spawn(async move {
                                while in_flight.next().await.is_some() {}
                            });
                        }
                        break;
                    }
                    Ok(Err(e)) => last_err = Some(e),
                    Err(_) => {}
                }
            }
            if !delivered_any {
                return Err(last_err.unwrap_or_else(|| {
                    DaemonError::Network("failed to deliver call signal".into())
                }));
            }
            Ok(vec![DaemonEvent::CommandOk {
                command: "send_call_signal".into(),
            }])
        }
        ClientCommand::PollCallSignals { room_id, node } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_poll_call_signals(room_id.clone(), node)?
            };
            let active_nodes: Vec<_> = prep
                .nodes
                .iter()
                .filter(|n| !prep.node_client.is_in_backoff(n))
                .cloned()
                .collect();
            let target_nodes = if active_nodes.is_empty() {
                prep.nodes.clone()
            } else {
                active_nodes
            };
            let futs = target_nodes.into_iter().map(|n| {
                let c = prep.node_client.clone();
                let rid = prep.room_id.clone();
                let id_copy = rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1800),
                        c.poll_call_signals(&n, &id_copy, rid.as_deref()),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&n);
                    }
                    res
                }
            });
            let mut signals = Vec::new();
            let mut seen = HashSet::new();
            for res in futures_util::future::join_all(futs).await {
                if let Ok(Ok(list)) = res {
                    for pkt in list {
                        let Some(opened) = prep.open_packet(pkt) else {
                            continue;
                        };
                        let dedup_key = (
                            opened.sender,
                            opened.room_id.clone(),
                            opened.signal_json.clone(),
                        );
                        if seen.insert(dedup_key) {
                            signals.push(opened);
                        }
                    }
                }
            }
            Ok(vec![DaemonEvent::CallSignals { room_id, signals }])
        }
        ClientCommand::GetVoiceIceServers { room_id, node } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_poll_call_signals(room_id, node)?
            };
            let active_nodes: Vec<_> = prep
                .nodes
                .iter()
                .filter(|n| !prep.node_client.is_in_backoff(n))
                .cloned()
                .collect();
            let target_nodes = if active_nodes.is_empty() {
                prep.nodes.clone()
            } else {
                active_nodes
            };
            let futs = target_nodes.into_iter().map(|n| {
                let c = prep.node_client.clone();
                let rid = prep.room_id.clone();
                let id_copy =
                    rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1800),
                        c.get_voice_ice_servers(&n, &id_copy, rid.as_deref(), None),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&n);
                    }
                    res
                }
            });
            let mut servers = Vec::new();
            let mut seen = HashSet::new();
            for res in futures_util::future::join_all(futs).await {
                if let Ok(Ok(list)) = res {
                    for entry in list {
                        let key = entry.urls.join(",");
                        if !key.is_empty() && seen.insert(key) {
                            servers.push(entry);
                        }
                    }
                }
            }
            Ok(vec![DaemonEvent::VoiceIceServers { servers }])
        }
        ClientCommand::SyncRoomVoiceStates { room_id, node } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_sync_room_voice_states(room_id.clone(), node)?
            };
            let active_nodes: Vec<_> = prep
                .nodes
                .iter()
                .filter(|n| !prep.node_client.is_in_backoff(n))
                .cloned()
                .collect();
            let target_nodes = if active_nodes.is_empty() {
                prep.nodes.clone()
            } else {
                active_nodes
            };
            let futs = target_nodes.into_iter().map(|n| {
                let c = prep.node_client.clone();
                let rid = prep.room_id.clone();
                let id_copy = rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_millis(1800),
                        c.get_room_voice_states(&n, &id_copy, &rid),
                    )
                    .await;
                    if res.is_err() {
                        c.note_timeout_for_node(&n);
                    }
                    res
                }
            });
            let mut by_user: HashMap<rune_proto::RuneId, rune_proto::VoiceState> = HashMap::new();
            for res in futures_util::future::join_all(futs).await {
                if let Ok(Ok(list)) = res {
                    for st in list {
                        if rune_core::voice::verify_voice_state(&st).is_ok() {
                            by_user
                                .entry(st.rune_id)
                                .and_modify(|cur| {
                                    if st.session_seq >= cur.session_seq {
                                        *cur = st.clone();
                                    }
                                })
                                .or_insert(st);
                        }
                    }
                }
            }
            let states: Vec<rune_proto::VoiceState> = by_user.into_values().collect();
            let committed = engine
                .lock()
                .await
                .commit_verified_voice_states(prep.session_epoch, &states);
            if !committed {
                return Err(DaemonError::ProfileLocked);
            }
            Ok(vec![DaemonEvent::RoomVoiceStates { room_id, states }])
        }
        ClientCommand::SyncGuildVoiceStates { guild_id } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_sync_guild_voice_states(guild_id)?
            };
            let id_copy = rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
            let raw = match tokio::time::timeout(
                Duration::from_secs(3),
                prep.node_client
                    .get_guild_voice_states(&prep.node, &id_copy, &prep.guild_id),
            )
            .await
            {
                Ok(Ok(list)) => list,
                _ => Vec::new(),
            };
            let states: Vec<rune_proto::VoiceState> = raw
                .into_iter()
                .filter(|st| rune_core::voice::verify_voice_state(st).is_ok())
                .collect();
            let committed = engine
                .lock()
                .await
                .commit_verified_voice_states(prep.session_epoch, &states);
            if !committed {
                return Err(DaemonError::ProfileLocked);
            }
            Ok(vec![DaemonEvent::GuildVoiceStates { guild_id, states }])
        }
        ClientCommand::ListPlugins => {
            let plugins_mgr = {
                let eng = engine.lock().await;
                eng.plugins()
            };
            let plugins = plugins_mgr.list_plugins().await;
            Ok(vec![DaemonEvent::PluginsList { plugins }])
        }
        ClientCommand::InstallPlugin { plugin_id } => {
            let plugins_mgr = {
                let eng = engine.lock().await;
                eng.plugins()
            };
            let plugin = plugins_mgr.install_plugin(&plugin_id).await?;
            Ok(vec![DaemonEvent::PluginUpdated { plugin }])
        }
        ClientCommand::UpdatePlugin { plugin_id } => {
            let plugins_mgr = {
                let eng = engine.lock().await;
                eng.plugins()
            };
            let plugin = plugins_mgr.update_plugin(&plugin_id).await?;
            Ok(vec![DaemonEvent::PluginUpdated { plugin }])
        }
        ClientCommand::RemovePlugin { plugin_id } => {
            let plugins_mgr = {
                let eng = engine.lock().await;
                eng.plugins()
            };
            let plugin = plugins_mgr.remove_plugin(&plugin_id).await?;
            Ok(vec![DaemonEvent::PluginUpdated { plugin }])
        }
        ClientCommand::ResolveAudioUrl { url } => {
            let plugins_mgr = {
                let eng = engine.lock().await;
                eng.plugins()
            };
            let track = plugins_mgr.resolve_audio_url(&url).await?;
            Ok(vec![DaemonEvent::AudioTrackResolved { track }])
        }
        ClientCommand::ExportProfileBackup { backup_password } => {
            let (display_name, graph, session_epoch, session_epoch_handle) = {
                let eng = engine.lock().await;
                let s = eng
                    .profiles()
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (
                    s.display_name.clone(),
                    s.social_graph.clone(),
                    eng.profiles().session_epoch(),
                    eng.profiles().session_epoch_handle(),
                )
            };
            let pw = Zeroizing::new(backup_password);
            let (filename, bytes_b64) = tokio::task::spawn_blocking(move || {
                let backup =
                    export_profile_backup(&graph, None, &pw, KdfParams::production())?;
                let raw = serde_json::to_vec_pretty(&backup)
                    .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
                let safe_name: String = display_name
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let filename = format!(
                    "{}.rune-profile",
                    if safe_name.is_empty() {
                        "rune"
                    } else {
                        &safe_name
                    }
                );
                let bytes_b64 = base64::engine::general_purpose::STANDARD.encode(raw);
                Ok::<(String, String), DaemonError>((filename, bytes_b64))
            })
            .await
            .map_err(|e| DaemonError::InvalidState(format!("backup export task failed: {e}")))??;
            if session_epoch_handle.load(std::sync::atomic::Ordering::Acquire) != session_epoch {
                return Err(DaemonError::ProfileLocked);
            }
            Ok(vec![DaemonEvent::ProfileBackupExported {
                filename,
                bytes_b64,
            }])
        }
        ClientCommand::UploadFileBlob {
            node,
            guild_id,
            filename,
            mime_type,
            data_b64,
            p2p_only,
        } => {
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_upload_file_blob(node, guild_id, p2p_only)?
            };
            let target_node = if prep.p2p_only {
                None
            } else {
                Some(prep.target_node.clone().ok_or_else(|| {
                    DaemonError::Network("no storage node connected for file upload".into())
                })?)
            };
            // Decode base64 off the Tokio async worker pool and without holding `Mutex<DaemonEngine>`.
            let raw = tokio::task::spawn_blocking(move || {
                base64::engine::general_purpose::STANDARD
                    .decode(data_b64.trim())
                    .map_err(|e| DaemonError::InvalidState(format!("invalid base64 file data: {e}")))
            })
            .await
            .map_err(|e| DaemonError::InvalidState(format!("base64 decode task failed: {e}")))??;
            let size_bytes = raw.len() as u64;

            let (max_allowed, locations) = if prep.p2p_only {
                (u64::MAX, vec![rune_proto::BlobLocation::Peer(prep.my_device_id)])
            } else {
                let target = target_node.ok_or_else(|| {
                    DaemonError::Network("no storage node connected for file upload".into())
                })?;
                let info = prep.node_client.get_info(&target).await?;
                (
                    info.max_stored_blob_bytes,
                    vec![rune_proto::BlobLocation::StorageNode(target)],
                )
            };

            let locations_for_enc = locations.clone();
            let (ext_ref, enc_blob) = tokio::task::spawn_blocking(move || {
                let (content_payload, blob_opt) = rune_core::blob::prepare_content_payload(
                    &raw,
                    0, // Force ExternalRef for explicit file blob upload
                    max_allowed,
                    rune_core::blob::ExternalContentMeta {
                        mime_type,
                        filename: Some(filename),
                        blurhash: None,
                        thumbnail: None,
                        locations: locations_for_enc,
                    },
                )?;
                let rune_proto::ContentPayload::ExternalRef(ext_ref) = content_payload else {
                    return Err(DaemonError::InvalidState("file expected ExternalRef".into()));
                };
                let enc_blob = blob_opt
                    .ok_or_else(|| DaemonError::InvalidState("missing blob".into()))?;
                Ok::<(rune_proto::ExternalBlobRef, rune_core::blob::EncryptedBlobData), DaemonError>((
                    *ext_ref, enc_blob,
                ))
            })
            .await
            .map_err(|e| DaemonError::InvalidState(format!("blob encrypt task failed: {e}")))??;

            if prep
                .session_epoch_handle
                .load(std::sync::atomic::Ordering::Acquire)
                != prep.session_epoch
            {
                return Err(DaemonError::ProfileLocked);
            }

            match &locations[0] {
                rune_proto::BlobLocation::StorageNode(n) => {
                    let effective_guild = prep.guild_id.unwrap_or(GuildId(prep.my_id.0));
                    let identity =
                        rune_core::keys::IdentityKeyPair::from_secret_bytes(prep.identity_secret);
                    let up_res = prep
                        .node_client
                        .upload_blob(
                            n,
                            &identity,
                            &effective_guild,
                            &enc_blob.blob_id,
                            enc_blob.ciphertext,
                            None,
                        )
                        .await;
                    if let Err(DaemonError::RemoteAccountDeleted(Some(ts))) = up_res {
                        engine
                            .lock()
                            .await
                            .apply_remote_account_tombstone_if_epoch(prep.session_epoch, ts)
                            .await?;
                    } else {
                        up_res?;
                    }
                }
                rune_proto::BlobLocation::Peer(_) => {
                    let p2p = prep.p2p.as_ref().ok_or_else(|| {
                        DaemonError::InvalidState("P2P endpoint not running".into())
                    })?;
                    p2p.host_p2p_blob(enc_blob.blob_id, enc_blob.ciphertext)
                        .await;
                }
            }

            if prep
                .session_epoch_handle
                .load(std::sync::atomic::Ordering::Acquire)
                != prep.session_epoch
            {
                return Err(DaemonError::ProfileLocked);
            }

            let blob_ref_json = serde_json::to_string(&ext_ref)
                .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
            Ok(vec![DaemonEvent::FileBlobUploaded {
                blob_ref_json,
                size_bytes,
            }])
        }
        ClientCommand::DownloadFileBlob {
            blob_ref_json,
            peer_owner,
        } => {
            let ext_ref: rune_proto::ExternalBlobRef = serde_json::from_str(&blob_ref_json)
                .map_err(|e| DaemonError::InvalidState(format!("invalid ExternalBlobRef: {e}")))?;
            let prep = {
                let eng = engine.lock().await;
                eng.prepare_download_file_blob(peer_owner.as_ref())
            };

            let mut ciphertext_opt: Option<Vec<u8>> = None;
            for loc in ext_ref.locations.iter().take(8) {
                match loc {
                    rune_proto::BlobLocation::StorageNode(node) => {
                        let is_trusted_node = prep.trusted_nodes.iter().any(|known| {
                            known.node_id == node.node_id
                                && known.api_url.is_some()
                                && known.api_url.as_deref() == node.api_url.as_deref()
                        });
                        let auth_identity = if is_trusted_node {
                            prep.identity_secret
                                .map(rune_core::keys::IdentityKeyPair::from_secret_bytes)
                        } else {
                            None
                        };
                        let res = prep
                            .node_client
                            .download_blob(node, auth_identity.as_ref(), &ext_ref.blob_id, None)
                            .await;
                        match res {
                            Ok(ct) => {
                                ciphertext_opt = Some(ct);
                                break;
                            }
                            Err(DaemonError::RemoteAccountDeleted(Some(ts))) => {
                                engine
                                    .lock()
                                    .await
                                    .apply_remote_account_tombstone_if_epoch(
                                        prep.session_epoch,
                                        ts,
                                    )
                                    .await?;
                            }
                            Err(_) => {}
                        }
                    }
                    rune_proto::BlobLocation::Peer(_) => {
                        if !prep.hide_ip_relay_only
                            && let (Some(p2p), Some(addr)) =
                                (prep.p2p.as_ref(), prep.peer_addr.clone())
                            && let Ok(crate::p2p::PeerWireResponse::BlobData(ct)) = p2p
                                .send_request(
                                    addr,
                                    &crate::p2p::PeerWireRequest::FetchP2pBlob {
                                        blob_id: ext_ref.blob_id,
                                    },
                                )
                                .await
                        {
                            ciphertext_opt = Some(ct);
                            break;
                        }
                    }
                }
            }

            let ct = ciphertext_opt.ok_or_else(|| {
                DaemonError::Network("failed to fetch blob from any location".into())
            })?;

            if prep.identity_secret.is_some()
                && prep
                    .session_epoch_handle
                    .load(std::sync::atomic::Ordering::Acquire)
                    != prep.session_epoch
            {
                return Err(DaemonError::ProfileLocked);
            }

            let blob_id = ext_ref.blob_id;
            let file_key = ext_ref.file_key;
            let nonce = ext_ref.nonce;
            let data_b64 = tokio::task::spawn_blocking(move || {
                let bytes = rune_core::blob::decrypt_blob(&blob_id, &file_key, &nonce, &ct)?;
                Ok::<String, DaemonError>(base64::engine::general_purpose::STANDARD.encode(bytes))
            })
            .await
            .map_err(|e| DaemonError::InvalidState(format!("blob decrypt task failed: {e}")))??;

            if prep.identity_secret.is_some()
                && prep
                    .session_epoch_handle
                    .load(std::sync::atomic::Ordering::Acquire)
                    != prep.session_epoch
            {
                return Err(DaemonError::ProfileLocked);
            }

            Ok(vec![DaemonEvent::FileBlobDownloaded {
                filename: ext_ref.filename,
                mime_type: ext_ref.mime_type,
                data_b64,
            }])
        }
        other => {
            dispatch_locked_command(engine, update_ctx_cache, other, include_broadcast).await
        }
    }
}

async fn dispatch_locked_command(
    engine: &Arc<Mutex<DaemonEngine>>,
    update_ctx_cache: Option<&Arc<tokio::sync::RwLock<Option<crate::updater::UpdateExecutionContext>>>>,
    cmd: ClientCommand,
    include_broadcast: bool,
) -> Result<Vec<DaemonEvent>, DaemonError> {
    let mut eng = engine.lock().await;
    match cmd {
        ClientCommand::Handshake { ipc_version, .. } => Ok(vec![DaemonEvent::HandshakeAck {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            ipc_version: IPC_PROTOCOL_VERSION,
            compatible: ipc_version == IPC_PROTOCOL_VERSION,
        }]),
        ClientCommand::ListLocalProfiles => {
            let profiles = eng.list_visible_profiles().await?;
            Ok(vec![DaemonEvent::LocalProfiles { profiles }])
        }
        ClientCommand::CreateAccount {
            display_name,
            local_password,
            hidden,
            word_count,
        } => {
            if display_name.trim().is_empty() || local_password.is_empty() {
                return Err(DaemonError::InvalidState(
                    "display_name and local_password must not be empty".into(),
                ));
            }
            let words = match word_count {
                12 => SeedWordCount::Words12,
                24 => SeedWordCount::Words24,
                _ => {
                    return Err(DaemonError::InvalidState(
                        "word_count must be 12 or 24".into(),
                    ));
                }
            };
            let created = eng
                .create_account(
                    display_name,
                    &local_password,
                    hidden,
                    words,
                    crate::engine::default_device_label(),
                )
                .await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            if include_broadcast {
                Ok(vec![DaemonEvent::AccountCreated {
                    profile_id: created.profile_id,
                    rune_id: created.rune_id,
                    mnemonic: created.mnemonic,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::RecoverFromSeed {
            mnemonic,
            display_name,
            local_password,
            hidden,
            vault_node,
            vault_address,
        } => {
            let auto_probe_community = vault_node.is_none();
            let (profile_id, rune_id, resolved_name) = eng
                .recover_from_seed_full(
                    &mnemonic,
                    display_name,
                    &local_password,
                    hidden,
                    crate::engine::default_device_label().to_string(),
                    vault_node,
                    vault_address,
                    auto_probe_community,
                )
                .await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            Ok(vec![DaemonEvent::ProfileUnlocked {
                profile_id,
                rune_id,
                display_name: resolved_name,
            }])
        }
        ClientCommand::ImportProfileBackup {
            bytes_b64,
            backup_password,
            local_password,
            hidden,
        } => {
            let (profile_id, rune_id, resolved_name) = eng
                .import_profile_backup_b64(
                    &bytes_b64,
                    &backup_password,
                    &local_password,
                    hidden,
                    crate::engine::default_device_label(),
                )
                .await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            Ok(vec![DaemonEvent::ProfileUnlocked {
                profile_id,
                rune_id,
                display_name: resolved_name,
            }])
        }
        ClientCommand::DeleteLocalProfile { profile_id } => {
            let deleted = eng.delete_local_profile(profile_id).await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            if deleted {
                Ok(vec![DaemonEvent::LocalProfileDeleted { profile_id }])
            } else {
                Err(DaemonError::ProfileNotFound)
            }
        }
        ClientCommand::UnlockProfile {
            profile_id,
            password,
        } => {
            let res = eng.unlock_profile(profile_id, &password).await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            match res {
                ProfileUnlockResult::Unlocked {
                    profile_id,
                    rune_id,
                    display_name,
                } => {
                    if include_broadcast {
                        Ok(vec![DaemonEvent::ProfileUnlocked {
                            profile_id,
                            rune_id,
                            display_name,
                        }])
                    } else {
                        Ok(vec![])
                    }
                }
                ProfileUnlockResult::DuressWiped { .. } => {
                    if include_broadcast {
                        Ok(vec![DaemonEvent::AccountWiped {
                            reason: "profile reset".into(),
                        }])
                    } else {
                        Ok(vec![])
                    }
                }
                ProfileUnlockResult::MaxAttemptsWiped { .. } => {
                    if include_broadcast {
                        Ok(vec![DaemonEvent::AccountWiped {
                            reason: "max wrong password attempts".into(),
                        }])
                    } else {
                        Ok(vec![])
                    }
                }
                ProfileUnlockResult::InvalidPassword { .. } => Err(DaemonError::InvalidPassword),
            }
        }
        ClientCommand::LockProfile => {
            eng.lock_profile().await;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            if include_broadcast {
                Ok(vec![DaemonEvent::ProfileLocked])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::ChangeLocalPassword {
            old_password,
            new_password,
        } => {
            eng.profiles_mut()
                .change_local_password(&old_password, &new_password)
                .await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "change_local_password".into(),
            }])
        }
        ClientCommand::UpdateWipePolicy { policy } => {
            eng.profiles_mut().update_wipe_policy(policy).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "update_wipe_policy".into(),
            }])
        }
        ClientCommand::DeleteAccount {
            delete_everywhere,
            delete_guild_messages,
            confirm_password,
        } => {
            if delete_everywhere {
                let nodes = {
                    let s = eng
                        .profiles()
                        .active_session()
                        .ok_or(DaemonError::ProfileLocked)?;
                    let mut all = Vec::new();
                    let mut push_unique = |ep: rune_proto::NodeEndpoint| {
                        if !all.iter().any(|n: &rune_proto::NodeEndpoint| n.node_id == ep.node_id) {
                            all.push(ep);
                        }
                    };
                    for n in &s.social_graph.known_nodes {
                        push_unique(n.clone());
                    }
                    for n in &s.social_graph.vault_config.manual_nodes {
                        push_unique(n.clone());
                    }
                    for g in s.social_graph.guilds.values() {
                        push_unique(g.primary_node.clone());
                        for b in &g.backup_nodes {
                            push_unique(b.clone());
                        }
                    }
                    for f in s.social_graph.friends.values() {
                        for h in &f.routing_hints {
                            push_unique(h.clone());
                        }
                    }
                    all
                };
                eng.delete_account_everywhere_with_options(
                    &confirm_password,
                    &nodes,
                    delete_guild_messages,
                )
                .await?;
            } else {
                eng.delete_from_this_device(&confirm_password).await?;
            }
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            if include_broadcast {
                Ok(vec![DaemonEvent::AccountWiped {
                    reason: if delete_everywhere {
                        "account deleted globally".into()
                    } else {
                        "account deleted from this device".into()
                    },
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::GenerateContactRune { routing_hints } => {
            let link = eng.generate_contact_rune(routing_hints)?;
            Ok(vec![DaemonEvent::ContactRuneGenerated { link }])
        }
        ClientCommand::ImportRuneLink { link } => match RuneLink::decode(&link)? {
            RuneLink::User(_) => {
                eng.add_friend_from_rune(&link, None).await?;
                Ok(vec![DaemonEvent::CommandOk {
                    command: "import_user_rune".into(),
                }])
            }
            RuneLink::Node(n) => {
                let ep = n.endpoint;
                eng.add_known_node(ep.clone()).await?;
                let client = eng.node_client();
                let info_ev = probe_node_event(&client, &ep).await;
                Ok(vec![
                    info_ev,
                    DaemonEvent::CommandOk {
                        command: "import_node_rune".into(),
                    },
                ])
            }
            RuneLink::Guild(g) => {
                let cfg = eng
                    .join_public_guild_external_commit(&g.guild_id, g.primary_node)
                    .await?;
                let default_channel_id = *cfg.channels.keys().next().ok_or_else(|| {
                    DaemonError::InvalidState("guild has no channels".into())
                })?;
                Ok(vec![DaemonEvent::GuildJoined {
                    guild_id: cfg.guild_id,
                    default_channel_id,
                }])
            }
            RuneLink::Device(_) => Err(DaemonError::InvalidState(
                "device pairing rune requires pairing workflow".into(),
            )),
        },
        ClientCommand::CreateDmChat {
            peer,
            chat_level,
            title,
            primary_node,
        } => {
            let rec = eng
                .create_dm_chat_with_node(&peer, chat_level, title, primary_node)
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::DmChatCreated {
                    chat_id: rec.chat_id,
                    peer,
                    chat_level,
                    title: rec.title,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::DowngradeDmChat {
            chat_id,
            peer,
            new_level,
        } => {
            eng.downgrade_dm_chat(chat_id, &peer, new_level).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::ChatPrivacyChanged {
                    chat_id: Some(chat_id),
                    peer,
                    new_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::DeleteDmChat { peer, chat_id } => {
            eng.delete_dm_chat(&peer, chat_id).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::DmChatDeleted { peer, chat_id }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::LeaveGuild { guild_id } => {
            eng.leave_guild(&guild_id).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GuildLeft { guild_id }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::CreateGroup {
            name,
            members,
            chat_level,
            primary_node,
        } => {
            let cfg = eng
                .create_group(name, members, chat_level, primary_node)
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupCreated {
                    group_id: cfg.group_id,
                    name: cfg.name,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::UpdateGroupMeta { group_id, name } => {
            let cfg = eng.update_group_meta(&group_id, name).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupUpdated {
                    group_id,
                    version: cfg.version,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::SetGroupMemberPerms {
            group_id,
            member,
            permissions,
        } => {
            let cfg = eng
                .set_group_member_perms(&group_id, &member, permissions)
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupUpdated {
                    group_id,
                    version: cfg.version,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::InviteGroupMember { group_id, member } => {
            let cfg = eng.invite_group_member(&group_id, &member).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupUpdated {
                    group_id,
                    version: cfg.version,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::KickGroupMember { group_id, member } => {
            let cfg = eng.kick_group_member(&group_id, &member).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupUpdated {
                    group_id,
                    version: cfg.version,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::LeaveGroup { group_id } => {
            eng.leave_group(&group_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "leave_group".into(),
            }])
        }
        ClientCommand::DowngradeGroupPrivacy {
            group_id,
            new_level,
        } => {
            let cfg = eng.downgrade_group_privacy(&group_id, new_level).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::GroupUpdated {
                    group_id,
                    version: cfg.version,
                    chat_level: cfg.chat_level,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::SendGroupMessage {
            group_id,
            body,
            ttl_secs,
        } => {
            let msg_id = eng
                .send_group_message(&group_id, body.clone(), ttl_secs)
                .await?;
            let (sender, privacy_level) = {
                let s = eng
                    .profiles()
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                let lvl = s
                    .social_graph
                    .groups
                    .get(&group_id)
                    .map(|g| g.chat_level)
                    .unwrap_or(PrivacyLevel::Common);
                (s.identity.rune_id(), lvl)
            };
            let now = unix_now();
            Ok(vec![DaemonEvent::MessageReceived {
                scope_id: format!("group:{}", group_id.0),
                channel_id: DEFAULT_DM_CHANNEL_ID,
                msg_id,
                sender,
                privacy_level,
                body,
                created_at: now,
                expires_at: ttl_secs.map(|s| now.saturating_add(s as i64)),
                receipt_status: None,
            }])
        }
        ClientCommand::RegisterPeerAddr {
            peer,
            endpoint_addr_json,
        } => {
            let addr: EndpointAddr = serde_json::from_str(&endpoint_addr_json)
                .map_err(|e| DaemonError::InvalidState(format!("invalid EndpointAddr JSON: {e}")))?;
            eng.register_peer_addr(peer, addr);
            Ok(vec![DaemonEvent::CommandOk {
                command: "register_peer_addr".into(),
            }])
        }
        ClientCommand::PublishKeyPackage { node } => {
            eng.publish_my_key_package(&node).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "publish_key_package".into(),
            }])
        }
        ClientCommand::CreateGuild {
            name,
            primary_node,
            backup_nodes,
            auto_failover,
            join_policy,
            history_visibility,
        } => {
            let (cfg, default_channel_id) = eng
                .create_guild_with_options(
                    name,
                    primary_node,
                    backup_nodes,
                    auto_failover,
                    join_policy,
                    history_visibility,
                )
                .await?;
            Ok(vec![DaemonEvent::GuildCreated {
                guild_id: cfg.guild_id,
                default_channel_id,
            }])
        }
        ClientCommand::MigrateGuildNode {
            guild_id,
            new_primary_node,
        } => {
            let _ = eng.migrate_guild_node(&guild_id, new_primary_node).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "migrate_guild_node".into(),
            }])
        }
        ClientCommand::SubmitKnock {
            guild_id,
            primary_node,
            intro_text,
        } => {
            let _ = eng.submit_knock(guild_id, primary_node, intro_text).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "submit_knock".into(),
            }])
        }
        ClientCommand::ApproveKnock {
            guild_id,
            applicant,
            role_id,
        } => {
            let _ = eng.approve_knock(&guild_id, &applicant, role_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "approve_knock".into(),
            }])
        }
        ClientCommand::RejectKnock {
            guild_id,
            applicant,
        } => {
            eng.reject_knock(&guild_id, &applicant).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "reject_knock".into(),
            }])
        }
        ClientCommand::ExploreGuilds { query, tag } => {
            let guilds = eng.explore_guilds(query.as_deref(), tag.as_deref()).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::ExploreResults { guilds }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::UpdateProfile {
            display_name,
            bio,
            publish_to_nodes,
        } => {
            let card = eng
                .update_profile(display_name, bio, publish_to_nodes)
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::ProfileUpdated { card }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::BlockUser { user } => {
            eng.block_user(user).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "block_user".into(),
            }])
        }
        ClientCommand::UnblockUser { user } => {
            eng.unblock_user(&user).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "unblock_user".into(),
            }])
        }
        ClientCommand::RemoveFriend { peer } => {
            eng.remove_friend(&peer).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "remove_friend".into(),
            }])
        }
        ClientCommand::PinItem { item, pinned } => {
            eng.pin_item(item, pinned).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "pin_item".into(),
            }])
        }
        ClientCommand::ReorderItem { item, sort_order } => {
            eng.reorder_item(item, sort_order).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "reorder_item".into(),
            }])
        }
        ClientCommand::RenameLocal { item, alias } => {
            eng.rename_local(item, alias).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "rename_local".into(),
            }])
        }
        ClientCommand::UpdatePrivacySettings { settings } => {
            eng.update_privacy_settings(settings).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "update_privacy_settings".into(),
            }])
        }
        ClientCommand::SetPeerVolume {
            peer,
            volume_percent,
        } => {
            eng.set_peer_volume(peer, volume_percent).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "set_peer_volume".into(),
            }])
        }
        ClientCommand::SearchMessages {
            query,
            include_secret,
            limit,
        } => {
            let hits = eng
                .search_messages(&query, include_secret, if limit == 0 { 50 } else { limit })
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::SearchResults { hits }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::MarkRead {
            scope_id,
            peer,
            msg_id,
        } => {
            eng.mark_message_read(scope_id, peer, msg_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "mark_read".into(),
            }])
        }
        ClientCommand::ForwardMessage {
            source_scope_id,
            source_channel_id,
            source_msg_id,
            target_peer,
            target_chat_id,
            target_guild_id,
            target_channel_id,
            target_group_id,
            hide_original_sender,
            forwarded_sender_name,
            forwarded_original_time,
        } => {
            let (msg_id, forwarded_from) = eng
                .forward_message_with_options(
                    &source_scope_id,
                    Some(source_channel_id),
                    source_msg_id,
                    target_peer,
                    target_chat_id,
                    target_guild_id,
                    target_channel_id,
                    target_group_id,
                    hide_original_sender,
                    forwarded_sender_name,
                    forwarded_original_time,
                )
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::MessageForwarded {
                    msg_id,
                    forwarded_from,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::JoinVoice {
            room_id,
            muted,
            deafened,
        } => {
            let (state, transferred) = eng.join_voice(room_id, muted, deafened).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::VoiceStateUpdated {
                    state,
                    transferred_from_other_device: transferred,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::UpdateVoiceState {
            room_id,
            muted,
            deafened,
            screen_sharing,
        } => {
            let (state, transferred) = eng
                .update_voice_state(room_id, muted, deafened, screen_sharing)
                .await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::VoiceStateUpdated {
                    state,
                    transferred_from_other_device: transferred,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::LeaveVoice { room_id } => {
            let state = eng.leave_voice(room_id).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::VoiceStateUpdated {
                    state,
                    transferred_from_other_device: false,
                }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::InviteMember {
            guild_id,
            member,
            role_id,
        } => {
            let _ = eng.invite_member_to_guild(&guild_id, &member, role_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "invite_member".into(),
            }])
        }
        ClientCommand::JoinGuildWelcome {
            guild_id,
            primary_node,
            welcome_bytes,
        } => {
            let cfg = eng
                .join_guild_from_welcome(&guild_id, primary_node, &welcome_bytes)
                .await?;
            let default_channel_id = *cfg
                .channels
                .keys()
                .next()
                .ok_or_else(|| DaemonError::InvalidState("guild has no channels".into()))?;
            Ok(vec![DaemonEvent::GuildJoined {
                guild_id: cfg.guild_id,
                default_channel_id,
            }])
        }
        ClientCommand::JoinPublicGuild {
            guild_id,
            primary_node,
        } => {
            let cfg = eng
                .join_public_guild_external_commit(&guild_id, primary_node)
                .await?;
            let default_channel_id = *cfg
                .channels
                .keys()
                .next()
                .ok_or_else(|| DaemonError::InvalidState("guild has no channels".into()))?;
            Ok(vec![DaemonEvent::GuildJoined {
                guild_id: cfg.guild_id,
                default_channel_id,
            }])
        }
        ClientCommand::SyncGuild {
            guild_id,
            after_seq,
        } => {
            let _ = eng.sync_guild(&guild_id, after_seq).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "sync_guild".into(),
            }])
        }
        ClientCommand::SyncMailbox { node, after_seq } => {
            let (dms, welcomes) = eng
                .sync_mailbox(&node, after_seq, DEFAULT_DM_CHANNEL_ID)
                .await?;
            let mut out = Vec::new();
            for dm in dms {
                out.push(DaemonEvent::MessageReceived {
                    scope_id: dm.scope_id,
                    channel_id: dm.channel_id,
                    msg_id: dm.msg_id,
                    sender: dm.sender_pubkey,
                    privacy_level: dm.privacy_level,
                    body: dm.body,
                    created_at: dm.created_at,
                    expires_at: dm.expires_at,
                    receipt_status: None,
                });
            }
            for w in welcomes {
                out.push(DaemonEvent::GuildWelcomeReceived {
                    sender: w.sender,
                    guild_id: w.guild_id,
                    primary_node: w.primary_node,
                    welcome_bytes: w.welcome_bytes,
                });
            }
            out.push(DaemonEvent::CommandOk {
                command: "sync_mailbox".into(),
            });
            Ok(out)
        }
        ClientCommand::SyncVault => {
            let _ = eng.sync_vault_according_to_config().await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "sync_vault".into(),
            }])
        }
        ClientCommand::DrainP2pInbox => {
            let msgs = eng
                .process_incoming_p2p_events(DEFAULT_DM_CHANNEL_ID)
                .await?;
            if include_broadcast {
                Ok(msgs
                    .into_iter()
                    .map(|m| DaemonEvent::MessageReceived {
                        scope_id: m.scope_id,
                        channel_id: m.channel_id,
                        msg_id: m.msg_id,
                        sender: m.sender_pubkey,
                        privacy_level: m.privacy_level,
                        body: m.body,
                        created_at: m.created_at,
                        expires_at: m.expires_at,
                        receipt_status: None,
                    })
                    .collect())
            } else {
                Ok(vec![DaemonEvent::CommandOk {
                    command: "drain_p2p_inbox".into(),
                }])
            }
        }
        ClientCommand::DrainP2pOutbox { peer } => {
            let _ = eng.drain_p2p_outbox(&peer).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "drain_p2p_outbox".into(),
            }])
        }
        ClientCommand::CreateChannel {
            guild_id,
            name,
            kind,
        } => {
            let _ = eng.create_channel(&guild_id, name, kind).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "create_channel".into(),
            }])
        }
        ClientCommand::DeleteChannel {
            guild_id,
            channel_id,
        } => {
            eng.delete_channel(&guild_id, channel_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "delete_channel".into(),
            }])
        }
        ClientCommand::UpdateGuildConfig {
            guild_id,
            name,
            description,
            join_policy,
            history_visibility,
            auto_failover,
            roles,
            default_role_permissions,
            channel_allowed_roles,
            rename_channel,
        } => {
            let saved = eng
                .update_guild_config(
                    &guild_id,
                    name,
                    description,
                    join_policy,
                    history_visibility,
                    auto_failover,
                    roles,
                    default_role_permissions,
                    channel_allowed_roles,
                    rename_channel,
                )
                .await?;
            if include_broadcast {
                Ok(vec![
                    DaemonEvent::GuildConfigUpdated {
                        guild_id,
                        version: saved.version,
                    },
                    DaemonEvent::CommandOk {
                        command: "update_guild_config".into(),
                    },
                ])
            } else {
                Ok(vec![DaemonEvent::CommandOk {
                    command: "update_guild_config".into(),
                }])
            }
        }
        ClientCommand::BanMember { guild_id, member } => {
            eng.ban_member_from_guild(&guild_id, &member).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "ban_member".into(),
            }])
        }
        ClientCommand::AssignRole {
            guild_id,
            member,
            role_id,
        } => {
            eng.assign_role(&guild_id, &member, role_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "assign_role".into(),
            }])
        }
        ClientCommand::SetMemberRoles {
            guild_id,
            member,
            role_ids,
        } => {
            eng.set_member_roles(&guild_id, &member, role_ids).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "set_member_roles".into(),
            }])
        }
        ClientCommand::SendWhisper {
            scope_id,
            channel_id,
            recipients,
            body,
            ttl_secs,
        } => {
            let msg_id = eng
                .send_whisper(scope_id.clone(), channel_id, recipients, body.clone(), ttl_secs)
                .await?;
            let sender = eng
                .profiles()
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            let now = unix_now();
            Ok(vec![DaemonEvent::MessageReceived {
                scope_id,
                channel_id,
                msg_id,
                sender,
                privacy_level: PrivacyLevel::Common,
                body,
                created_at: now,
                expires_at: ttl_secs.map(|s| now.saturating_add(s as i64)),
                receipt_status: None,
            }])
        }
        ClientCommand::SyncGuildVoiceStates { guild_id } => {
            let states = eng.sync_guild_voice_states(&guild_id).await?;
            Ok(vec![DaemonEvent::GuildVoiceStates { guild_id, states }])
        }
        ClientCommand::SyncRoomVoiceStates { room_id, node } => {
            let states = eng.sync_room_voice_states(&room_id, node).await?;
            Ok(vec![DaemonEvent::RoomVoiceStates { room_id, states }])
        }
        ClientCommand::SendCallSignal {
            room_id,
            target,
            signal_json,
            node,
        } => {
            eng.send_call_signal(room_id, target, signal_json, node)
                .await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "send_call_signal".into(),
            }])
        }
        ClientCommand::PollCallSignals { room_id, node } => {
            let signals = eng.poll_call_signals(room_id.as_deref(), node).await?;
            Ok(vec![DaemonEvent::CallSignals { room_id, signals }])
        }
        ClientCommand::GetVoiceIceServers { room_id, node } => {
            let servers = eng
                .get_voice_ice_servers(room_id.as_deref(), node)
                .await?;
            Ok(vec![DaemonEvent::VoiceIceServers { servers }])
        }
        ClientCommand::SendGuildMessage {
            guild_id,
            channel_id,
            body,
            reply_to,
            mentions,
            voice_meta,
            link_preview,
            ttl_secs,
        } => {
            let msg_id = eng
                .send_guild_message_full(
                    &guild_id,
                    channel_id,
                    body.clone(),
                    reply_to,
                    mentions,
                    voice_meta,
                    None,
                    link_preview,
                    ttl_secs,
                )
                .await?;
            let sender = eng
                .profiles()
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            let now = unix_now();
            Ok(vec![DaemonEvent::MessageReceived {
                scope_id: format!("guild:{}", guild_id.0),
                channel_id,
                msg_id,
                sender,
                privacy_level: PrivacyLevel::Common,
                body,
                created_at: now,
                expires_at: ttl_secs.map(|s| now.saturating_add(s as i64)),
                receipt_status: None,
            }])
        }
        ClientCommand::SendDirectMessage {
            peer,
            chat_id,
            privacy_level,
            body,
            reply_to,
            voice_meta,
            link_preview,
            ttl_secs,
            ..
        } => {
            let msg_id = eng
                .send_direct_message_full(
                    &peer,
                    chat_id,
                    DEFAULT_DM_CHANNEL_ID,
                    privacy_level,
                    body.clone(),
                    reply_to,
                    voice_meta,
                    None,
                    link_preview,
                    ttl_secs,
                )
                .await?;
            let sender = eng
                .profiles()
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            let now = unix_now();
            Ok(vec![DaemonEvent::MessageReceived {
                scope_id: DaemonEngine::dm_scope_id(&peer, chat_id),
                channel_id: DEFAULT_DM_CHANNEL_ID,
                msg_id,
                sender,
                privacy_level,
                body,
                created_at: now,
                expires_at: ttl_secs.map(|s| now.saturating_add(s as i64)),
                receipt_status: None,
            }])
        }
        ClientCommand::EditMessage {
            scope_id,
            channel_id,
            target_msg_id,
            new_body,
        } => {
            let edited_at = if scope_id.starts_with("guild:") {
                let guild_id = parse_guild_scope(&scope_id)?;
                eng.edit_guild_message(&guild_id, channel_id, target_msg_id, new_body.clone())
                    .await?;
                unix_now()
            } else {
                eng.edit_direct_or_group_message(
                    &scope_id,
                    channel_id,
                    target_msg_id,
                    new_body.clone(),
                )
                .await?
            };
            Ok(vec![
                DaemonEvent::MessageEdited {
                    scope_id,
                    channel_id,
                    msg_id: target_msg_id,
                    new_body,
                    edited_at,
                },
                DaemonEvent::CommandOk {
                    command: "edit_message".into(),
                },
            ])
        }
        ClientCommand::DeleteMessage {
            scope_id,
            channel_id,
            target_msg_id,
        } => {
            let deleted_by = eng
                .profiles()
                .active_session()
                .ok_or(DaemonError::ProfileLocked)?
                .identity
                .rune_id();
            if scope_id.starts_with("guild:") {
                let guild_id = parse_guild_scope(&scope_id)?;
                eng.delete_guild_message(&guild_id, channel_id, target_msg_id)
                    .await?;
            } else {
                eng.delete_direct_or_group_message(&scope_id, channel_id, target_msg_id)
                    .await?;
            }
            Ok(vec![
                DaemonEvent::MessageDeleted {
                    scope_id,
                    channel_id,
                    msg_id: target_msg_id,
                    deleted_by,
                },
                DaemonEvent::CommandOk {
                    command: "delete_message".into(),
                },
            ])
        }
        ClientCommand::ConfigureSecretLayer { secret_password } => {
            eng.profiles_mut()
                .configure_secret_layer(&secret_password)
                .await?;
            eng.refresh_local_reader().await;
            Ok(vec![DaemonEvent::CommandOk {
                command: "configure_secret_layer".into(),
            }])
        }
        ClientCommand::UnlockSecretLayer { secret_password } => {
            eng.profiles_mut()
                .unlock_secret_layer(&secret_password)
                .await?;
            eng.refresh_local_reader().await;
            // Immediately process any deferred `Secret` P2P messages that arrived while locked!
            let _ = eng
                .process_incoming_p2p_events(DEFAULT_DM_CHANNEL_ID)
                .await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "unlock_secret_layer".into(),
            }])
        }
        ClientCommand::LockSecretLayer => {
            eng.profiles_mut().lock_secret_layer();
            eng.refresh_local_reader().await;
            let _ = eng.events_tx().send(DaemonEvent::SecretLayerLocked);
            let mut out = vec![DaemonEvent::CommandOk {
                command: "lock_secret_layer".into(),
            }];
            if include_broadcast {
                out.insert(0, DaemonEvent::SecretLayerLocked);
            }
            Ok(out)
        }
        ClientCommand::CloseSuperSecretSession {
            peer,
            burn_for_both,
        } => {
            eng.close_super_secret_session(&peer, burn_for_both).await?;
            if include_broadcast {
                Ok(vec![DaemonEvent::SuperSecretBurned { peer }])
            } else {
                Ok(vec![])
            }
        }
        ClientCommand::GetWorkspaceSnapshot => {
            let snapshot = build_workspace_snapshot(&eng).await?;
            Ok(vec![DaemonEvent::WorkspaceSnapshot(Box::new(snapshot))])
        }
        ClientCommand::ListMessages {
            scope_id,
            channel_id,
            include_secret,
            limit,
            before_ts,
        } => {
            let now = unix_now();
            let _ = eng.purge_expired_local_messages(now).await;
            let (pid, my_id) = {
                let s = eng
                    .profiles()
                    .active_session()
                    .ok_or(DaemonError::ProfileLocked)?;
                (s.profile_id, s.identity.rune_id())
            };
            let mut msgs = eng
                .profiles()
                .read_decrypted_messages(&scope_id, &channel_id)
                .await?;
            if let Some(bts) = before_ts {
                msgs.retain(|m| m.created_at < bts);
            }
            if let Some(lim) = limit {
                let take_n = (lim as usize).min(1000);
                if msgs.len() > take_n {
                    msgs.drain(0..msgs.len() - take_n);
                }
            }
            if include_secret && eng.profiles().active_session().is_some_and(|s| s.secret_key.is_some())
                && let Ok(secret_msgs) = eng
                    .profiles()
                    .read_decrypted_secret_messages(&scope_id, &channel_id)
                    .await
            {
                msgs.extend(secret_msgs);
            }
            let scope_receipts = eng
                .profiles()
                .storage()
                .list_receipts_for_scope(pid, &scope_id)
                .await
                .unwrap_or_default();
            let mut receipt_map: std::collections::HashMap<rune_proto::MessageId, rune_proto::ReceiptStatus> =
                std::collections::HashMap::new();
            let mut read_by_map: std::collections::HashMap<
                rune_proto::MessageId,
                Vec<rune_proto::MessageReadReceipt>,
            > = std::collections::HashMap::new();
            for r in scope_receipts {
                if r.by_pubkey == my_id {
                    continue;
                }
                receipt_map
                    .entry(r.msg_id)
                    .and_modify(|cur| {
                        if matches!(r.status, rune_proto::ReceiptStatus::Read) {
                            *cur = rune_proto::ReceiptStatus::Read;
                        }
                    })
                    .or_insert(r.status);
                if matches!(r.status, rune_proto::ReceiptStatus::Read) {
                    let list = read_by_map.entry(r.msg_id).or_default();
                    if let Some(existing) = list.iter_mut().find(|item| item.by == r.by_pubkey) {
                        if r.updated_at > existing.at {
                            existing.at = r.updated_at;
                        }
                    } else {
                        list.push(rune_proto::MessageReadReceipt {
                            by: r.by_pubkey,
                            status: r.status,
                            at: r.updated_at,
                        });
                    }
                }
            }
            for list in read_by_map.values_mut() {
                list.sort_by_key(|item| item.at);
            }
            msgs.sort_by_key(|m| m.created_at);
            let hydrated: Vec<HydratedMessage> = msgs
                .into_iter()
                .filter(|m| !m.is_deleted && m.expires_at.is_none_or(|exp| exp > now))
                .map(|m| {
                    let receipt_status = receipt_map.get(&m.msg_id).copied();
                    let read_by = read_by_map.remove(&m.msg_id).unwrap_or_default();
                    HydratedMessage {
                        msg_id: m.msg_id,
                        scope_id: m.scope_id,
                        channel_id: m.channel_id,
                        privacy_level: m.privacy_level,
                        sender: m.sender_pubkey,
                        body: m.body,
                        created_at: m.created_at,
                        edited_at: m.edited_at,
                        is_deleted: m.is_deleted,
                        expires_at: m.expires_at,
                        receipt_status,
                        read_by,
                    }
                })
                .collect();
            Ok(vec![DaemonEvent::MessageHistory {
                scope_id,
                channel_id,
                messages: hydrated,
            }])
        }
        ClientCommand::SetDuressPassword {
            primary_password,
            duress_password,
        } => {
            eng.profiles_mut()
                .set_duress_password(&primary_password, &duress_password)
                .await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "set_duress_password".into(),
            }])
        }
        ClientCommand::AddKnownNode { node } => {
            eng.add_known_node(node).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "add_known_node".into(),
            }])
        }
        ClientCommand::SetPrimaryNode { node_id } => {
            eng.set_primary_node(node_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "set_primary_node".into(),
            }])
        }
        ClientCommand::RemoveKnownNode { node_id } => {
            eng.remove_known_node(node_id).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "remove_known_node".into(),
            }])
        }
        ClientCommand::CheckNodeInfo { node } => {
            let client = eng.node_client();
            Ok(vec![probe_node_event(&client, &node).await])
        }
        ClientCommand::ConnectNodeUrl { address } => {
            let (ep, info, ping_ms) = eng.connect_node_address(&address).await?;
            let rune_link = RuneLink::Node(rune_proto::NodeRuneLink {
                endpoint: ep.clone(),
                is_public: info.storage_mode == "public",
                access_ticket: None,
            })
            .encode()
            .unwrap_or_default();
            Ok(vec![
                DaemonEvent::NodeInfo {
                    node_id: ep.node_id,
                    reachable: true,
                    ping_ms: Some(ping_ms),
                    max_blob_bytes: info.max_stored_blob_bytes,
                    allow_public_vaults: info.allow_public_vaults,
                    accepting_new_guilds: info.accepting_new_guilds,
                    relay_mode: info.relay_mode,
                    storage_mode: info.storage_mode,
                    current_guilds: info.current_guilds,
                    max_guilds: info.max_guilds,
                    rune_link,
                    error: None,
                },
                DaemonEvent::CommandOk {
                    command: "connect_node_url".into(),
                },
            ])
        }
        ClientCommand::PollEphemeralRelay { node } => {
            let msgs = eng
                .poll_ephemeral_relay(&node, DEFAULT_DM_CHANNEL_ID)
                .await?;
            if include_broadcast {
                let mut out: Vec<DaemonEvent> = msgs
                    .into_iter()
                    .map(|m| DaemonEvent::MessageReceived {
                        scope_id: m.scope_id,
                        channel_id: m.channel_id,
                        msg_id: m.msg_id,
                        sender: m.sender_pubkey,
                        privacy_level: m.privacy_level,
                        body: m.body,
                        created_at: m.created_at,
                        expires_at: m.expires_at,
                        receipt_status: None,
                    })
                    .collect();
                out.push(DaemonEvent::CommandOk {
                    command: "poll_ephemeral_relay".into(),
                });
                Ok(out)
            } else {
                Ok(vec![DaemonEvent::CommandOk {
                    command: "poll_ephemeral_relay".into(),
                }])
            }
        }
        ClientCommand::QueryPeerPresence { .. } => {
            Ok(vec![DaemonEvent::PeerPresence { online: vec![] }])
        }
        ClientCommand::UpdateVaultConfig { config } => {
            let now = unix_now();
            {
                let s = eng
                    .profiles_mut()
                    .active_session_mut()
                    .ok_or(DaemonError::ProfileLocked)?;
                s.social_graph.vault_config = config;
                s.social_graph.version = s.social_graph.version.saturating_add(1);
                s.social_graph.updated_at = now;
            }
            eng.profiles_mut().save_active_social_graph(now).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "update_vault_config".into(),
            }])
        }
        ClientCommand::SaveClientPrefs { prefs_json } => {
            eng.save_client_prefs(&prefs_json).await?;
            Ok(vec![DaemonEvent::CommandOk {
                command: "save_client_prefs".into(),
            }])
        }
        ClientCommand::GetUpdateSettings => Ok(vec![eng.get_update_settings()]),
        ClientCommand::UpdateUpdateSettings {
            mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url,
        } => {
            let ev = eng
                .update_update_settings(&mode, auto_check, seed_updates_p2p, custom_manifest_url)
                .await?;
            if let Some(c) = update_ctx_cache {
                *c.write().await = None;
            }
            Ok(vec![ev])
        }
        ClientCommand::CheckForUpdates => {
            let ev = eng.check_for_updates().await;
            Ok(vec![ev])
        }
        ClientCommand::DownloadUpdate => {
            let ev = eng.download_update().await?;
            Ok(vec![ev])
        }
        ClientCommand::ApplyUpdate => {
            let ev = eng.apply_update().await?;
            Ok(vec![ev])
        }
        ClientCommand::ListPlugins
        | ClientCommand::InstallPlugin { .. }
        | ClientCommand::UpdatePlugin { .. }
        | ClientCommand::RemovePlugin { .. }
        | ClientCommand::ResolveAudioUrl { .. }
        | ClientCommand::ExportProfileBackup { .. }
        | ClientCommand::UploadFileBlob { .. }
        | ClientCommand::DownloadFileBlob { .. } => {
            unreachable!("lock-free fast-path commands are dispatched before acquiring engine lock")
        }
    }
}

async fn probe_node_event(
    client: &crate::node_client::NodeHttpClient,
    node: &rune_proto::NodeEndpoint,
) -> DaemonEvent {
    let start = std::time::Instant::now();
    match client.get_info(node).await {
        Ok(info) => {
            let ping_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
            let rune_link = RuneLink::Node(rune_proto::NodeRuneLink {
                endpoint: node.clone(),
                is_public: info.storage_mode == "public",
                access_ticket: None,
            })
            .encode()
            .unwrap_or_default();
            DaemonEvent::NodeInfo {
                node_id: node.node_id,
                reachable: true,
                ping_ms: Some(ping_ms),
                max_blob_bytes: info.max_stored_blob_bytes,
                allow_public_vaults: info.allow_public_vaults,
                accepting_new_guilds: info.accepting_new_guilds,
                relay_mode: info.relay_mode,
                storage_mode: info.storage_mode,
                current_guilds: info.current_guilds,
                max_guilds: info.max_guilds,
                rune_link,
                error: None,
            }
        }
        Err(err) => {
            let rune_link = RuneLink::Node(rune_proto::NodeRuneLink {
                endpoint: node.clone(),
                is_public: true,
                access_ticket: None,
            })
            .encode()
            .unwrap_or_default();
            DaemonEvent::NodeInfo {
                node_id: node.node_id,
                reachable: false,
                ping_ms: None,
                max_blob_bytes: 0,
                allow_public_vaults: false,
                accepting_new_guilds: false,
                relay_mode: String::new(),
                storage_mode: String::new(),
                current_guilds: 0,
                max_guilds: 0,
                rune_link,
                error: Some(err.to_string()),
            }
        }
    }
}

async fn build_workspace_snapshot(eng: &DaemonEngine) -> Result<WorkspaceSnapshot, DaemonError> {
    let (
        profile_id,
        rune_id,
        display_name,
        bio,
        device_cert,
        secret_layer_unlocked,
        mut social_graph,
    ) = {
        let s = eng
            .profiles()
            .active_session()
            .ok_or(DaemonError::ProfileLocked)?;
        (
            s.profile_id,
            s.identity.rune_id(),
            s.display_name.clone(),
            s.social_graph.bio.clone(),
            s.device_cert.clone(),
            s.secret_key.is_some(),
            s.social_graph.clone(),
        )
    };
    // Include active RAM-only `SuperSecret` chats in the live UI snapshot (still NEVER written to SQLite).
    for ephem in eng.ephemeral_super_secret_chats() {
        social_graph.dm_chats.entry(ephem.chat_id).or_insert(ephem);
    }

    let row = eng
        .profiles()
        .storage()
        .get_profile(profile_id)
        .await?
        .ok_or(DaemonError::ProfileNotFound)?;

    let mut guilds = Vec::new();
    let mut member_ids = Vec::new();
    for (gid, membership) in &social_graph.guilds {
        if let Some(cfg) = eng
            .profiles()
            .storage()
            .load_latest_guild_config(profile_id, gid)
            .await?
        {
            for member in cfg.member_roles.keys() {
                member_ids.push(*member);
            }
            let resolved_name = cfg
                .public_meta
                .as_ref()
                .map(|m| m.name.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| membership.local_alias.clone())
                .unwrap_or_else(|| format!("Guild {}", &gid.0.to_hex()[..8]));
            let resolved_description = cfg
                .public_meta
                .as_ref()
                .map(|m| m.description.clone())
                .unwrap_or_default();
            guilds.push(GuildSnapshot {
                guild_id: cfg.guild_id,
                name: resolved_name,
                description: resolved_description,
                local_alias: membership.local_alias.clone(),
                pinned: membership.pinned,
                version: cfg.version,
                owner_pubkey: cfg.owner_pubkey,
                default_role_id: cfg.default_role_id,
                join_policy: cfg.join_policy,
                history_visibility: cfg.history_visibility,
                primary_node: cfg.primary_node,
                backup_nodes: cfg.backup_nodes,
                auto_failover: cfg.auto_failover,
                roles: cfg.roles.into_values().collect(),
                channels: cfg.channels.into_values().collect(),
                members: cfg
                    .member_roles
                    .into_iter()
                    .map(|(rune_id, roles)| GuildMemberSnapshot {
                        rune_id,
                        role_ids: roles.into_iter().collect(),
                    })
                    .collect(),
            });
        }
    }

    let mut group_configs = Vec::new();
    for gid in social_graph.groups.keys() {
        if let Some(cfg) = eng
            .profiles()
            .storage()
            .load_latest_group_config(profile_id, gid)
            .await?
        {
            group_configs.push(cfg);
        }
    }

    let mut user_profiles = Vec::new();
    let mut seen_profiles = std::collections::HashSet::new();
    if seen_profiles.insert(rune_id)
        && let Some(card) = eng
            .profiles()
            .storage()
            .load_user_profile(profile_id, &rune_id)
            .await?
    {
        user_profiles.push(card);
    }
    for peer in social_graph.friends.keys() {
        if seen_profiles.insert(*peer)
            && let Some(card) = eng
                .profiles()
                .storage()
                .load_user_profile(profile_id, peer)
                .await?
        {
            user_profiles.push(card);
        }
    }
    for member in member_ids {
        if seen_profiles.insert(member)
            && let Some(card) = eng
                .profiles()
                .storage()
                .load_user_profile(profile_id, &member)
                .await?
        {
            user_profiles.push(card);
        }
    }

    let external_hints: Vec<_> = social_graph
        .known_nodes
        .iter()
        .filter(|n| !crate::engine::is_loopback_node(n))
        .cloned()
        .collect();
    let routing_hints = if !external_hints.is_empty() {
        external_hints
    } else {
        social_graph.known_nodes.clone()
    };
    let contact_rune_link = eng
        .generate_contact_rune(routing_hints)
        .unwrap_or_else(|_| format!("rune://user/{}", rune_id.to_hex()));
    let p2p_addr_json = eng
        .p2p_addr()
        .and_then(|a| serde_json::to_string(&a).ok());

    let client_prefs_json = eng.load_client_prefs().await?;

    Ok(WorkspaceSnapshot {
        profile_id,
        rune_id,
        display_name,
        bio,
        device_cert,
        contact_rune_link,
        p2p_addr_json,
        secret_layer_configured: row.secret_config.is_some(),
        secret_layer_unlocked,
        wipe_policy: row.lock_record.wipe_policy,
        social_graph,
        guilds,
        group_configs,
        user_profiles,
        client_prefs_json,
    })
}

fn parse_guild_scope(scope_id: &str) -> Result<GuildId, DaemonError> {
    let hex_part = scope_id.strip_prefix("guild:").ok_or_else(|| {
        DaemonError::InvalidState("scope_id must start with 'guild:' for guild message edits/deletes".into())
    })?;
    Ok(GuildId(PublicKeyBytes::from_hex(hex_part)?))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn daemon_error_to_event(err: DaemonError) -> DaemonEvent {
    let code = match &err {
        DaemonError::ProfileLocked => "profile_locked",
        DaemonError::ProfileNotFound => "profile_not_found",
        DaemonError::SecretLayerLocked => "secret_layer_locked",
        DaemonError::InvalidPassword => "invalid_password",
        DaemonError::AccountTombstoned | DaemonError::RemoteAccountDeleted(_) => {
            "account_tombstoned"
        }
        DaemonError::PeerOffline => "peer_offline",
        DaemonError::SuperSecretNotPersistable => "super_secret_not_persistable",
        DaemonError::Proto(rune_proto::ProtoError::PrivacyLevelViolation { .. }) => {
            "privacy_level_violation"
        }
        DaemonError::Proto(rune_proto::ProtoError::InvalidChatPrivacyTransition { .. }) => {
            "invalid_chat_privacy_transition"
        }
        DaemonError::Proto(rune_proto::ProtoError::ForwardNotAllowed(_)) => "forward_not_allowed",
        DaemonError::RemoteNode { .. } => "remote_node_error",
        DaemonError::Network(_) => "network_error",
        _ => "daemon_error",
    };
    DaemonEvent::Error {
        code: code.to_string(),
        message: err.to_string(),
    }
}
