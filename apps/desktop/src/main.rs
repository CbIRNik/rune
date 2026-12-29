#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! Rune Desktop — single multi-call binary (`ARCHITECTURE.md §11.1`):
//! - `rune` (default): Native macOS/Linux/Windows desktop GUI hosting the production web UI
//!   over an embedded loopback `rune-daemon` + embedded local `rune-node`.
//! - `rune daemon ...`: Headless local `rune-daemon`.
//! - `rune node ...`: Headless `rune-node` relay/storage server.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use axum::{
    Router,
    extract::State,
    http::{HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use clap::Parser;
#[cfg(target_os = "macos")]
use muda::{Menu, PredefinedMenuItem, Submenu};
use rune_core::lock::KdfParams;
use rune_daemon::{
    engine::DaemonEngine,
    ipc::{
        IpcConfig, IpcState, bind_loopback_tcp, build_audio_proxy_router, build_ipc_router,
        generate_and_save_ipc_token,
    },
    storage::DaemonStorage,
};
use rune_node::cli as node_cli;
use rune_proto::{IPC_PROTOCOL_VERSION, NodeEndpoint};
use rune_updater::{
    apply::{ApplyUpdateArgs, run_apply_update_helper},
    manifest::{build_and_sign_manifest_for_dir, load_signing_key_file, parse_signing_key_hex},
};
use serde::Serialize;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Theme, WindowBuilder},
};
use tokio::sync::{Mutex, oneshot};
use tracing_subscriber::EnvFilter;
use wry::WebViewBuilder;

mod biometric;

#[derive(Debug, Parser)]
#[command(name = "rune daemon", version, about = "Run headless Rune local user daemon")]
struct DaemonArgs {
    #[arg(long, default_value = "./rune-daemon-data")]
    data_dir: PathBuf,
    #[arg(long, default_value_t = 17890)]
    ipc_port: u16,
    #[arg(long, default_value_t = 0)]
    p2p_port: u16,
    #[arg(long = "allow-origin")]
    allow_origins: Vec<String>,
}

#[derive(Debug, Parser)]
#[command(name = "rune apply-update", version, about = "Internal atomic update applier")]
struct ApplyUpdateCli {
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    target: PathBuf,
    #[arg(long)]
    wait_pid: u32,
    #[arg(long)]
    blake3: String,
    #[arg(long)]
    sha256: String,
}

#[derive(Debug, Parser)]
#[command(
    name = "rune sign-release",
    about = "Sign a Rune latest.json release manifest offline using Ed25519"
)]
struct SignReleaseCli {
    /// Path to 64-hex Ed25519 private signing key file (or set RUNE_RELEASE_SIGNING_KEY env var).
    #[arg(long)]
    key: Option<PathBuf>,
    #[arg(long, default_value = "rune-release-2026-01")]
    key_id: String,
    #[arg(long)]
    version: String,
    #[arg(long)]
    base_url: String,
    #[arg(long)]
    artifacts_dir: PathBuf,
    #[arg(long, default_value = "latest.json")]
    out: PathBuf,
    #[arg(long, default_value = "Rune release")]
    changelog: String,
    #[arg(long, default_value_t = 1)]
    min_protocol_version: u32,
}

#[derive(Debug)]
enum DesktopUserEvent {
    ShutdownForUpdate(String),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopBootstrapPayload {
    base_url: String,
    token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    embedded_node: Option<NodeEndpoint>,
    app_version: String,
}

struct BackendHandle {
    ui_url: String,
    bootstrap: DesktopBootstrapPayload,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl BackendHandle {
    fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn default_app_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("RUNE_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
        return h.join("Library").join("Application Support").join("Rune");
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            return appdata.join("Rune");
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            return local.join("Rune");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            return profile.join(".rune");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
            && !xdg.as_os_str().is_empty()
        {
            return xdg.join("rune");
        }
        if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
            return h.join(".local").join("share").join("rune");
        }
    }
    PathBuf::from("./rune-data")
}

fn resolve_web_dist_dir() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(env_dir) = std::env::var("RUNE_WEB_DIST") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        // macOS app bundle: Rune.app/Contents/MacOS/rune -> ../Resources/web
        candidates.push(exe_dir.join("../Resources/web"));
        // Linux FHS / .deb install: /usr/bin/rune -> ../share/rune/web
        candidates.push(exe_dir.join("../share/rune/web"));
        // Side-by-side distribution folder (Windows zip / Linux tarball)
        candidates.push(exe_dir.join("web"));
        // Cargo target/release or target/debug -> workspace/apps/web/dist
        if let Some(ws) = exe_dir.parent().and_then(Path::parent) {
            candidates.push(ws.join("apps/web/dist"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    candidates.push(PathBuf::from("/usr/share/rune/web"));
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("apps/web/dist"));
        candidates.push(cwd.join("dist"));
    }

    for candidate in &candidates {
        if candidate.join("index.html").is_file() {
            return candidate
                .canonicalize()
                .map_err(|e| format!("failed to canonicalize {}: {e}", candidate.display()));
        }
    }

    let tried = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "could not locate built web UI (index.html). Checked: {tried}"
    ))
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

/// Opens an external `http://` or `https://` URL in the system browser without ever invoking
/// a shell interpreter (`cmd.exe` on Windows is vulnerable to shell metacharacter injection).
fn open_safe_external_url(raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.chars().any(|c| c.is_control()) {
        return;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return;
    }
    let safe_url = parsed.as_str();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open")
        .arg(safe_url)
        .spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open")
        .arg(safe_url)
        .spawn();
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: isize,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
        let file: Vec<u16> = OsStr::new(safe_url).encode_wide().chain(Some(0)).collect();
        unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            );
        }
    }
}

async fn serve_static_asset(State(web_root): State<Arc<PathBuf>>, uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    let rel_path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    // Reject path traversal components before touching the filesystem.
    if rel_path.split('/').any(|seg| seg == ".." || seg.contains('\\')) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let candidate = web_root.join(rel_path);
    let target = match candidate.canonicalize() {
        Ok(canon) if canon.starts_with(web_root.as_ref()) && canon.is_file() => canon,
        _ => {
            // SPA fallback only for non-asset navigation routes.
            if Path::new(rel_path).extension().is_some() {
                return StatusCode::NOT_FOUND.into_response();
            }
            web_root.join("index.html")
        }
    };

    match tokio::fs::read(&target).await {
        Ok(bytes) => {
            let mut resp = Response::new(axum::body::Body::from(bytes));
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(mime_type_for_path(&target)),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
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

fn spawn_embedded_backend(
    data_root: PathBuf,
    web_root: PathBuf,
    event_proxy: EventLoopProxy<DesktopUserEvent>,
) -> Result<BackendHandle, String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(String, DesktopBootstrapPayload), String>>();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let join_handle = std::thread::Builder::new()
        .name("rune-backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("tokio runtime error: {err}")));
                    return;
                }
            };

            rt.block_on(async move {
                match start_services(data_root, web_root, event_proxy).await {
                    Ok((ui_url, bootstrap, engine, token_path, tasks)) => {
                        let _ = ready_tx.send(Ok((ui_url, bootstrap)));
                        let _ = shutdown_rx.await;
                        tracing::info!("shutting down embedded rune-daemon and local rune-node");
                        for h in tasks {
                            h.abort();
                        }
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            async {
                                engine.lock().await.lock_profile().await;
                            },
                        )
                        .await;
                        let _ = std::fs::remove_file(&token_path);
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                    }
                }
            });
        })
        .map_err(|e| format!("failed to spawn backend thread: {e}"))?;

    let (ui_url, bootstrap) = ready_rx
        .recv()
        .map_err(|_| "embedded backend exited before startup completed".to_string())??;

    Ok(BackendHandle {
        ui_url,
        bootstrap,
        shutdown_tx: Some(shutdown_tx),
        join_handle: Some(join_handle),
    })
}

async fn start_services(
    data_root: PathBuf,
    web_root: PathBuf,
    event_proxy: EventLoopProxy<DesktopUserEvent>,
) -> Result<
    (
        String,
        DesktopBootstrapPayload,
        Arc<Mutex<DaemonEngine>>,
        PathBuf,
        Vec<tokio::task::JoinHandle<()>>,
    ),
    String,
> {
    let daemon_dir = data_root.join("daemon");
    std::fs::create_dir_all(&daemon_dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data_root, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&daemon_dir, std::fs::Permissions::from_mode(0o700));
    }

    let mut tasks = Vec::new();

    // 1. Bind loopback static asset listener first so we know `ui_origin` for strict IPC allowlist.
    let ui_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("failed to bind local UI server: {e}"))?;
    let ui_addr = ui_listener.local_addr().map_err(|e| e.to_string())?;
    let ui_origin = format!("http://{ui_addr}");

    // 2. Start embedded `rune-daemon` strictly on loopback with fresh 32-byte `0600` Bearer token
    //    and strict Origin allowlist granting access ONLY to our embedded UI origin.
    let db_path = daemon_dir.join("daemon.db");
    let token_path = daemon_dir.join("ipc.token");
    let storage = DaemonStorage::open(&db_path)
        .await
        .map_err(|e| format!("failed to open daemon database: {e}"))?;
    let token = generate_and_save_ipc_token(&token_path)
        .map_err(|e| format!("failed to generate ipc token: {e}"))?;
    let p2p_bind = Some(SocketAddr::from(([0, 0, 0, 0], 0)));
    let (apply_tx, mut apply_rx) = tokio::sync::mpsc::channel::<String>(2);
    let mut raw_engine = DaemonEngine::new(storage, KdfParams::production(), p2p_bind);
    raw_engine.updater_mut().set_apply_shutdown_tx(apply_tx);
    let biometric_wipe_rx = raw_engine.subscribe_events();
    let engine = Arc::new(Mutex::new(raw_engine));

    // Automatically purge OS Keychain biometric entries on `LocalProfileDeleted` & `AccountWiped`
    // (seeds existing profiles & biometric enrollments synchronously before IPC starts).
    tasks.push(
        biometric::spawn_biometric_wipe_cleanup(Arc::clone(&engine), biometric_wipe_rx).await,
    );

    // When `ApplyUpdate` spawns the detached `rune apply-update` helper, give the IPC response
    // a brief window to flush to the WebView, then cleanly trigger desktop exit for bundle swap.
    tasks.push(tokio::spawn(async move {
        if let Some(version) = apply_rx.recv().await {
            tracing::info!(version = %version, "update helper spawned; initiating clean exit");
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = event_proxy.send_event(DesktopUserEvent::ShutdownForUpdate(version));
        }
    }));

    let (ipc_listener, ipc_addr) = bind_loopback_tcp(0)
        .await
        .map_err(|e| format!("failed to bind daemon IPC: {e}"))?;
    let mut ipc_cfg = IpcConfig::default_for_port(ipc_addr.port(), vec![ui_origin.clone()]);
    // Lock desktop IPC exclusively to the embedded loopback web origin (no stray dev origins).
    ipc_cfg.allowed_origins.clear();
    ipc_cfg.allowed_origins.push(ui_origin.to_ascii_lowercase());

    let ipc_state = IpcState::new(Arc::clone(&engine), token.clone(), ipc_cfg);
    // Mount `/v1/audio-share/proxy/{track_id}` SAME-ORIGIN on the UI server so WebKit/WKWebView
    // routes proxied YouTube streams through `MediaElementAudioSourceNode` -> WebRTC cleanly!
    let web_state = Arc::new(web_root);
    let static_router = build_audio_proxy_router(ipc_state.clone()).merge(
        Router::new()
            .route("/", get(serve_static_asset))
            .fallback(get(serve_static_asset))
            .with_state(web_state),
    );
    tasks.push(tokio::spawn(async move {
        let _ = axum::serve(ui_listener, static_router).await;
    }));

    let ipc_router = build_ipc_router(ipc_state.clone())
        .merge(biometric::build_biometric_router(ipc_state));
    tasks.push(tokio::spawn(async move {
        let _ = axum::serve(ipc_listener, ipc_router).await;
    }));

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        ipc_version = IPC_PROTOCOL_VERSION,
        ui_url = %ui_origin,
        daemon_addr = %ipc_addr,
        data_dir = %data_root.display(),
        "Rune desktop embedded services started"
    );

    let bootstrap = DesktopBootstrapPayload {
        base_url: format!("http://{ipc_addr}"),
        token: token.to_string(),
        embedded_node: None,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    };

    Ok((ui_origin, bootstrap, engine, token_path, tasks))
}

#[cfg(target_os = "macos")]
fn init_macos_menu() -> Menu {
    let menu = Menu::new();
    let app_menu = Submenu::new("Rune", true);
    let _ = app_menu.append_items(&[
        &PredefinedMenuItem::about(Some("About Rune"), None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(Some("Hide Rune")),
        &PredefinedMenuItem::hide_others(Some("Hide Others")),
        &PredefinedMenuItem::show_all(Some("Show All")),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(Some("Quit Rune")),
    ]);

    let edit_menu = Submenu::new("Edit", true);
    let _ = edit_menu.append_items(&[
        &PredefinedMenuItem::undo(None),
        &PredefinedMenuItem::redo(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(None),
        &PredefinedMenuItem::copy(None),
        &PredefinedMenuItem::paste(None),
        &PredefinedMenuItem::select_all(None),
    ]);

    let window_menu = Submenu::new("Window", true);
    let _ = window_menu.append_items(&[
        &PredefinedMenuItem::minimize(None),
        &PredefinedMenuItem::maximize(None),
        &PredefinedMenuItem::close_window(None),
    ]);

    let _ = menu.append(&app_menu);
    let _ = menu.append(&edit_menu);
    let _ = menu.append(&window_menu);
    menu.init_for_nsapp();
    menu
}

/// Prevents macOS App Nap from throttling WebRTC calls, screen shares, and background sync
/// when Rune is hidden (`Cmd+H`), minimized, or occluded behind another app/game.
#[cfg(target_os = "macos")]
fn begin_macos_no_app_nap_activity() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSString;

    // NSActivityUserInitiatedAllowingIdleSystemSleep (0x00EFFFFF) | NSActivityLatencyCritical (0xFF00000000)
    // Opts out of App Nap & timer coalescing while still allowing idle system sleep when unused.
    const NS_ACTIVITY_OPTIONS: u64 = 0x00EF_FFFF | 0x00FF_0000_0000;

    unsafe {
        let proc_info: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo];
        let reason = NSString::from_str("Rune active P2P messaging, voice calls, and screen sharing");
        let token: Option<Retained<AnyObject>> = msg_send![
            &*proc_info,
            beginActivityWithOptions: NS_ACTIVITY_OPTIONS,
            reason: &*reason
        ];
        if token.is_some() {
            tracing::info!("disabled macOS App Nap so calls and screen shares keep running in background");
        }
        token
    }
}

#[cfg(target_os = "macos")]
fn end_macos_no_app_nap_activity(token: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>) {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    if let Some(tok) = token {
        unsafe {
            let proc_info: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo];
            let _: () = msg_send![&*proc_info, endActivity: &*tok];
        }
    }
}

/// Unlocks native ProMotion / 120Hz+ high-refresh-rate rendering AND disables background/occlusion
/// throttling inside macOS `WKWebView` so hiding or covering the Rune window never pauses
/// WebRTC screen shares, video streams, or call signaling.
/// Every Objective-C selector is strictly checked with `respondsToSelector:` so future macOS
/// versions treat unsupported private selectors as safe no-ops.
#[cfg(target_os = "macos")]
fn configure_macos_webview_runtime(webview: &wry::WebView) {
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
        sel,
    };
    use objc2_foundation::{NSArray, NSString};
    use wry::WebViewExtMacOS;

    const DISABLE_FEATURES: &[&str] = &[
        "PreferPageRenderingUpdatesNear60FPS",
        "HiddenPageDOMTimerThrottlingEnabled",
        "HiddenPageDOMTimerThrottlingAutoIncreases",
        "PageVisibilityBasedProcessSuppressionEnabled",
        "ProcessSuspensionEnabled",
    ];

    unsafe {
        let wk = webview.webview();

        // Keep WebContent process at foreground priority even when Rune is hidden (Cmd+H) or occluded.
        let fg_sel = sel!(_setAlwaysRunsAtForegroundPriority:);
        let can_fg: Bool = msg_send![&*wk, respondsToSelector: fg_sel];
        if can_fg.as_bool() {
            let _: () = msg_send![&*wk, _setAlwaysRunsAtForegroundPriority: Bool::YES];
            tracing::info!("enabled WKWebView foreground priority to prevent background stream pause");
        }

        let config: Retained<AnyObject> = msg_send![&*wk, configuration];
        let prefs: Retained<AnyObject> = msg_send![&*config, preferences];

        let pairs = [
            (sel!(_features), sel!(_setEnabled:forFeature:)),
            (
                sel!(_experimentalFeatures),
                sel!(_setEnabled:forExperimentalFeature:),
            ),
        ];

        for (list_sel, set_sel) in pairs {
            let can_list: Bool = msg_send![&*prefs, respondsToSelector: list_sel];
            let can_set: Bool = msg_send![&*prefs, respondsToSelector: set_sel];
            if !can_list.as_bool() || !can_set.as_bool() {
                continue;
            }
            let features: Option<Retained<NSArray<AnyObject>>> =
                msg_send![&*prefs, performSelector: list_sel];
            let Some(features) = features else {
                continue;
            };
            let count = features.count();
            for idx in 0..count {
                let feat = features.objectAtIndex(idx);
                let has_key: Bool = msg_send![&*feat, respondsToSelector: sel!(key)];
                if !has_key.as_bool() {
                    continue;
                }
                let key_obj: Option<Retained<NSString>> = msg_send![&*feat, key];
                let Some(key_str) = key_obj.map(|s| s.to_string()) else {
                    continue;
                };
                if DISABLE_FEATURES.iter().any(|target| key_str.contains(target)) {
                    if set_sel == sel!(_setEnabled:forFeature:) {
                        let _: () = msg_send![&*prefs, _setEnabled: Bool::NO, forFeature: &*feat];
                    } else {
                        let _: () = msg_send![
                            &*prefs,
                            _setEnabled: Bool::NO,
                            forExperimentalFeature: &*feat
                        ];
                    }
                    tracing::info!(
                        feature = %key_str,
                        "configured macOS WKWebView runtime feature"
                    );
                }
            }
        }
    }
}

fn run_headless_daemon(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let cli = DaemonArgs::parse_from(args);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        std::fs::create_dir_all(&cli.data_dir)?;
        let db_path = cli.data_dir.join("daemon.db");
        let token_path = cli.data_dir.join("ipc.token");
        let storage = DaemonStorage::open(&db_path).await?;
        let token = generate_and_save_ipc_token(&token_path)?;
        let engine = Arc::new(Mutex::new(DaemonEngine::new(
            storage,
            KdfParams::production(),
            Some(SocketAddr::from(([0, 0, 0, 0], cli.p2p_port))),
        )));
        let (listener, bound_addr) = bind_loopback_tcp(cli.ipc_port).await?;
        let cfg = IpcConfig::default_for_port(bound_addr.port(), cli.allow_origins);
        let router = build_ipc_router(IpcState::new(Arc::clone(&engine), token, cfg));
        tracing::info!(
            addr = %bound_addr,
            token_file = %token_path.display(),
            "rune daemon listening on loopback"
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        tokio::signal::ctrl_c().await?;
        server.abort();
        engine.lock().await.lock_profile().await;
        let _ = std::fs::remove_file(&token_path);
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

fn run_headless_node(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let cli = node_cli::Cli::parse_from(args);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        node_cli::run_cli(cli).await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

fn run_apply_update_cmd(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let cli = ApplyUpdateCli::parse_from(args);
    run_apply_update_helper(ApplyUpdateArgs {
        artifact: cli.artifact,
        target: cli.target,
        wait_pid: cli.wait_pid,
        expected_blake3: cli.blake3,
        expected_sha256: cli.sha256,
    })?;
    Ok(())
}

fn run_sign_release_cmd(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let cli = SignReleaseCli::parse_from(args);
    let signing_key = if let Some(key_path) = &cli.key {
        load_signing_key_file(key_path)?
    } else if let Ok(env_hex) = std::env::var("RUNE_RELEASE_SIGNING_KEY") {
        parse_signing_key_hex(&env_hex)?
    } else {
        return Err("provide --key <file> or set RUNE_RELEASE_SIGNING_KEY".into());
    };

    let published_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".into());

    let manifest = build_and_sign_manifest_for_dir(
        &signing_key,
        Some(cli.key_id),
        cli.version,
        cli.min_protocol_version,
        published_at,
        cli.changelog,
        &cli.base_url,
        &cli.artifacts_dir,
    )?;
    let rendered = serde_json::to_string_pretty(&manifest)?;
    std::fs::write(&cli.out, rendered)?;
    println!(
        "Signed release manifest v{} ({} artifacts) -> {}",
        manifest.version,
        manifest.artifacts.len(),
        cli.out.display()
    );
    Ok(())
}

/// Checks whether `url` belongs strictly to the embedded Rune local UI origin
/// (blocking `file://`, `data:`, `blob:`, or lookalike prefixes like `http://127.0.0.1:8080.evil`).
fn is_allowed_ui_url(url: &str, allowed_origin: &str) -> bool {
    if url == allowed_origin {
        return true;
    }
    url.strip_prefix(allowed_origin)
        .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'))
}

/// Enables WebRTC & MediaStream APIs in WebKitGTK and handles `permission-request` signals
/// for microphone, camera, screen capture, and device enumeration on Linux/BSD.
///
/// Without this, WebKitGTK keeps `enable-media-stream` and `enable-webrtc` disabled by default
/// and automatically denies every `WebKitUserMediaPermissionRequest` /
/// `WebKitDeviceInfoPermissionRequest` with `NotAllowedError` (noticeable on Arch, Ubuntu, etc.).
#[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
fn configure_linux_webview_runtime(webview: &wry::WebView, allowed_ui_origin: String) {
    use webkit2gtk::glib::prelude::{Cast, ObjectExt};
    use webkit2gtk::{
        DeviceInfoPermissionRequest, NotificationPermissionRequest, PermissionRequestExt,
        SettingsExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt, WebViewExt,
    };
    use wry::WebViewExtUnix;

    let wk_view = webview.webview();

    if let Some(settings) = wk_view.settings() {
        settings.set_enable_media(true);
        settings.set_enable_media_stream(true);
        settings.set_enable_webrtc(true);
        settings.set_enable_media_capabilities(true);
        settings.set_enable_mediasource(true);
        settings.set_media_playback_requires_user_gesture(false);
        tracing::info!("enabled WebKitGTK media stream, WebRTC, and autoplay settings for Linux");
    }

    wk_view.connect_permission_request(move |view, request| {
        let uri = view.uri().map(|u| u.to_string()).unwrap_or_default();
        if !is_allowed_ui_url(&uri, &allowed_ui_origin) {
            tracing::warn!(
                uri = %uri,
                request_type = %request.type_().name(),
                "denied WebKitGTK permission request from untrusted origin"
            );
            request.deny();
            return true;
        }

        if let Some(media_req) = request.dynamic_cast_ref::<UserMediaPermissionRequest>() {
            let audio = media_req.is_for_audio_device();
            let video = media_req.is_for_video_device();
            tracing::info!(
                audio,
                video,
                uri = %uri,
                "granted WebKitGTK user media permission request"
            );
            request.allow();
            return true;
        }

        if request.is::<DeviceInfoPermissionRequest>() {
            tracing::debug!(uri = %uri, "granted WebKitGTK device info permission request");
            request.allow();
            return true;
        }

        if request.is::<NotificationPermissionRequest>() {
            tracing::debug!(uri = %uri, "granted WebKitGTK notification permission request");
            request.allow();
            return true;
        }

        // WebKitGTK 2.42+ emits `WebKitClipboardPermissionRequest` for async clipboard reads.
        if request.type_().name() == "WebKitClipboardPermissionRequest" {
            request.allow();
            return true;
        }

        tracing::debug!(
            request_type = %request.type_().name(),
            uri = %uri,
            "denied non-media WebKitGTK permission request"
        );
        request.deny();
        true
    });
}

fn run_desktop_gui() -> Result<(), Box<dyn std::error::Error>> {
    let data_root = default_app_data_dir();
    let web_root = resolve_web_dist_dir()?;

    let event_loop = EventLoopBuilder::<DesktopUserEvent>::with_user_event().build();
    let backend = spawn_embedded_backend(data_root, web_root, event_loop.create_proxy())?;

    let allowed_ui_origin = backend.ui_url.trim_end_matches('/').to_string();
    let bootstrap_json = serde_json::to_string(&backend.bootstrap)?;
    let origin_json = serde_json::to_string(&allowed_ui_origin)?;
    // Strictly guard master IPC token injection so `about:blank`, `blob:`, or subframes NEVER receive it!
    let init_script = format!(
        "(function(){{if(window.top===window&&window.location&&window.location.origin==={origin_json}){{Object.defineProperty(window,'__RUNE_DESKTOP_IPC__',{{value:Object.freeze({bootstrap_json}),configurable:false,writable:false}});}}}})();"
    );

    #[cfg(target_os = "macos")]
    let _menu = init_macos_menu();
    #[cfg(target_os = "macos")]
    let mut app_nap_token = begin_macos_no_app_nap_activity();

    let window = WindowBuilder::new()
        .with_title("Rune")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .with_theme(Some(Theme::Dark))
        .build(&event_loop)?;

    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    let linux_allowed_origin = allowed_ui_origin.clone();

    let webview_builder = WebViewBuilder::new()
        .with_background_color((0, 0, 0, 255))
        .with_autoplay(true)
        .with_clipboard(true)
        .with_devtools(cfg!(debug_assertions))
        .with_initialization_script(&init_script)
        .with_navigation_handler(move |url| {
            // Strictly prevent dropped files (`file://`), `data:`, `blob:`, or untrusted origins from
            // navigating the desktop WebView away from the embedded Rune SPA.
            is_allowed_ui_url(&url, &allowed_ui_origin)
        })
        .with_new_window_req_handler(|url| {
            open_safe_external_url(&url);
            false
        });

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let webview = webview_builder.with_url(&backend.ui_url).build(&window)?;

    #[cfg(target_os = "macos")]
    configure_macos_webview_runtime(&webview);

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or("failed to obtain GTK container for webview")?;
        let wv = webview_builder.build_gtk(vbox)?;
        // Configure WebKitGTK media/WebRTC settings and `permission-request` handler BEFORE
        // loading the SPA so initial device enumeration and `getUserMedia` never race defaults.
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        configure_linux_webview_runtime(&wv, linux_allowed_origin);
        wv.load_url(&backend.ui_url)?;
        wv
    };

    let mut backend = Some(backend);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _ = &webview;

        match event {
            Event::UserEvent(DesktopUserEvent::ShutdownForUpdate(ver)) => {
                tracing::info!(version = %ver, "closing Rune desktop for atomic update apply");
                #[cfg(target_os = "macos")]
                end_macos_no_app_nap_activity(app_nap_token.take());
                if let Some(mut b) = backend.take() {
                    b.shutdown();
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                #[cfg(target_os = "macos")]
                end_macos_no_app_nap_activity(app_nap_token.take());
                if let Some(mut b) = backend.take() {
                    b.shutdown();
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => {
                #[cfg(target_os = "macos")]
                end_macos_no_app_nap_activity(app_nap_token.take());
                if let Some(mut b) = backend.take() {
                    b.shutdown();
                }
            }
            _ => {}
        }
    });
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // Filter macOS LaunchServices `-psn_*` argument when launched from Finder / .app bundle.
    let raw_args: Vec<String> = std::env::args()
        .enumerate()
        .filter(|(idx, arg)| *idx == 0 || !arg.starts_with("-psn_"))
        .map(|(_, arg)| arg)
        .collect();

    if let Some(sub) = raw_args.get(1).map(|s| s.as_str()) {
        match sub {
            "daemon" => {
                let mut forwarded = vec!["rune-daemon".to_string()];
                forwarded.extend_from_slice(&raw_args[2..]);
                if let Err(err) = run_headless_daemon(forwarded) {
                    eprintln!("rune daemon error: {err}");
                    std::process::exit(1);
                }
                return;
            }
            "node" => {
                let mut forwarded = vec!["rune-node".to_string()];
                forwarded.extend_from_slice(&raw_args[2..]);
                if let Err(err) = run_headless_node(forwarded) {
                    eprintln!("rune node error: {err}");
                    std::process::exit(1);
                }
                return;
            }
            "apply-update" => {
                let mut forwarded = vec!["rune-apply-update".to_string()];
                forwarded.extend_from_slice(&raw_args[2..]);
                if let Err(err) = run_apply_update_cmd(forwarded) {
                    eprintln!("rune apply-update error: {err}");
                    std::process::exit(1);
                }
                return;
            }
            "sign-release" => {
                let mut forwarded = vec!["rune-sign-release".to_string()];
                forwarded.extend_from_slice(&raw_args[2..]);
                if let Err(err) = run_sign_release_cmd(forwarded) {
                    eprintln!("rune sign-release error: {err}");
                    std::process::exit(1);
                }
                return;
            }
            "--version" | "-V" => {
                println!("rune {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!(
                    "Rune {} — decentralized E2EE messenger\n\nUSAGE:\n  rune                       Launch native desktop GUI\n  rune daemon [OPTIONS]      Run local headless daemon\n  rune node <COMMAND>        Run headless relay/storage node\n  rune sign-release [OPTS]   Sign latest.json release manifest offline\n  rune apply-update [OPTS]   Internal atomic update helper",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            _ => {}
        }
    }

    if let Err(err) = run_desktop_gui() {
        eprintln!("rune desktop error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::is_allowed_ui_url;

    #[test]
    fn allowed_ui_url_enforces_exact_origin_boundary() {
        let origin = "http://127.0.0.1:43210";
        assert!(is_allowed_ui_url("http://127.0.0.1:43210", origin));
        assert!(is_allowed_ui_url("http://127.0.0.1:43210/", origin));
        assert!(is_allowed_ui_url("http://127.0.0.1:43210/index.html?v=1", origin));
        assert!(is_allowed_ui_url("http://127.0.0.1:43210?tab=voice", origin));
        assert!(is_allowed_ui_url("http://127.0.0.1:43210#room", origin));

        assert!(!is_allowed_ui_url("http://127.0.0.1:432100/", origin));
        assert!(!is_allowed_ui_url("http://127.0.0.1:43210.evil.example/", origin));
        assert!(!is_allowed_ui_url("https://evil.example/", origin));
        assert!(!is_allowed_ui_url("file:///etc/passwd", origin));
        assert!(!is_allowed_ui_url("", origin));
    }
}
