//! Embedded Rust runtime (`librune_android.so`) for the native Android Rune shell.
//!
//! Runs the exact same E2EE `rune-daemon` (`openmls`, `iroh` QUIC, `argon2`, `sqlx` SQLite,
//! hybrid Ed25519+BLAKE3 updater) and a loopback static UI server inside the Android
//! `ForegroundService` process, communicating with `MainActivity`'s `WebView` strictly over
//! loopback HTTP/WS authenticated by a fresh per-boot 256-bit Bearer token.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rune_core::lock::KdfParams;
use rune_daemon::{
    engine::DaemonEngine,
    ipc::{
        IpcConfig, IpcState, attach_cors_headers, bind_loopback_tcp, build_audio_proxy_router,
        build_ipc_router, cors_preflight_handler, generate_and_save_ipc_token,
    },
    storage::DaemonStorage,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidBootstrapPayload {
    pub ui_url: String,
    pub base_url: String,
    pub token: String,
    pub app_version: String,
}

struct AndroidRuntimeHandle {
    bootstrap: AndroidBootstrapPayload,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl AndroidRuntimeHandle {
    fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.join_handle.take() {
            let _ = h.join();
        }
    }
}

static RUNTIME_SLOT: OnceLock<Mutex<Option<AndroidRuntimeHandle>>> = OnceLock::new();
static LOG_INIT: OnceLock<()> = OnceLock::new();

fn runtime_slot() -> &'static Mutex<Option<AndroidRuntimeHandle>> {
    RUNTIME_SLOT.get_or_init(|| Mutex::new(None))
}

fn mime_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("json") => "application/json; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    }
}

#[derive(Clone)]
struct StaticUiState {
    web_root: Arc<PathBuf>,
    bootstrap_js: Arc<String>,
}

/// Injects synchronous `/__rune_bootstrap.js` directly into `<head>` (strictly CSP `script-src 'self'`
/// compliant, zero `unsafe-inline`) and strips external Google Fonts `<link>` tags that are blocked
/// by CSP on Android and add pointless network stalls on cold start.
fn prepare_android_index_html(raw_html: &str) -> String {
    let mut cleaned_lines: Vec<&str> = Vec::with_capacity(32);
    let mut skipping_font_link = false;
    for line in raw_html.lines() {
        let trimmed = line.trim();
        if skipping_font_link {
            if trimmed.contains("/>") || trimmed.contains('>') {
                skipping_font_link = false;
            }
            continue;
        }
        if trimmed.contains("fonts.googleapis.com") || trimmed.contains("fonts.gstatic.com") {
            if !(trimmed.contains("/>") || trimmed.contains('>')) {
                skipping_font_link = true;
            }
            continue;
        }
        if trimmed.starts_with("<link") && !trimmed.contains('>') {
            // Multi-line `<link` (e.g. Google Fonts stylesheet split across lines): buffer check
            // handled cleanly below via simple regex-free fallback if needed; keep non-font links.
        }
        cleaned_lines.push(line);
    }
    let mut out = cleaned_lines.join("\n");
    // Also strip any multi-line `<link ... fonts.googleapis.com ... />` block safely.
    while let Some(font_pos) = out.find("fonts.googleapis.com") {
        let Some(link_start) = out[..font_pos].rfind("<link") else {
            break;
        };
        let Some(rel_end) = out[font_pos..].find('>') else {
            break;
        };
        let link_end = font_pos + rel_end + 1;
        out.replace_range(link_start..link_end, "");
    }

    const BOOT_TAG: &str = r#"<script src="/__rune_bootstrap.js"></script>"#;
    if !out.contains(BOOT_TAG) {
        if let Some(pos) = out.find("<head>") {
            let insert_at = pos + "<head>".len();
            out.insert_str(insert_at, &format!("\n    {BOOT_TAG}"));
        } else if let Some(pos) = out.find("</head>") {
            out.insert_str(pos, &format!("    {BOOT_TAG}\n  "));
        } else {
            out.insert_str(0, &format!("{BOOT_TAG}\n"));
        }
    }
    out
}

async fn serve_bootstrap_js(State(state): State<StaticUiState>) -> Response {
    let mut resp = Response::new(axum::body::Body::from(state.bootstrap_js.as_bytes().to_vec()));
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn serve_static_asset(State(state): State<StaticUiState>, uri: Uri) -> Response {
    let web_root = &state.web_root;
    let raw_path = uri.path().trim_start_matches('/');
    let rel_path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if rel_path.split('/').any(|seg| seg == ".." || seg.contains('\\')) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let candidate = web_root.join(rel_path);
    let target = match candidate.canonicalize() {
        Ok(canon) if canon.starts_with(web_root.as_ref()) && canon.is_file() => canon,
        _ => {
            if Path::new(rel_path).extension().is_some() {
                return StatusCode::NOT_FOUND.into_response();
            }
            web_root.join("index.html")
        }
    };

    let is_index_html = target.file_name().and_then(|n| n.to_str()) == Some("index.html");

    match tokio::fs::read(&target).await {
        Ok(bytes) => {
            let body_bytes = if is_index_html {
                match String::from_utf8(bytes) {
                    Ok(html) => prepare_android_index_html(&html).into_bytes(),
                    Err(e) => e.into_bytes(),
                }
            } else {
                bytes
            };
            let mut resp = Response::new(axum::body::Body::from(body_bytes));
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(mime_type_for_path(&target)),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if is_index_html {
                    "no-store, no-cache"
                } else {
                    "no-cache"
                }),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            headers.insert(
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("DENY"),
            );
            headers.insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; media-src 'self' blob: data: http://127.0.0.1:*; connect-src 'self' http://127.0.0.1:* ws://127.0.0.1:* blob: data:; worker-src 'self' blob:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
                ),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct VerifyPasswordReq {
    profile_id: String,
    password: String,
}

#[derive(Deserialize)]
struct SetBiometricFlagReq {
    profile_id: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct BiometricFlagQuery {
    profile_id: Option<String>,
}

async fn android_verify_password_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<VerifyPasswordReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let password = Zeroizing::new(req.password);
    let Ok(pid) = Uuid::parse_str(&req.profile_id) else {
        return attach_cors_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "error": "Invalid profile_id" })),
            )
                .into_response(),
            origin,
        );
    };
    let valid = {
        let mut eng = state.engine().lock().await;
        eng.verify_profile_password(pid, &password)
            .await
            .unwrap_or(false)
    };
    attach_cors_headers(
        Json(serde_json::json!({
            "ok": valid,
            "error": if valid { serde_json::Value::Null } else { serde_json::json!("Неверный локальный пароль устройства") }
        }))
        .into_response(),
        origin,
    )
}

async fn android_set_biometric_flag_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<SetBiometricFlagReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    if let Ok(pid) = Uuid::parse_str(&req.profile_id) {
        let _ = state
            .engine()
            .lock()
            .await
            .set_biometric_enabled(pid, req.enabled)
            .await;
    }
    attach_cors_headers(Json(serde_json::json!({ "ok": true })).into_response(), origin)
}

async fn android_get_biometric_flag_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Query(q): Query<BiometricFlagQuery>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let enrolled = if let Some(raw) = q.profile_id.as_deref()
        && let Ok(pid) = Uuid::parse_str(raw)
    {
        state
            .engine()
            .lock()
            .await
            .is_biometric_enabled(pid)
            .await
            .unwrap_or(false)
    } else {
        false
    };
    attach_cors_headers(
        Json(serde_json::json!({ "enrolled": enrolled })).into_response(),
        origin,
    )
}

fn build_android_biometric_router(state: IpcState) -> Router {
    Router::new()
        .route(
            "/v1/biometric/verify-password",
            post(android_verify_password_handler).options(cors_preflight_handler),
        )
        .route(
            "/v1/biometric/set-flag",
            post(android_set_biometric_flag_handler).options(cors_preflight_handler),
        )
        .route(
            "/v1/biometric/flag",
            get(android_get_biometric_flag_handler).options(cors_preflight_handler),
        )
        .with_state(state)
}

/// Starts (or idempotently returns) the embedded Android loopback `rune-daemon` + web host.
pub fn start_embedded_android_daemon(
    data_dir: PathBuf,
    web_dir: PathBuf,
) -> Result<AndroidBootstrapPayload, String> {
    LOG_INIT.get_or_init(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
            .try_init();
    });

    let mut guard = runtime_slot()
        .lock()
        .map_err(|_| "runtime mutex poisoned".to_string())?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.bootstrap.clone());
    }

    let canon_web = web_dir
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize web_dir {}: {e}", web_dir.display()))?;
    if !canon_web.join("index.html").is_file() {
        return Err(format!(
            "web assets missing index.html at {}",
            canon_web.display()
        ));
    }

    let (ready_tx, ready_rx) = mpsc::channel::<Result<AndroidBootstrapPayload, String>>();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let join_handle = std::thread::Builder::new()
        .name("rune-android-daemon".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("tokio runtime init failed: {e}")));
                    return;
                }
            };

            rt.block_on(async move {
                let daemon_dir = data_dir.join("daemon");
                if let Err(e) = std::fs::create_dir_all(&daemon_dir) {
                    let _ = ready_tx.send(Err(format!("create daemon dir failed: {e}")));
                    return;
                }

                let db_path = daemon_dir.join("daemon.db");
                let token_path = daemon_dir.join("ipc.token");

                let storage = match DaemonStorage::open(&db_path).await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("open SQLite daemon.db failed: {e}")));
                        return;
                    }
                };
                let token = match generate_and_save_ipc_token(&token_path) {
                    Ok(t) => t,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("generate IPC token failed: {e}")));
                        return;
                    }
                };

                let engine = Arc::new(AsyncMutex::new(DaemonEngine::new(
                    storage,
                    KdfParams::production(),
                    Some(SocketAddr::from(([0, 0, 0, 0], 0))),
                )));

                let (ui_listener, ui_addr) = match bind_loopback_tcp(0).await {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("bind UI loopback failed: {e}")));
                        return;
                    }
                };
                let ui_origin = format!("http://127.0.0.1:{}", ui_addr.port());

                let (ipc_listener, ipc_addr) = match bind_loopback_tcp(0).await {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("bind IPC loopback failed: {e}")));
                        return;
                    }
                };
                let ipc_base = format!("http://127.0.0.1:{}", ipc_addr.port());

                #[allow(unused_mut)]
                let mut ipc_cfg = IpcConfig::default_for_port(ipc_addr.port(), vec![ui_origin.clone()]);
                // Strictly lock Android IPC exclusively to the embedded loopback WebView UI origin
                // in release builds (eliminating localhost:5173 dev-server origin exposure).
                #[cfg(not(debug_assertions))]
                {
                    ipc_cfg.allowed_origins.clear();
                    ipc_cfg.allowed_origins.push(ui_origin.to_ascii_lowercase());
                }
                let ipc_state = IpcState::new(Arc::clone(&engine), token.clone(), ipc_cfg);
                let ipc_router = build_ipc_router(ipc_state.clone())
                    .merge(build_android_biometric_router(ipc_state.clone()));

                let bootstrap_json = serde_json::json!({
                    "baseUrl": ipc_base,
                    "token": token.to_string(),
                    "appVersion": env!("CARGO_PKG_VERSION"),
                })
                .to_string();
                let static_state = StaticUiState {
                    web_root: Arc::new(canon_web),
                    bootstrap_js: Arc::new(format!(
                        "window.__RUNE_DESKTOP_IPC__ = {bootstrap_json};\n"
                    )),
                };

                let ui_router = build_audio_proxy_router(ipc_state).merge(
                    Router::new()
                        .route("/__rune_bootstrap.js", get(serve_bootstrap_js))
                        .fallback(get(serve_static_asset))
                        .with_state(static_state),
                );

                let ipc_task = tokio::spawn(async move {
                    let _ = axum::serve(ipc_listener, ipc_router).await;
                });
                let ui_task = tokio::spawn(async move {
                    let _ = axum::serve(ui_listener, ui_router).await;
                });

                let payload = AndroidBootstrapPayload {
                    ui_url: ui_origin,
                    base_url: ipc_base,
                    token: token.to_string(),
                    app_version: env!("CARGO_PKG_VERSION").to_string(),
                };
                let _ = ready_tx.send(Ok(payload));

                let _ = shutdown_rx.await;
                ipc_task.abort();
                ui_task.abort();
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    async {
                        engine.lock().await.lock_profile().await;
                    },
                )
                .await;
                let _ = std::fs::remove_file(&token_path);
            });
        })
        .map_err(|e| format!("failed to spawn android daemon thread: {e}"))?;

    let bootstrap = ready_rx
        .recv()
        .map_err(|_| "android daemon exited before becoming ready".to_string())??;

    *guard = Some(AndroidRuntimeHandle {
        bootstrap: bootstrap.clone(),
        shutdown_tx: Some(shutdown_tx),
        join_handle: Some(join_handle),
    });

    Ok(bootstrap)
}

/// Gracefully shuts down the embedded Android `rune-daemon`, clearing RAM presence and locking keys.
pub fn stop_embedded_android_daemon() {
    if let Ok(mut guard) = runtime_slot().lock()
        && let Some(mut handle) = guard.take()
    {
        handle.shutdown();
    }
}

#[cfg(target_os = "android")]
mod jni_bridge {
    use std::path::PathBuf;

    use jni::{
        JNIEnv,
        objects::{JClass, JString},
        sys::jstring,
    };

    use super::{start_embedded_android_daemon, stop_embedded_android_daemon};

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_rune_app_NativeDaemon_startDaemon<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        data_dir: JString<'local>,
        web_dir: JString<'local>,
    ) -> jstring {
        let data_str: String = match env.get_string(&data_dir) {
            Ok(s) => s.into(),
            Err(e) => {
                let err_json = serde_json::json!({ "error": format!("invalid data_dir: {e}") }).to_string();
                return env
                    .new_string(err_json)
                    .map(|s| s.into_raw())
                    .unwrap_or(std::ptr::null_mut());
            }
        };
        let web_str: String = match env.get_string(&web_dir) {
            Ok(s) => s.into(),
            Err(e) => {
                let err_json = serde_json::json!({ "error": format!("invalid web_dir: {e}") }).to_string();
                return env
                    .new_string(err_json)
                    .map(|s| s.into_raw())
                    .unwrap_or(std::ptr::null_mut());
            }
        };

        let json = match start_embedded_android_daemon(PathBuf::from(data_str), PathBuf::from(web_str)) {
            Ok(payload) => serde_json::to_string(&payload)
                .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
            Err(err) => serde_json::json!({ "error": err }).to_string(),
        };

        env.new_string(json)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_rune_app_NativeDaemon_stopDaemon(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
    ) {
        stop_embedded_android_daemon();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_types_cover_spa_assets() {
        assert_eq!(mime_type_for_path(Path::new("index.html")), "text/html; charset=utf-8");
        assert_eq!(mime_type_for_path(Path::new("app.js")), "application/javascript; charset=utf-8");
        assert_eq!(mime_type_for_path(Path::new("style.css")), "text/css; charset=utf-8");
    }

    #[test]
    fn prepare_android_index_html_injects_bootstrap_and_strips_google_fonts() {
        let html = r#"<!doctype html>
<html lang="ru">
  <head>
    <meta charset="UTF-8" />
    <link rel="preconnect" href="https://fonts.googleapis.com" />
    <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin />
    <link
      href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600&display=swap"
      rel="stylesheet"
    />
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/assets/index.js"></script>
  </body>
</html>"#;
        let out = prepare_android_index_html(html);
        assert!(out.contains(r#"<script src="/__rune_bootstrap.js"></script>"#));
        assert!(!out.contains("fonts.googleapis.com"));
        assert!(!out.contains("fonts.gstatic.com"));
        assert!(
            out.find("/__rune_bootstrap.js").unwrap() < out.find("/assets/index.js").unwrap(),
            "bootstrap script must execute before main ES module bundle"
        );
    }
}
