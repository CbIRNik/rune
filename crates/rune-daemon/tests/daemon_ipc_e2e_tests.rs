use std::{net::SocketAddr, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use rune_core::{guild::ROLE_ID_MEMBER, lock::KdfParams};
use rune_daemon::{
    engine::DaemonEngine,
    ipc::{
        IpcConfig, IpcState, bind_loopback_tcp, build_ipc_router, generate_and_save_ipc_token,
    },
    storage::DaemonStorage,
};
use rune_node::{
    api::build_router as build_node_router,
    config::NodeConfig,
    keys::NodeKeyPair,
    service::NodeService,
    storage::NodeStorage,
};
use rune_proto::{
    ClientCommand, DaemonEvent, HistoryVisibility, IPC_PROTOCOL_VERSION, JoinPolicy, NodeEndpoint,
    PrivacyLevel, SidebarItemRef,
};
use tempfile::TempDir;
use tokio::sync::Mutex;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message as TungMsg, client::IntoClientRequest, http::HeaderValue},
};

struct LiveIpcDaemon {
    addr: SocketAddr,
    token: String,
    token_path: std::path::PathBuf,
    handle: tokio::task::JoinHandle<()>,
}

async fn spawn_ipc_daemon(dir: &TempDir, name: &str) -> LiveIpcDaemon {
    let sub = dir.path().join(name);
    std::fs::create_dir_all(&sub).unwrap();
    let db_path = sub.join("daemon.db");
    let token_path = sub.join("ipc.token");

    let storage = DaemonStorage::open(&db_path).await.unwrap();
    let token = generate_and_save_ipc_token(&token_path).unwrap();
    let engine = Arc::new(Mutex::new(DaemonEngine::new(
        storage,
        KdfParams::fast_for_tests(),
        Some("127.0.0.1:0".parse().unwrap()),
    )));

    let (listener, addr) = bind_loopback_tcp(0).await.unwrap();
    let cfg = IpcConfig::default_for_port(addr.port(), vec![]);
    let state = IpcState::new(engine, token.clone(), cfg);
    let app = build_ipc_router(state);

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    LiveIpcDaemon {
        addr,
        token: token.to_string(),
        token_path,
        handle,
    }
}

async fn spawn_node(dir: &TempDir) -> (NodeEndpoint, tokio::task::JoinHandle<()>) {
    let cfg = NodeConfig::public_preset(dir.path().to_path_buf(), None);
    let kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let node_id = kp.node_id();
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let svc = NodeService::new(cfg, kp, storage);
    let app = build_node_router(svc);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        NodeEndpoint {
            node_id,
            relay_url: None,
            api_url: Some(format!("http://{addr}")),
            direct_addrs: vec![],
        },
        handle,
    )
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_ws(addr: SocketAddr, token: &str, origin: Option<&str>) -> WsStream {
    let mut req = format!("ws://{addr}/v1/ws").into_client_request().unwrap();
    req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    if let Some(o) = origin {
        req.headers_mut()
            .insert("Origin", HeaderValue::from_str(o).unwrap());
    }
    let (stream, _) = connect_async(req).await.unwrap();
    stream
}

async fn send_cmd(ws: &mut WsStream, cmd: &ClientCommand) {
    let json = serde_json::to_string(cmd).unwrap();
    ws.send(TungMsg::Text(json.into())).await.unwrap();
}

async fn recv_event(ws: &mut WsStream) -> DaemonEvent {
    let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
        .await
        .expect("timed out waiting for WS event")
        .expect("WS closed unexpectedly")
        .expect("WS read error");
    match msg {
        TungMsg::Text(txt) => serde_json::from_str(&txt).unwrap(),
        other => panic!("expected Text WS frame, got {other:?}"),
    }
}

async fn recv_until<F, T>(ws: &mut WsStream, mut pred: F) -> T
where
    F: FnMut(DaemonEvent) -> Option<T>,
{
    for _ in 0..16 {
        let ev = recv_event(ws).await;
        if let Some(found) = pred(ev) {
            return found;
        }
    }
    panic!("did not receive expected DaemonEvent within 16 frames");
}

#[tokio::test]
async fn ipc_security_guards_cswsh_dns_rebinding_bearer_token_and_uds() {
    let tmp = TempDir::new().unwrap();
    let d = spawn_ipc_daemon(&tmp, "sec").await;
    let base = format!("http://{}", d.addr);
    let http = Client::new();

    // 1. Token file MUST exist with strict 0600 permissions on Unix and be 64 hex chars (32 bytes).
    assert_eq!(d.token.len(), 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&d.token_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "ipc.token must have strict 0600 permissions");
    }

    // 2. Missing or wrong Bearer token -> 401 Unauthorized.
    assert_eq!(
        http.get(format!("{base}/v1/health")).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.get(format!("{base}/v1/health"))
            .header("Authorization", "Bearer deadbeef")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // 3. CSWSH / Evil Origin rejected with 403 Forbidden even WITH valid Bearer token!
    for evil_origin in [
        "https://evil.example",
        "http://localhost.evil.com:5173",
        "http://127.0.0.1:5173.evil.com",
        "null",
    ] {
        assert_eq!(
            http.get(format!("{base}/v1/health"))
                .header("Authorization", format!("Bearer {}", d.token))
                .header("Origin", evil_origin)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN,
            "origin {evil_origin} must be blocked"
        );

        let mut ws_req = format!("ws://{}/v1/ws", d.addr).into_client_request().unwrap();
        ws_req.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {}", d.token)).unwrap(),
        );
        ws_req
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(evil_origin).unwrap());
        assert!(
            connect_async(ws_req).await.is_err(),
            "WS with evil origin {evil_origin} must fail handshake"
        );
    }

    // 4. DNS Rebinding guard: non-loopback Host header rejected with 403 Forbidden!
    assert_eq!(
        http.get(format!("{base}/v1/health"))
            .header("Host", format!("attacker.example:{}", d.addr.port()))
            .header("Authorization", format!("Bearer {}", d.token))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 5. Allowed dev Origin + valid Bearer token -> 200 OK with exact CORS header (never '*').
    let ok_resp = http
        .get(format!("{base}/v1/health"))
        .header("Authorization", format!("Bearer {}", d.token))
        .header("Origin", "http://localhost:5173")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert_eq!(
        ok_resp.headers().get("access-control-allow-origin").unwrap(),
        "http://localhost:5173"
    );

    // 6. Browser WebSocket subprotocol auth (`Sec-WebSocket-Protocol: rune-ipc.v1, rune-bearer.<tok>`)
    //    must negotiate ONLY `rune-ipc.v1` and NEVER echo the token back!
    let mut subproto_req = format!("ws://{}/v1/ws", d.addr).into_client_request().unwrap();
    subproto_req
        .headers_mut()
        .insert("Origin", HeaderValue::from_static("http://localhost:5173"));
    subproto_req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&format!("rune-ipc.v1, rune-bearer.{}", d.token)).unwrap(),
    );
    let (mut sp_ws, sp_resp) = connect_async(subproto_req).await.unwrap();
    assert_eq!(
        sp_resp.headers().get("sec-websocket-protocol").unwrap(),
        "rune-ipc.v1"
    );
    // Sending non-Handshake first must return `handshake_required` and close.
    send_cmd(&mut sp_ws, &ClientCommand::ListLocalProfiles).await;
    match recv_event(&mut sp_ws).await {
        DaemonEvent::Error { code, .. } => assert_eq!(code, "handshake_required"),
        other => panic!("expected handshake_required error, got {other:?}"),
    }

    // 7. Incompatible IPC_PROTOCOL_VERSION returns `HandshakeAck { compatible: false }` and closes.
    let mut bad_ver_ws = connect_ws(d.addr, &d.token, Some("http://localhost:5173")).await;
    send_cmd(
        &mut bad_ver_ws,
        &ClientCommand::Handshake {
            client_name: "old-ui".into(),
            ipc_version: 999,
        },
    )
    .await;
    match recv_event(&mut bad_ver_ws).await {
        DaemonEvent::HandshakeAck { compatible, .. } => assert!(!compatible),
        other => panic!("expected HandshakeAck(false), got {other:?}"),
    }

    // 2b. Security-before-parse on `POST /v1/command`: invalid JSON without auth returns 401 (not 400/422!),
    //     and invalid JSON with evil Origin returns 403!
    assert_eq!(
        http.post(format!("{base}/v1/command"))
            .header("Content-Type", "application/json")
            .body("{not valid json")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.post(format!("{base}/v1/command"))
            .header("Authorization", format!("Bearer {}", d.token))
            .header("Origin", "https://evil.example")
            .header("Content-Type", "application/json")
            .body("{not valid json")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Authenticated `POST /v1/command` executes cleanly.
    let cmd_resp = http
        .post(format!("{base}/v1/command"))
        .header("Authorization", format!("Bearer {}", d.token))
        .header("Origin", "http://localhost:5173")
        .json(&ClientCommand::ListLocalProfiles)
        .send()
        .await
        .unwrap();
    assert_eq!(cmd_resp.status(), StatusCode::OK);
    let cmd_events: Vec<DaemonEvent> = cmd_resp.json().await.unwrap();
    assert_eq!(
        cmd_events,
        vec![DaemonEvent::LocalProfiles { profiles: vec![] }]
    );

    // 8. Unix Domain Socket listener sets strict 0600 permissions and refuses to overwrite regular files!
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let uds_path = tmp.path().join("daemon.sock");
        let (_uds_listener, bound_path) = rune_daemon::ipc::bind_uds_0600(&uds_path).unwrap();
        let mode = std::fs::metadata(&bound_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "UDS socket must have strict 0600 permissions");

        let regular_file = tmp.path().join("do-not-overwrite.txt");
        std::fs::write(&regular_file, b"important").unwrap();
        assert!(rune_daemon::ipc::bind_uds_0600(&regular_file).is_err());
        assert_eq!(std::fs::read(&regular_file).unwrap(), b"important");
    }

    d.handle.abort();
}

#[tokio::test]
async fn full_backend_e2e_over_websocket_ipc_two_daemons_one_node() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let (node_ep, node_task) = spawn_node(&node_dir).await;
    let alice_ipc = spawn_ipc_daemon(&daemons_dir, "alice").await;
    let bob_ipc = spawn_ipc_daemon(&daemons_dir, "bob").await;

    let http = Client::new();
    let mut alice_ws = connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws = connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    // 1. Handshake on both daemons verifying IPC_PROTOCOL_VERSION.
    for (ws, name) in [(&mut alice_ws, "alice-web"), (&mut bob_ws, "bob-gpui")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        match recv_event(ws).await {
            DaemonEvent::HandshakeAck {
                ipc_version,
                compatible,
                ..
            } => {
                assert_eq!(ipc_version, IPC_PROTOCOL_VERSION);
                assert!(compatible);
            }
            other => panic!("expected HandshakeAck, got {other:?}"),
        }
    }

    // 2. Create accounts over WS IPC.
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "alice-ipc-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated {
            rune_id, mnemonic, ..
        } => {
            assert_eq!(mnemonic.split_whitespace().count(), 12);
            Some(rune_id)
        }
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "bob-ipc-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    // Configure Secret layers on both daemons.
    send_cmd(
        &mut alice_ws,
        &ClientCommand::ConfigureSecretLayer {
            secret_password: "alice-pin".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::ConfigureSecretLayer {
            secret_password: "bob-pin".into(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    // 3. Exchange Contact Runes & P2P EndpointAddrs via authenticated IPC.
    let alice_health: serde_json::Value = http
        .get(format!("http://{}/v1/health", alice_ipc.addr))
        .header("Authorization", format!("Bearer {}", alice_ipc.token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_health: serde_json::Value = http
        .get(format!("http://{}/v1/health", bob_ipc.addr))
        .header("Authorization", format!("Bearer {}", bob_ipc.token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_p2p_json = serde_json::to_string(&alice_health["p2p_addr"]).unwrap();
    let bob_p2p_json = serde_json::to_string(&bob_health["p2p_addr"]).unwrap();

    send_cmd(
        &mut alice_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let alice_rune = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let bob_rune = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    // Import each other's Contact Runes.
    send_cmd(&mut alice_ws, &ClientCommand::ImportRuneLink { link: bob_rune }).await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(&mut bob_ws, &ClientCommand::ImportRuneLink { link: alice_rune }).await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    // Explicitly opt out of relay-only IP hiding for this direct-iroh P2P test
    // (`RegisterPeerAddr` must NEVER silently disable `hide_ip_relay_only`).
    for ws in [&mut alice_ws, &mut bob_ws] {
        send_cmd(
            ws,
            &ClientCommand::SaveClientPrefs {
                prefs_json: r#"{"hideIpViaRelay":false}"#.into(),
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::CommandOk { command } if command == "save_client_prefs")
                .then_some(())
        })
        .await;
    }

    send_cmd(
        &mut alice_ws,
        &ClientCommand::RegisterPeerAddr {
            peer: bob_id,
            endpoint_addr_json: bob_p2p_json,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::RegisterPeerAddr {
            peer: alice_id,
            endpoint_addr_json: alice_p2p_json,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    // 4. v1.1 1-Click DM Sub-chat Creation & Unilateral 1-Click Downgrade over WebSocket IPC:
    //    - Alice creates a `Secret` sub-chat in 1 click -> BOTH Alice & Bob immediately get `DmChatCreated`!
    //    - Locking Secret layer blocks downgrading `Secret -> Shadow`.
    //    - Unlocking Secret allows Alice to unilaterally downgrade `Secret -> Shadow` in 1 click!
    //    - Raising `Shadow -> Secret` is REJECTED (`invalid_chat_privacy_transition`).
    //    - Unilateral downgrade `Shadow -> Common` updates BOTH sides!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::Secret,
            title: Some("Secret Subchat".into()),
            primary_node: None,
        },
    )
    .await;
    let secret_chat_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::DmChatCreated {
            chat_id,
            chat_level: PrivacyLevel::Secret,
            ..
        } => Some(chat_id),
        _ => None,
    })
    .await;

    tokio::time::sleep(Duration::from_millis(80)).await;
    send_cmd(&mut bob_ws, &ClientCommand::DrainP2pInbox).await;
    let bob_chat_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::DmChatCreated {
            chat_id,
            peer,
            chat_level: PrivacyLevel::Secret,
            ..
        } if peer == alice_id => Some(chat_id),
        _ => None,
    })
    .await;
    assert_eq!(bob_chat_id, secret_chat_id);

    // Locking Secret layer blocks downgrading out of Secret.
    send_cmd(&mut alice_ws, &ClientCommand::LockSecretLayer).await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::DowngradeDmChat {
            chat_id: secret_chat_id,
            peer: bob_id,
            new_level: PrivacyLevel::Shadow,
        },
    )
    .await;
    let err_code = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::Error { code, .. } => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(err_code, "secret_layer_locked");

    send_cmd(
        &mut alice_ws,
        &ClientCommand::UnlockSecretLayer {
            secret_password: "alice-pin".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    // Unilateral 1-click downgrade Secret -> Shadow!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::DowngradeDmChat {
            chat_id: secret_chat_id,
            peer: bob_id,
            new_level: PrivacyLevel::Shadow,
        },
    )
    .await;
    let alice_shadow = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ChatPrivacyChanged {
            chat_id: Some(cid),
            new_level,
            ..
        } if cid == secret_chat_id => Some(new_level),
        _ => None,
    })
    .await;
    assert_eq!(alice_shadow, PrivacyLevel::Shadow);

    tokio::time::sleep(Duration::from_millis(80)).await;
    send_cmd(&mut bob_ws, &ClientCommand::DrainP2pInbox).await;
    let bob_shadow = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::ChatPrivacyChanged {
            chat_id: Some(cid),
            new_level,
            ..
        } if cid == secret_chat_id => Some(new_level),
        _ => None,
    })
    .await;
    assert_eq!(bob_shadow, PrivacyLevel::Shadow);

    // Raising Shadow -> Secret MUST be rejected!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::DowngradeDmChat {
            chat_id: secret_chat_id,
            peer: bob_id,
            new_level: PrivacyLevel::Secret,
        },
    )
    .await;
    let raise_err = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::Error { code, .. } => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(raise_err, "invalid_chat_privacy_transition");

    // Unilateral 1-click downgrade Shadow -> Common!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::DowngradeDmChat {
            chat_id: secret_chat_id,
            peer: bob_id,
            new_level: PrivacyLevel::Common,
        },
    )
    .await;
    let lowered_common = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ChatPrivacyChanged {
            chat_id: Some(cid),
            new_level,
            ..
        } if cid == secret_chat_id => Some(new_level),
        _ => None,
    })
    .await;
    assert_eq!(lowered_common, PrivacyLevel::Common);

    // Pin & Rename the DM sub-chat locally + UpdateProfile + JoinVoice/LeaveVoice over IPC!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::PinItem {
            item: SidebarItemRef::DmChat {
                chat_id: secret_chat_id,
            },
            pinned: true,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::UpdateProfile {
            display_name: "Alice IPC".into(),
            bio: "Online".into(),
            publish_to_nodes: vec![node_ep.clone()],
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::ProfileUpdated { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::JoinVoice {
            room_id: "ipc-voice-1".into(),
            muted: false,
            deafened: false,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::VoiceStateUpdated { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::LeaveVoice {
            room_id: "ipc-voice-1".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::VoiceStateUpdated { .. }).then_some(())).await;

    // 5. Full E2EE Guild lifecycle over WebSocket IPC:
    //    KeyPackage -> CreateGuild -> InviteMember -> SyncMailbox -> JoinGuildWelcome -> Send/Edit/Delete!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::PublishKeyPackage {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGuild {
            name: "IPC Guild".into(),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            auto_failover: false,
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
        },
    )
    .await;
    let (guild_id, chan_id) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::GuildCreated {
            guild_id,
            default_channel_id,
        } => Some((guild_id, default_channel_id)),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::InviteMember {
            guild_id,
            member: bob_id,
            role_id: ROLE_ID_MEMBER,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let (w_gid, w_node, w_bytes) = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::GuildWelcomeReceived {
            guild_id,
            primary_node,
            welcome_bytes,
            ..
        } => Some((guild_id, primary_node, welcome_bytes)),
        _ => None,
    })
    .await;
    assert_eq!(w_gid, guild_id);

    send_cmd(
        &mut bob_ws,
        &ClientCommand::JoinGuildWelcome {
            guild_id: w_gid,
            primary_node: w_node,
            welcome_bytes: w_bytes,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::GuildJoined { .. }).then_some(())).await;

    // Alice sends E2EE guild message -> Bob syncs and receives decrypted event over WS!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendGuildMessage {
            guild_id,
            channel_id: chan_id,
            body: "Привет через WebSocket IPC!".into(),
            reply_to: None,
            mentions: vec![],
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let sent_msg_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageReceived { msg_id, body, .. } => {
            assert_eq!(body, "Привет через WebSocket IPC!");
            Some(msg_id)
        }
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncGuild {
            guild_id,
            after_seq: 0,
        },
    )
    .await;
    let bob_got_text = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived { body, .. } => Some(body),
        _ => None,
    })
    .await;
    assert_eq!(bob_got_text, "Привет через WebSocket IPC!");

    // Alice edits message -> Bob receives MessageEdited event!
    let scope_id = format!("guild:{}", guild_id.0);
    send_cmd(
        &mut alice_ws,
        &ClientCommand::EditMessage {
            scope_id: scope_id.clone(),
            channel_id: chan_id,
            target_msg_id: sent_msg_id,
            new_body: "Привет через WS IPC (edited)".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncGuild {
            guild_id,
            after_seq: 2,
        },
    )
    .await;
    let edited_body = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageEdited { new_body, .. } => Some(new_body),
        _ => None,
    })
    .await;
    assert_eq!(edited_body, "Привет через WS IPC (edited)");

    // 6. Direct P2P `Secret` & `SuperSecret` DM + `BurnForBoth` + SearchMessages over WebSocket IPC!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SearchMessages {
            query: "WS IPC".into(),
            include_secret: false,
            limit: 10,
        },
    )
    .await;
    let search_count = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::SearchResults { hits } => Some(hits.len()),
        _ => None,
    })
    .await;
    assert_eq!(search_count, 1);

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: None,
            privacy_level: PrivacyLevel::SuperSecret,
            body: "RAM-only IPC SuperSecret".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::MessageReceived { .. }).then_some(())).await;

    tokio::time::sleep(Duration::from_millis(80)).await;
    send_cmd(&mut bob_ws, &ClientCommand::DrainP2pInbox).await;
    let ss_body = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            privacy_level: PrivacyLevel::SuperSecret,
            body,
            ..
        } => Some(body),
        _ => None,
    })
    .await;
    assert_eq!(ss_body, "RAM-only IPC SuperSecret");

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CloseSuperSecretSession {
            peer: bob_id,
            burn_for_both: true,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::SuperSecretBurned { .. }).then_some(())).await;

    tokio::time::sleep(Duration::from_millis(80)).await;
    send_cmd(&mut bob_ws, &ClientCommand::DrainP2pInbox).await;
    let burned_peer = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::SuperSecretBurned { peer } => Some(peer),
        _ => None,
    })
    .await;
    assert_eq!(burned_peer, alice_id);

    // 7. Workspace hydration (`GetWorkspaceSnapshot`, `ListMessages`, `ExportProfileBackup`) over IPC!
    send_cmd(&mut alice_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap.rune_id, alice_id);
    assert_eq!(snap.display_name, "Alice IPC");
    assert_eq!(snap.guilds.len(), 1);
    assert_eq!(snap.guilds[0].name, "IPC Guild");
    assert!(snap.secret_layer_configured);
    assert!(snap.secret_layer_unlocked);

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ListMessages {
            scope_id: scope_id.clone(),
            channel_id: chan_id,
            include_secret: false,
            limit: None,
            before_ts: None,
        },
    )
    .await;
    let history = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageHistory { messages, .. } => Some(messages),
        _ => None,
    })
    .await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].body, "Привет через WS IPC (edited)");

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ExportProfileBackup {
            backup_password: "backup-secret-pass".into(),
        },
    )
    .await;
    let (backup_filename, backup_b64) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ProfileBackupExported {
            filename,
            bytes_b64,
        } => Some((filename, bytes_b64)),
        _ => None,
    })
    .await;
    assert!(backup_filename.ends_with(".rune-profile"));
    assert!(!backup_b64.is_empty());

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn private_node_dm_group_and_node_management_over_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let node_dir = tempfile::tempdir().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;

    let alice_ipc = spawn_ipc_daemon(&dir, "alice-priv").await;
    let bob_ipc = spawn_ipc_daemon(&dir, "bob-priv").await;

    let mut alice_ws = connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws = connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-priv"), (&mut bob_ws, "bob-priv")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())).await;
    }

    // 1. Create accounts for Alice & Bob (NO P2P address exchange — pure shared private node!)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice Private".into(),
            local_password: "alice-pass-1".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob Private".into(),
            local_password: "bob-pass-1".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    // 2. Connect private node on both Alice and Bob, check live NodeInfo, and test SetPrimaryNode / RemoveKnownNode
    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CheckNodeInfo {
            node: node_ep.clone(),
        },
    )
    .await;
    let (reachable, rune_link) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::NodeInfo {
            node_id,
            reachable,
            rune_link,
            ..
        } if node_id == node_ep.node_id => Some((reachable, rune_link)),
        _ => None,
    })
    .await;
    assert!(reachable);
    assert!(rune_link.starts_with("rune://node/"));

    // Bob connects the exact same private node via its rune://node/... link!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::ImportRuneLink { link: rune_link },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    // Add a dummy second node on Alice, switch primary, then remove it
    let dummy_node = NodeEndpoint {
        node_id: rune_proto::NodeId(rune_proto::PublicKeyBytes([0x42; 32])),
        api_url: Some("http://10.99.99.99:8443".into()),
        direct_addrs: vec![],
        relay_url: None,
    };
    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: dummy_node.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SetPrimaryNode {
            node_id: node_ep.node_id,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::RemoveKnownNode {
            node_id: dummy_node.node_id,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    send_cmd(&mut alice_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap.social_graph.known_nodes.len(), 1);
    assert_eq!(snap.social_graph.known_nodes[0].node_id, node_ep.node_id);

    // 3. Exchange personal runes (with NO P2P addresses registered!) + Bob publishes KeyPackages on private node
    send_cmd(
        &mut alice_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let alice_rune = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let bob_rune = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::ImportRuneLink { link: bob_rune }).await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;
    send_cmd(&mut bob_ws, &ClientCommand::ImportRuneLink { link: alice_rune }).await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;

    for _ in 0..2 {
        send_cmd(
            &mut bob_ws,
            &ClientCommand::PublishKeyPackage {
                node: node_ep.clone(),
            },
        )
        .await;
        let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;
    }

    // 4. Alice creates a Common DM explicitly on the private node and sends a message -> Bob receives via SyncMailbox!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::Common,
            title: Some("Private Node DM".into()),
            primary_node: Some(node_ep.clone()),
        },
    )
    .await;
    let dm_chat_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::DmChatCreated { chat_id, .. } => Some(chat_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(dm_chat_id),
            privacy_level: PrivacyLevel::Common,
            body: "Hello over private node DM!".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::MessageReceived { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let bob_dm = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived { sender, body, .. } if sender == alice_id => Some(body),
        _ => None,
    })
    .await;
    assert_eq!(bob_dm, "Hello over private node DM!");

    // 5. Alice creates a Common Group on the private node and sends a message -> Bob receives via SyncMailbox!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGroup {
            name: "Private Node Squad".into(),
            members: vec![bob_id],
            chat_level: PrivacyLevel::Common,
            primary_node: Some(node_ep.clone()),
        },
    )
    .await;
    let group_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::GroupCreated { group_id, .. } => Some(group_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendGroupMessage {
            group_id,
            body: "Group message via private node!".into(),
            ttl_secs: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| matches!(ev, DaemonEvent::MessageReceived { .. }).then_some(())).await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let bob_grp_msg = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            scope_id,
            body,
            ..
        } if scope_id == format!("group:{}", group_id.0) => Some(body),
        _ => None,
    })
    .await;
    assert_eq!(bob_grp_msg, "Group message via private node!");

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn hybrid_auto_update_node_mirror_fallback_and_direct_p2p_peer_seeding() {
    use rune_updater::manifest::{
        DEFAULT_CHUNK_SIZE, ReleaseManifest, TrustedReleaseKey, compute_artifact_metadata,
        current_platform_artifact_keys, parse_signing_key_hex,
    };

    // 1. Ephemeral offline Ed25519 release signing keypair
    let sk_hex = "77".repeat(32);
    let sk = parse_signing_key_hex(&sk_hex).unwrap();
    let vk_hex = hex::encode(sk.verifying_key().to_bytes());
    let trusted_key = TrustedReleaseKey::from_hex("test-release-key", &vk_hex).unwrap();

    // 2. Create a 600 KiB multi-chunk (3 x 256 KiB) release artifact for the current OS/arch
    let work_dir = TempDir::new().unwrap();
    let payload: Vec<u8> = (0usize..(600 * 1024))
        .map(|i: usize| ((i.wrapping_mul(31).wrapping_add(17)) % 251) as u8)
        .collect();
    let artifact_file = work_dir.path().join("Rune-9.9.0-test.bin");
    std::fs::write(&artifact_file, &payload).unwrap();

    let platform_key = current_platform_artifact_keys()[0].to_string();
    // Point the HTTPS URL to an unreachable local port so hybrid mode MUST fall back to P2P!
    let art_meta = compute_artifact_metadata(
        &artifact_file,
        "http://127.0.0.1:1/unreachable-github-cdn/Rune-9.9.0-test.bin".into(),
        DEFAULT_CHUNK_SIZE,
    )
    .unwrap();
    assert_eq!(art_meta.chunk_hashes.len(), 3);

    let mut artifacts = std::collections::BTreeMap::new();
    artifacts.insert(platform_key.clone(), art_meta.clone());
    let mut manifest = ReleaseManifest {
        version: "9.9.0".into(),
        min_protocol_version: 1,
        published_at: "2026-12-25T21:00:00Z".into(),
        changelog: "Hybrid GitHub + P2P auto-update E2E verification".into(),
        artifacts,
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    manifest
        .sign(&sk, Some(trusted_key.key_id.clone()))
        .unwrap();

    // 3. Start a `rune-node` with `mirror_releases = true` and seed the signed manifest + artifact!
    let node_dir = TempDir::new().unwrap();
    let mut node_cfg = NodeConfig::public_preset(node_dir.path().to_path_buf(), None);
    node_cfg.node.mirror_releases = true;
    let node_kp = NodeKeyPair::load_or_generate(&node_cfg.key_path()).unwrap();
    let node_id = node_kp.node_id();
    let node_storage = NodeStorage::open(&node_cfg.db_path(), &node_cfg.blobs_dir())
        .await
        .unwrap();
    let node_svc = NodeService::new(node_cfg, node_kp, node_storage)
        .with_trusted_release_keys(vec![trusted_key.clone()]);
    node_svc.put_release_manifest(manifest.clone()).unwrap();
    node_svc
        .put_release_artifact(&art_meta.blake3, &payload)
        .unwrap();
    let node_app = build_node_router(node_svc);
    let node_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node_addr = node_listener.local_addr().unwrap();
    let node_task = tokio::spawn(async move {
        let _ = axum::serve(node_listener, node_app).await;
    });
    let node_ep = NodeEndpoint {
        node_id,
        relay_url: None,
        api_url: Some(format!("http://{node_addr}")),
        direct_addrs: vec![],
    };

    // 4. Spawn Alice & Bob daemons with isolated update caches + trusted test key
    let spawn_custom_ipc = |dir: &TempDir, name: &str, trusted: TrustedReleaseKey| {
        let sub = dir.path().join(name);
        let cache_dir = sub.join("updates-cache");
        async move {
            std::fs::create_dir_all(&sub).unwrap();
            let db_path = sub.join("daemon.db");
            let token_path = sub.join("ipc.token");
            let storage = DaemonStorage::open(&db_path).await.unwrap();
            let token = generate_and_save_ipc_token(&token_path).unwrap();
            let mut raw_engine = DaemonEngine::new(
                storage,
                KdfParams::fast_for_tests(),
                Some("127.0.0.1:0".parse().unwrap()),
            );
            raw_engine.updater_mut().set_cache_dir(cache_dir).unwrap();
            raw_engine.updater_mut().set_trusted_keys(vec![trusted]);
            raw_engine
                .updater_mut()
                .set_current_version("0.1.1".into());
            let engine = Arc::new(Mutex::new(raw_engine));
            let (listener, addr) = bind_loopback_tcp(0).await.unwrap();
            let cfg = IpcConfig::default_for_port(addr.port(), vec![]);
            let app = build_ipc_router(IpcState::new(engine, token.clone(), cfg));
            let handle = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            LiveIpcDaemon {
                addr,
                token: token.to_string(),
                token_path,
                handle,
            }
        }
    };

    let daemons_dir = TempDir::new().unwrap();
    let alice_ipc = spawn_custom_ipc(&daemons_dir, "alice-upd", trusted_key.clone()).await;
    let bob_ipc = spawn_custom_ipc(&daemons_dir, "bob-upd", trusted_key.clone()).await;

    let mut alice_ws =
        connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws =
        connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-upd"), (&mut bob_ws, "bob-upd")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    // Create accounts so both bind live `iroh` P2P endpoints
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice Seeder".into(),
            local_password: "alice-upd-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob P2P".into(),
            local_password: "bob-upd-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let _bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    // 5. Alice connects to the `mirror_releases = true` rune-node and uses `hybrid_github_first`.
    //    Even when HTTPS returns `200 OK` with an OLDER signed release (`9.8.0`), Alice MUST
    //    compare SemVer in parallel and discover + download the newer signed `9.9.0` from `node_mirror_p2p`!
    let mut older_manifest = manifest.clone();
    older_manifest.version = "9.8.0".into();
    older_manifest
        .sign(&sk, Some(trusted_key.key_id.clone()))
        .unwrap();
    let older_json = serde_json::to_string(&older_manifest).unwrap();
    let mock_gh_app = axum::Router::new().route(
        "/latest.json",
        axum::routing::get(move || {
            let body = older_json.clone();
            async move {
                (
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }
        }),
    );
    let mock_gh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_gh_addr = mock_gh_listener.local_addr().unwrap();
    let mock_gh_task = tokio::spawn(async move {
        let _ = axum::serve(mock_gh_listener, mock_gh_app).await;
    });

    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::UpdateUpdateSettings {
            mode: "hybrid_github_first".into(),
            auto_check: true,
            seed_updates_p2p: true,
            custom_manifest_url: Some(format!("http://{mock_gh_addr}/latest.json")),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::UpdateSettings { .. }).then_some(())
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::CheckForUpdates).await;
    let (a_ver, a_avail, a_ch) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::UpdateStatus {
            latest_version,
            update_available,
            source_channel,
            ..
        } => Some((latest_version, update_available, source_channel)),
        _ => None,
    })
    .await;
    assert_eq!(a_ver.as_deref(), Some("9.9.0"));
    assert!(a_avail);
    assert_eq!(a_ch.as_deref(), Some("node_mirror_p2p"));
    mock_gh_task.abort();

    send_cmd(&mut alice_ws, &ClientCommand::DownloadUpdate).await;
    let (a_dl, a_dl_ch, a_staged) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::UpdateStatus {
            downloaded,
            source_channel,
            staged_path,
            ..
        } if downloaded => Some((downloaded, source_channel, staged_path)),
        _ => None,
    })
    .await;
    assert!(a_dl);
    assert_eq!(a_dl_ch.as_deref(), Some("node_mirror_p2p"));
    assert_eq!(std::fs::read(a_staged.unwrap()).unwrap(), payload);

    // 6. Now Bob has ZERO nodes connected and sets `p2p_only` mode!
    //    Bob registers ONLY Alice's direct `iroh` P2P address and downloads v9.9.0 directly from Alice!
    send_cmd(&mut alice_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let alice_p2p_json = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => s.p2p_addr_json,
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::RegisterPeerAddr {
            peer: alice_id,
            endpoint_addr_json: alice_p2p_json,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::UpdateUpdateSettings {
            mode: "p2p_only".into(),
            auto_check: true,
            seed_updates_p2p: true,
            custom_manifest_url: None,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::UpdateSettings { .. }).then_some(())
    })
    .await;

    send_cmd(&mut bob_ws, &ClientCommand::CheckForUpdates).await;
    let (b_ver, b_avail, b_ch) = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::UpdateStatus {
            latest_version,
            update_available,
            source_channel,
            ..
        } => Some((latest_version, update_available, source_channel)),
        _ => None,
    })
    .await;
    assert_eq!(b_ver.as_deref(), Some("9.9.0"));
    assert!(b_avail);
    assert_eq!(b_ch.as_deref(), Some("peer_p2p"));

    send_cmd(&mut bob_ws, &ClientCommand::DownloadUpdate).await;
    let (b_dl, b_dl_ch, b_staged) = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::UpdateStatus {
            downloaded,
            source_channel,
            staged_path,
            ..
        } if downloaded => Some((downloaded, source_channel, staged_path)),
        _ => None,
    })
    .await;
    assert!(b_dl);
    assert_eq!(b_dl_ch.as_deref(), Some("peer_p2p"));
    assert_eq!(std::fs::read(b_staged.unwrap()).unwrap(), payload);

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn v013_ephemeral_relay_privacy_tiers_read_receipts_node_url_blobs_and_delete_chat() {
    use base64::Engine as _;
    use rune_daemon::ipc::DEFAULT_DM_CHANNEL_ID;
    use rune_proto::ReceiptStatus;

    let node_dir = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;
    let node_url = node_ep.api_url.clone().unwrap();

    let daemons_dir = TempDir::new().unwrap();
    let alice_ipc = spawn_ipc_daemon(&daemons_dir, "alice-v013").await;
    let bob_ipc = spawn_ipc_daemon(&daemons_dir, "bob-v013").await;

    let mut alice_ws =
        connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws =
        connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-v013"), (&mut bob_ws, "bob-v013")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    // 1. Create Alice & Bob accounts
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "alice-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "bob-pass".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let (bob_pid, bob_id) = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated {
            profile_id,
            rune_id,
            ..
        } => Some((profile_id, rune_id)),
        _ => None,
    })
    .await;

    // 2. Connect node using plain URL (`http://127.0.0.1:<port>`) without needing `rune://node/...`!
    for ws in [&mut alice_ws, &mut bob_ws] {
        send_cmd(
            ws,
            &ClientCommand::ConnectNodeUrl {
                address: node_url.clone(),
            },
        )
        .await;
        let (nid, reachable) = recv_until(ws, |ev| match ev {
            DaemonEvent::NodeInfo {
                node_id,
                reachable,
                error,
                ..
            } => {
                assert!(error.is_none());
                Some((node_id, reachable))
            }
            _ => None,
        })
        .await;
        assert_eq!(nid, node_ep.node_id);
        assert!(reachable);
    }

    // 3. Exchange contact runes WITHOUT manually calling `RegisterPeerAddr`!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let alice_rune = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let bob_rune = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::ImportRuneLink { link: bob_rune }).await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(&mut bob_ws, &ClientCommand::ImportRuneLink { link: alice_rune }).await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    // 4. SuperSecret MUST fail with `peer_offline` while Bob is locked/offline (disconnects his push WS)!
    send_cmd(&mut bob_ws, &ClientCommand::LockProfile).await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::ProfileLocked).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(80)).await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::SuperSecret,
            title: Some("Burn".into()),
            primary_node: None,
        },
    )
    .await;
    let ss_chat_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::DmChatCreated { chat_id, .. } => Some(chat_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(ss_chat_id),
            privacy_level: PrivacyLevel::SuperSecret,
            body: "should fail while offline".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let err_code = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::Error { code, .. } => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(err_code, "peer_offline");

    // 5. Bob unlocks & polls the RAM-only ephemeral relay -> Bob is now live online!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::UnlockProfile {
            profile_id: Some(bob_pid),
            password: "bob-pass".into(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::ProfileUnlocked { .. }).then_some(())
    })
    .await;
    send_cmd(
        &mut bob_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "poll_ephemeral_relay")
            .then_some(())
    })
    .await;

    // Now Alice sends a SuperSecret message -> succeeds over RAM-only relay!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(ss_chat_id),
            privacy_level: PrivacyLevel::SuperSecret,
            body: "ephemeral via RAM relay".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::MessageReceived { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    let bob_ss_body = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            privacy_level: PrivacyLevel::SuperSecret,
            body,
            ..
        } => Some(body),
        _ => None,
    })
    .await;
    assert_eq!(bob_ss_body, "ephemeral via RAM relay");

    // 6. Shadow chat + TTL (`expires_at`) + strict Read Receipt (`MarkRead` -> `ReceiptUpdated`)!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::Shadow,
            title: Some("Shadow Room".into()),
            primary_node: None,
        },
    )
    .await;
    let shadow_chat_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::DmChatCreated { chat_id, .. } => Some(chat_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(shadow_chat_id),
            privacy_level: PrivacyLevel::Shadow,
            body: "shadow ttl secret".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: Some(60),
        },
    )
    .await;
    let (shadow_msg_id, alice_exp) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            msg_id,
            expires_at,
            ..
        } => Some((msg_id, expires_at)),
        _ => None,
    })
    .await;
    assert!(alice_exp.is_some(), "TTL message must return expires_at");

    // Bob polls ephemeral relay and receives the Shadow TTL message
    send_cmd(
        &mut bob_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    let (bob_shadow_id, bob_exp) = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            msg_id,
            privacy_level: PrivacyLevel::Shadow,
            expires_at,
            ..
        } => Some((msg_id, expires_at)),
        _ => None,
    })
    .await;
    assert_eq!(bob_shadow_id, shadow_msg_id);
    assert!(bob_exp.is_some());

    // Alice polls both ephemeral relay & direct P2P inbox (auto-punched via PeerEndpointAnnounce!)
    // -> receives Delivered receipt (NOT Read yet!).
    send_cmd(
        &mut alice_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    send_cmd(&mut alice_ws, &ClientCommand::DrainP2pInbox).await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(
            ev,
            DaemonEvent::ReceiptUpdated {
                msg_id,
                status: ReceiptStatus::Delivered,
                ..
            } if msg_id == shadow_msg_id
        )
        .then_some(())
    })
    .await;

    // Bob explicitly opens chat -> sends `MarkRead` -> Alice receives `ReceiptStatus::Read` with remapped scope!
    let bob_scope = format!("dm:{}:{}", alice_id.0, shadow_chat_id.0);
    let alice_scope = format!("dm:{}:{}", bob_id.0, shadow_chat_id.0);
    send_cmd(
        &mut bob_ws,
        &ClientCommand::MarkRead {
            scope_id: bob_scope,
            peer: Some(alice_id),
            msg_id: shadow_msg_id,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    send_cmd(&mut alice_ws, &ClientCommand::DrainP2pInbox).await;
    let read_scope = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ReceiptUpdated {
            scope_id,
            msg_id,
            status: ReceiptStatus::Read,
            ..
        } if msg_id == shadow_msg_id => Some(scope_id),
        _ => None,
    })
    .await;
    assert_eq!(read_scope, alice_scope);

    // Verify `ListMessages` hydrates both `expires_at` and `receipt_status: Some(Read)`!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::ListMessages {
            scope_id: alice_scope.clone(),
            channel_id: DEFAULT_DM_CHANNEL_ID,
            include_secret: false,
            limit: None,
            before_ts: None,
        },
    )
    .await;
    let hist = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageHistory { messages, .. } => Some(messages),
        _ => None,
    })
    .await;
    assert_eq!(hist.len(), 1);
    assert!(hist[0].expires_at.is_some());
    assert_eq!(hist[0].receipt_status, Some(ReceiptStatus::Read));

    // 7. Encrypted file blob upload & download end-to-end!
    let file_bytes = b"Encrypted PDF / PNG payload for Rune v0.1.3!";
    send_cmd(
        &mut alice_ws,
        &ClientCommand::UploadFileBlob {
            node: Some(node_ep.clone()),
            guild_id: None,
            filename: "secret-doc.pdf".into(),
            mime_type: "application/pdf".into(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(file_bytes),
            p2p_only: false,
        },
    )
    .await;
    let blob_ref_json = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::FileBlobUploaded { blob_ref_json, .. } => Some(blob_ref_json),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::DownloadFileBlob {
            blob_ref_json,
            peer_owner: Some(alice_id),
        },
    )
    .await;
    let dl_b64 = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::FileBlobDownloaded {
            filename,
            data_b64,
            ..
        } => {
            assert_eq!(filename.as_deref(), Some("secret-doc.pdf"));
            Some(data_b64)
        }
        _ => None,
    })
    .await;
    let decrypted = base64::engine::general_purpose::STANDARD
        .decode(dl_b64)
        .unwrap();
    assert_eq!(decrypted.as_slice(), file_bytes);

    // 8. DeleteDmChat wipes local messages and removes the chat from WorkspaceSnapshot!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::DeleteDmChat {
            peer: bob_id,
            chat_id: Some(shadow_chat_id),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::DmChatDeleted { chat_id: Some(c), .. } if c == shadow_chat_id)
            .then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ListMessages {
            scope_id: alice_scope,
            channel_id: DEFAULT_DM_CHANNEL_ID,
            include_secret: false,
            limit: None,
            before_ts: None,
        },
    )
    .await;
    let hist_after_del = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageHistory { messages, .. } => Some(messages),
        _ => None,
    })
    .await;
    assert!(hist_after_del.is_empty());

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn v014_guild_config_chain_jump_live_voice_rooms_whispers_and_roles_e2e() {
    use rune_proto::{ChannelKind, RoleDef, RoleId, RolePermissions};

    let tmp = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&tmp).await;

    let alice_ipc = spawn_ipc_daemon(&tmp, "alice_v014").await;
    let bob_ipc = spawn_ipc_daemon(&tmp, "bob_v014").await;
    let charlie_ipc = spawn_ipc_daemon(&tmp, "charlie_v014").await;

    let mut alice_ws = connect_ws(alice_ipc.addr, &alice_ipc.token, None).await;
    let mut bob_ws = connect_ws(bob_ipc.addr, &bob_ipc.token, None).await;
    let mut charlie_ws = connect_ws(charlie_ipc.addr, &charlie_ipc.token, None).await;

    for ws in [&mut alice_ws, &mut bob_ws, &mut charlie_ws] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: "test-v014".into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    // 1. Create Alice, Bob, Charlie
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "pass-a".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "pass-b".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut charlie_ws,
        &ClientCommand::CreateAccount {
            display_name: "Charlie".into(),
            local_password: "pass-c".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let charlie_id = recv_until(&mut charlie_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    // Connect all 3 to the node and publish KeyPackages + UserProfileCards
    for (ws, name) in [
        (&mut alice_ws, "Alice"),
        (&mut bob_ws, "Bob"),
        (&mut charlie_ws, "Charlie"),
    ] {
        send_cmd(ws, &ClientCommand::AddKnownNode { node: node_ep.clone() }).await;
        let _ = recv_until(ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;
        send_cmd(ws, &ClientCommand::PublishKeyPackage { node: node_ep.clone() }).await;
        let _ = recv_until(ws, |ev| matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())).await;
        send_cmd(
            ws,
            &ClientCommand::UpdateProfile {
                display_name: name.into(),
                bio: format!("{name} bio"),
                publish_to_nodes: vec![node_ep.clone()],
            },
        )
        .await;
        let _ = recv_until(ws, |ev| matches!(ev, DaemonEvent::ProfileUpdated { .. }).then_some(())).await;
    }

    // 2. Alice creates a public guild & invites Bob and Charlie (v1 -> v2 -> v3)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGuild {
            name: "Runehall".into(),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            auto_failover: true,
            join_policy: JoinPolicy::Public,
            history_visibility: HistoryVisibility::Shared,
        },
    )
    .await;
    let (guild_id, default_ch_id) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::GuildCreated {
            guild_id,
            default_channel_id,
        } => Some((guild_id, default_channel_id)),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::InviteMember {
            guild_id,
            member: bob_id,
            role_id: ROLE_ID_MEMBER,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "invite_member").then_some(())
    })
    .await;

    // Bob receives welcome and joins at v2
    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let bob_welcome = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::GuildWelcomeReceived { welcome_bytes, .. } => Some(welcome_bytes),
        _ => None,
    })
    .await;
    send_cmd(
        &mut bob_ws,
        &ClientCommand::JoinGuildWelcome {
            guild_id,
            primary_node: node_ep.clone(),
            welcome_bytes: bob_welcome,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| matches!(ev, DaemonEvent::GuildJoined { .. }).then_some(())).await;

    // Alice invites Charlie (v3), then performs 5 MORE consecutive GuildConfig updates (v4..v8)
    // WITHOUT Bob syncing in between! (Reproduces the exact `expected version 3, got 8` bug!)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::InviteMember {
            guild_id,
            member: charlie_id,
            role_id: ROLE_ID_MEMBER,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "invite_member").then_some(())
    })
    .await;

    send_cmd(
        &mut charlie_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let charlie_welcome = recv_until(&mut charlie_ws, |ev| match ev {
        DaemonEvent::GuildWelcomeReceived { welcome_bytes, .. } => Some(welcome_bytes),
        _ => None,
    })
    .await;
    send_cmd(
        &mut charlie_ws,
        &ClientCommand::JoinGuildWelcome {
            guild_id,
            primary_node: node_ep.clone(),
            welcome_bytes: charlie_welcome,
        },
    )
    .await;
    let _ = recv_until(&mut charlie_ws, |ev| {
        matches!(ev, DaemonEvent::GuildJoined { .. }).then_some(())
    })
    .await;

    // v4: create Voice channel
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateChannel {
            guild_id,
            name: "Tavern Voice".into(),
            kind: ChannelKind::Voice,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "create_channel").then_some(())
    })
    .await;

    // v5: create Text channel
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateChannel {
            guild_id,
            name: "announcements".into(),
            kind: ChannelKind::Text,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "create_channel").then_some(())
    })
    .await;

    // v6: custom role + restrict @everyone default permissions (only SPEAK, no WRITE!)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::UpdateGuildConfig {
            guild_id,
            name: Some("Runehall Upgraded".into()),
            description: Some("Updated guild desc".into()),
            join_policy: None,
            history_visibility: None,
            auto_failover: None,
            roles: Some(vec![
                RoleDef {
                    id: RoleId(1),
                    name: "Everyone".into(),
                    permissions: RolePermissions::SPEAK,
                    color: None,
                },
                RoleDef {
                    id: RoleId(10),
                    name: "Architect".into(),
                    permissions: RolePermissions::DEFAULT_MEMBER | RolePermissions::MANAGE_CHANNELS,
                    color: Some(0xC4A25C),
                },
            ]),
            default_role_permissions: Some(RolePermissions::SPEAK.bits()),
            channel_allowed_roles: None,
            rename_channel: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "update_guild_config")
            .then_some(())
    })
    .await;

    // v7: SetMemberRoles granting Bob the custom Architect role (id 10)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SetMemberRoles {
            guild_id,
            member: bob_id,
            role_ids: vec![RoleId(10)],
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "set_member_roles")
            .then_some(())
    })
    .await;

    // v8: SetMemberRoles clearing Charlie's extra roles (only @everyone applies!)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SetMemberRoles {
            guild_id,
            member: charlie_id,
            role_ids: vec![],
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "set_member_roles")
            .then_some(())
    })
    .await;

    // 3. Bob jumps straight from v2 -> v8 with ZERO `expected version` errors!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncGuild {
            guild_id,
            after_seq: 0,
        },
    )
    .await;
    let bob_cfg_ver = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::GuildConfigUpdated {
            guild_id: g,
            version,
        } if g == guild_id => Some(version),
        _ => None,
    })
    .await;
    assert_eq!(bob_cfg_ver, 8);

    // Bob's workspace snapshot must contain the new Voice channel, Text channel, updated name/desc & custom role!
    send_cmd(&mut bob_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let bob_snap = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(*s),
        _ => None,
    })
    .await;
    let bob_guild = bob_snap
        .guilds
        .iter()
        .find(|g| g.guild_id == guild_id)
        .expect("bob sees guild");
    assert_eq!(bob_guild.name, "Runehall Upgraded");
    assert_eq!(bob_guild.description, "Updated guild desc");
    let voice_ch = bob_guild
        .channels
        .iter()
        .find(|c| c.name == "Tavern Voice" && c.kind == ChannelKind::Voice)
        .expect("bob sees newly created voice channel");
    assert!(bob_guild.channels.iter().any(|c| c.name == "announcements"));
    assert!(bob_guild.roles.iter().any(|r| r.id == RoleId(10) && r.name == "Architect"));
    let voice_ch_id = voice_ch.id;

    // 4. Live RAM-only Voice Room Presence + WebRTC Signaling!
    let voice_room_id = format!("voice:guild:{}:{}", guild_id.0.to_hex(), voice_ch_id.0);
    send_cmd(
        &mut alice_ws,
        &ClientCommand::JoinVoice {
            room_id: voice_room_id.clone(),
            muted: false,
            deafened: false,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::VoiceStateUpdated { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::JoinVoice {
            room_id: voice_room_id.clone(),
            muted: true,
            deafened: false,
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::VoiceStateUpdated { .. }).then_some(())
    })
    .await;

    // Both Alice and Bob sync guild voice states and see BOTH participants!
    send_cmd(&mut bob_ws, &ClientCommand::SyncGuildVoiceStates { guild_id }).await;
    let voice_states = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::GuildVoiceStates {
            guild_id: g,
            states,
        } if g == guild_id => Some(states),
        _ => None,
    })
    .await;
    assert_eq!(voice_states.len(), 2);
    assert!(voice_states.iter().any(|s| s.rune_id == alice_id && !s.muted));
    assert!(voice_states.iter().any(|s| s.rune_id == bob_id && s.muted));

    // WebRTC SDP offer signal relayed strictly in RAM from Alice -> Bob!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendCallSignal {
            room_id: voice_room_id.clone(),
            target: bob_id,
            signal_json: r#"{"kind":"offer","sdp":{"type":"offer","sdp":"v=0..."}}"#.into(),
            node: None,
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "send_call_signal")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::PollCallSignals {
            room_id: Some(voice_room_id.clone()),
            node: None,
        },
    )
    .await;
    let sigs = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::CallSignals { signals, .. } => Some(signals),
        _ => None,
    })
    .await;
    assert_eq!(sigs.len(), 1);
    assert_eq!(sigs[0].sender, alice_id);
    assert!(sigs[0].signal_json.contains("offer"));

    // 5. Cryptographically private Whisper (`/w`) ONLY to Bob — Charlie MUST NEVER see it!
    let guild_scope = format!("guild:{}", guild_id.0.to_hex());
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendWhisper {
            scope_id: guild_scope.clone(),
            channel_id: default_ch_id,
            recipients: vec![bob_id],
            body: "secret whisper for Bob only".into(),
            ttl_secs: None,
        },
    )
    .await;
    let whisper_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageReceived { msg_id, .. } => Some(msg_id),
        _ => None,
    })
    .await;

    // Bob polls relay + mailbox -> receives Alice's whisper!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    send_cmd(
        &mut bob_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let bob_whisper = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::MessageReceived {
            msg_id,
            body,
            sender,
            ..
        } if msg_id == whisper_id => Some((sender, body)),
        _ => None,
    })
    .await;
    assert_eq!(bob_whisper.0, alice_id);
    assert_eq!(bob_whisper.1, "secret whisper for Bob only");

    // Charlie syncs guild + relay + mailbox -> MUST NOT see the whisper!
    send_cmd(
        &mut charlie_ws,
        &ClientCommand::SyncGuild {
            guild_id,
            after_seq: 0,
        },
    )
    .await;
    let _ = recv_until(&mut charlie_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "sync_guild").then_some(())
    })
    .await;
    send_cmd(
        &mut charlie_ws,
        &ClientCommand::PollEphemeralRelay {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut charlie_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "poll_ephemeral_relay")
            .then_some(())
    })
    .await;
    send_cmd(
        &mut charlie_ws,
        &ClientCommand::SyncMailbox {
            node: node_ep.clone(),
            after_seq: 0,
        },
    )
    .await;
    let _ = recv_until(&mut charlie_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "sync_mailbox").then_some(())
    })
    .await;

    send_cmd(
        &mut charlie_ws,
        &ClientCommand::ListMessages {
            scope_id: guild_scope.clone(),
            channel_id: default_ch_id,
            include_secret: false,
            limit: None,
            before_ts: None,
        },
    )
    .await;
    let charlie_msgs = recv_until(&mut charlie_ws, |ev| match ev {
        DaemonEvent::MessageHistory { messages, .. } => Some(messages),
        _ => None,
    })
    .await;
    assert!(
        !charlie_msgs.iter().any(|m| m.msg_id == whisper_id || m.body.contains("whisper")),
        "Charlie MUST NEVER see Alice's private whisper to Bob!"
    );

    // 6. Strict Edit Authorship: Bob CANNOT edit Alice's message!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::EditMessage {
            scope_id: guild_scope,
            channel_id: default_ch_id,
            target_msg_id: whisper_id,
            new_body: "forged edit by Bob".into(),
        },
    )
    .await;
    let edit_err = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::Error { message, .. } => Some(message),
        _ => None,
    })
    .await;
    assert!(edit_err.contains("cannot edit another user's message"));

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    charlie_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn update_check_is_non_blocking_for_concurrent_ipc_commands() {
    use axum::{Router, routing::get};

    let tmp = TempDir::new().unwrap();
    let ipc = spawn_ipc_daemon(&tmp, "nonblock-upd").await;
    let http = Client::new();
    let cmd_url = format!("http://{}/v1/command", ipc.addr);

    // Slow manifest endpoint that stalls for 2.0s before returning 503.
    let slow_app = Router::new().route(
        "/slow/latest.json",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        }),
    );
    let slow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow_addr = slow_listener.local_addr().unwrap();
    let slow_task = tokio::spawn(async move {
        let _ = axum::serve(slow_listener, slow_app).await;
    });

    // Configure daemon to check our slow loopback endpoint.
    let set_resp = http
        .post(&cmd_url)
        .bearer_auth(&ipc.token)
        .json(&ClientCommand::UpdateUpdateSettings {
            mode: "github_only".into(),
            auto_check: false,
            seed_updates_p2p: false,
            custom_manifest_url: Some(format!("http://{slow_addr}/slow/latest.json")),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(set_resp.status(), StatusCode::OK);

    // Start slow CheckForUpdates in background.
    let check_http = http.clone();
    let check_url = cmd_url.clone();
    let check_tok = ipc.token.clone();
    let check_task = tokio::spawn(async move {
        check_http
            .post(&check_url)
            .bearer_auth(&check_tok)
            .json(&ClientCommand::CheckForUpdates)
            .send()
            .await
            .unwrap()
            .status()
    });

    // Give CheckForUpdates time to enter the slow HTTP wait.
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Concurrent IPC commands MUST NOT block behind CheckForUpdates!
    let t0 = std::time::Instant::now();
    let profiles_resp = http
        .post(&cmd_url)
        .bearer_auth(&ipc.token)
        .json(&ClientCommand::ListLocalProfiles)
        .send()
        .await
        .unwrap();
    assert_eq!(profiles_resp.status(), StatusCode::OK);

    let settings_resp = http
        .post(&cmd_url)
        .bearer_auth(&ipc.token)
        .json(&ClientCommand::GetUpdateSettings)
        .send()
        .await
        .unwrap();
    assert_eq!(settings_resp.status(), StatusCode::OK);
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "concurrent IPC commands stalled for {elapsed:?} during CheckForUpdates!"
    );

    assert_eq!(check_task.await.unwrap(), StatusCode::OK);
    ipc.handle.abort();
    slow_task.abort();
}

#[tokio::test]
async fn live_ram_only_peer_presence_and_instant_offline_on_lock() {
    let node_dir = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;

    let tmp = TempDir::new().unwrap();
    let alice_ipc = spawn_ipc_daemon(&tmp, "alice-pres").await;
    let bob_ipc = spawn_ipc_daemon(&tmp, "bob-pres").await;

    let mut alice_ws =
        connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws =
        connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-pres"), (&mut bob_ws, "bob-pres")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "pw-a".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let _alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "pw-b".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node")
            .then_some(())
    })
    .await;

    // 1. Before Bob connects to the node, Alice sees Bob as OFFLINE!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::QueryPeerPresence {
            peers: vec![bob_id],
        },
    )
    .await;
    let initial_online = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::PeerPresence { online } => Some(online),
        _ => None,
    })
    .await;
    assert!(initial_online.is_empty(), "Bob should start offline");

    // 2. Bob connects to the node -> persistent Push WS automatically marks Bob ONLINE (zero polling)!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node")
            .then_some(())
    })
    .await;

    let mut active_online = Vec::new();
    for _ in 0..20 {
        send_cmd(
            &mut alice_ws,
            &ClientCommand::QueryPeerPresence {
                peers: vec![bob_id],
            },
        )
        .await;
        active_online = recv_until(&mut alice_ws, |ev| match ev {
            DaemonEvent::PeerPresence { online } => Some(online),
            _ => None,
        })
        .await;
        if active_online == vec![bob_id] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(active_online, vec![bob_id]);

    // 3. Bob locks/closes Rune -> presence clears IMMEDIATELY (no waiting 30s!)
    send_cmd(&mut bob_ws, &ClientCommand::LockProfile).await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::ProfileLocked).then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::QueryPeerPresence {
            peers: vec![bob_id],
        },
    )
    .await;
    let after_lock_online = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::PeerPresence { online } => Some(online),
        _ => None,
    })
    .await;
    assert!(
        after_lock_online.is_empty(),
        "Bob must immediately go offline after LockProfile"
    );

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn v0110_ephemeral_snapshot_rename_and_multinode_group_keypackage_fallback() {
    use rune_proto::SidebarItemRef;

    let node_a_dir = TempDir::new().unwrap();
    let node_b_dir = TempDir::new().unwrap();
    let (node_a, node_a_task) = spawn_node(&node_a_dir).await;
    let (node_b, node_b_task) = spawn_node(&node_b_dir).await;

    let tmp = TempDir::new().unwrap();
    let alice_ipc = spawn_ipc_daemon(&tmp, "alice-v0110").await;
    let bob_ipc = spawn_ipc_daemon(&tmp, "bob-v0110").await;

    let mut alice_ws =
        connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws =
        connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://127.0.0.1:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-v0110"), (&mut bob_ws, "bob-v0110")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "pw-a".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_profile_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { profile_id, .. } => Some(profile_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "pw-b".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;

    // Fetch Bob's contact rune link & add Bob as Alice's friend
    send_cmd(&mut bob_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let bob_link = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s.contact_rune_link),
        _ => None,
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::ImportRuneLink { link: bob_link }).await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    // 1. Alice connects node_a (where Bob has 0 KeyPackages) -> CreateGroup fails with clear message naming Bob!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_a.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGroup {
            name: "Squad".into(),
            members: vec![bob_id],
            chat_level: PrivacyLevel::Common,
            primary_node: Some(node_a.clone()),
        },
    )
    .await;
    let missing_kp_err = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::Error { message, .. } => Some(message),
        _ => None,
    })
    .await;
    assert!(
        missing_kp_err.contains("Bob") && missing_kp_err.contains("KeyPackage"),
        "expected friendly KeyPackage error naming Bob, got: {missing_kp_err}"
    );

    // 2. Bob publishes a KeyPackage on node_b; Alice adds node_b and retries CreateGroup with primary_node=node_a
    //    -> claim_member_key_package_for_group MUST fall back from node_a (404) to node_b and succeed!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::PublishKeyPackage {
            node: node_b.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "publish_key_package")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_b.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGroup {
            name: "Squad".into(),
            members: vec![bob_id],
            chat_level: PrivacyLevel::Common,
            primary_node: Some(node_a.clone()),
        },
    )
    .await;
    let _group_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::GroupCreated { group_id, .. } => Some(group_id),
        _ => None,
    })
    .await;

    // 3. Alice creates an ephemeral SuperSecret DM chat -> MUST appear in WorkspaceSnapshot,
    //    MUST support RenameLocal in RAM, and MUST vanish completely after Lock + Unlock (0 disk traces!)
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::SuperSecret,
            title: Some("Burner".into()),
            primary_node: None,
        },
    )
    .await;
    let ephem_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::DmChatCreated {
            chat_id,
            chat_level: PrivacyLevel::SuperSecret,
            ..
        } => Some(chat_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::RenameLocal {
            item: SidebarItemRef::DmChat { chat_id: ephem_id },
            alias: Some("Ghost Room".into()),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "rename_local").then_some(())
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap_with_ephem = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    let ephem_rec = snap_with_ephem
        .social_graph
        .dm_chats
        .get(&ephem_id)
        .expect("active RAM-only SuperSecret chat must appear in live workspace snapshot");
    assert_eq!(ephem_rec.chat_level, PrivacyLevel::SuperSecret);
    assert_eq!(ephem_rec.local_alias.as_deref(), Some("Ghost Room"));

    // Lock + Unlock -> RAM-only SuperSecret chat MUST NOT survive on disk!
    send_cmd(&mut alice_ws, &ClientCommand::LockProfile).await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::ProfileLocked).then_some(())
    })
    .await;
    send_cmd(
        &mut alice_ws,
        &ClientCommand::UnlockProfile {
            profile_id: Some(alice_profile_id),
            password: "pw-a".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::ProfileUnlocked { .. }).then_some(())
    })
    .await;

    send_cmd(&mut alice_ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap_after_unlock = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert!(
        !snap_after_unlock.social_graph.dm_chats.contains_key(&ephem_id),
        "SuperSecret chat must NEVER persist to SQLite across lock/unlock"
    );

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_a_task.abort();
    node_b_task.abort();
}

#[tokio::test]
async fn cross_account_cryptographic_and_settings_isolation() {
    use rune_proto::UserPrivacySettings;

    let node_dir = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;

    let tmp = TempDir::new().unwrap();
    let ipc = spawn_ipc_daemon(&tmp, "iso-daemon").await;
    let db_path = tmp.path().join("iso-daemon").join("daemon.db");

    let mut ws = connect_ws(ipc.addr, &ipc.token, Some("http://localhost:5173")).await;
    send_cmd(
        &mut ws,
        &ClientCommand::Handshake {
            client_name: "isolation-test".into(),
            ipc_version: IPC_PROTOCOL_VERSION,
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
    })
    .await;

    // 1. Create Account A and customize EVERY setting category (privacy, client prefs,
    //    update settings, known nodes, secret PIN).
    send_cmd(
        &mut ws,
        &ClientCommand::CreateAccount {
            display_name: "AccountA".into(),
            local_password: "pass-a".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let profile_a = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::AccountCreated { profile_id, .. } => Some(profile_id),
        _ => None,
    })
    .await;

    let custom_privacy_a = UserPrivacySettings {
        send_read_receipts: false,
        auto_link_previews: true,
        auto_lock_secs: Some(60),
        secret_auto_lock_secs: Some(30),
        ..UserPrivacySettings::default()
    };
    send_cmd(
        &mut ws,
        &ClientCommand::UpdatePrivacySettings {
            settings: custom_privacy_a.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "update_privacy_settings")
            .then_some(())
    })
    .await;

    let prefs_a = r#"{"privacyModesEnabled":false,"mutedScopes":["secret-scope-account-a"],"dismissedCommunityNode":true}"#;
    send_cmd(
        &mut ws,
        &ClientCommand::SaveClientPrefs {
            prefs_json: prefs_a.into(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "save_client_prefs")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut ws,
        &ClientCommand::UpdateUpdateSettings {
            mode: "p2p_only".into(),
            auto_check: false,
            seed_updates_p2p: false,
            custom_manifest_url: Some("https://private-mirror-a.example/latest.json".into()),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::UpdateSettings { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node")
            .then_some(())
    })
    .await;

    send_cmd(
        &mut ws,
        &ClientCommand::ConfigureSecretLayer {
            secret_password: "secret-pin-a".into(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "configure_secret_layer")
            .then_some(())
    })
    .await;

    // Verify ZERO plaintext settings leak onto disk (neither SQLite nor update-settings.json)!
    assert!(
        !tmp.path()
            .join("iso-daemon")
            .join("update-settings.json")
            .exists(),
        "shared plaintext update-settings.json must NEVER be created"
    );
    let raw_db = std::fs::read(&db_path).unwrap_or_default();
    let raw_wal = std::fs::read(db_path.with_extension("db-wal")).unwrap_or_default();
    let mut disk_bytes = raw_db;
    disk_bytes.extend_from_slice(&raw_wal);
    for needle in [
        b"secret-scope-account-a".as_slice(),
        b"private-mirror-a.example".as_slice(),
        b"dismissedCommunityNode".as_slice(),
    ] {
        assert!(
            !disk_bytes.windows(needle.len()).any(|w| w == needle),
            "plaintext settings leaked to disk: {:?}",
            String::from_utf8_lossy(needle)
        );
    }

    // 2. Lock Account A -> locked daemon MUST reset update settings back to clean defaults!
    send_cmd(&mut ws, &ClientCommand::LockProfile).await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::ProfileLocked).then_some(())
    })
    .await;

    send_cmd(&mut ws, &ClientCommand::GetUpdateSettings).await;
    let locked_upd = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::UpdateSettings {
            mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url,
        } => Some((mode, auto_check, seed_updates_p2p, custom_manifest_url)),
        _ => None,
    })
    .await;
    assert_eq!(locked_upd.0, "hybrid_github_first");
    assert!(locked_upd.1);
    assert!(locked_upd.2);
    assert_eq!(locked_upd.3, None);

    // 3. Create brand-new Account B on the SAME daemon -> MUST inherit ZERO settings from Account A!
    send_cmd(
        &mut ws,
        &ClientCommand::CreateAccount {
            display_name: "AccountB".into(),
            local_password: "pass-b".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let profile_b = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::AccountCreated { profile_id, .. } => Some(profile_id),
        _ => None,
    })
    .await;
    assert_ne!(profile_a, profile_b);

    send_cmd(&mut ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap_b = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap_b.profile_id, profile_b);
    assert_eq!(snap_b.client_prefs_json, None);
    assert_eq!(
        snap_b.social_graph.privacy_settings,
        UserPrivacySettings::default()
    );
    assert!(snap_b.social_graph.known_nodes.is_empty());
    assert!(snap_b.social_graph.dm_chats.is_empty());
    assert!(!snap_b.secret_layer_configured);
    assert!(!snap_b.secret_layer_unlocked);

    send_cmd(&mut ws, &ClientCommand::GetUpdateSettings).await;
    let upd_b = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::UpdateSettings {
            mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url,
        } => Some((mode, auto_check, seed_updates_p2p, custom_manifest_url)),
        _ => None,
    })
    .await;
    assert_eq!(upd_b.0, "hybrid_github_first");
    assert!(upd_b.1);
    assert!(upd_b.2);
    assert_eq!(upd_b.3, None);

    // Save distinct preferences for Account B
    let prefs_b = r#"{"privacyModesEnabled":true,"tag":"only-account-b"}"#;
    send_cmd(
        &mut ws,
        &ClientCommand::SaveClientPrefs {
            prefs_json: prefs_b.into(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "save_client_prefs")
            .then_some(())
    })
    .await;

    // 4. Switch DIRECTLY back to Account A (even without explicit LockProfile) ->
    //    Account A MUST recover ONLY Account A's encrypted preferences & update settings!
    send_cmd(
        &mut ws,
        &ClientCommand::UnlockProfile {
            profile_id: Some(profile_a),
            password: "pass-a".into(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::ProfileUnlocked { profile_id, .. } if profile_id == profile_a)
            .then_some(())
    })
    .await;

    send_cmd(&mut ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap_a = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap_a.client_prefs_json.as_deref(), Some(prefs_a));
    assert_eq!(snap_a.social_graph.privacy_settings, custom_privacy_a);
    assert!(snap_a.secret_layer_configured);
    assert!(!snap_a.secret_layer_unlocked);

    send_cmd(&mut ws, &ClientCommand::GetUpdateSettings).await;
    let upd_a = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::UpdateSettings {
            mode,
            auto_check,
            seed_updates_p2p,
            custom_manifest_url,
        } => Some((mode, auto_check, seed_updates_p2p, custom_manifest_url)),
        _ => None,
    })
    .await;
    assert_eq!(upd_a.0, "p2p_only");
    assert!(!upd_a.1);
    assert!(!upd_a.2);
    assert_eq!(
        upd_a.3.as_deref(),
        Some("https://private-mirror-a.example/latest.json")
    );

    // 5. Switch back to Account B -> Account B still has ONLY Account B's preferences!
    send_cmd(
        &mut ws,
        &ClientCommand::UnlockProfile {
            profile_id: Some(profile_b),
            password: "pass-b".into(),
        },
    )
    .await;
    let _ = recv_until(&mut ws, |ev| {
        matches!(ev, DaemonEvent::ProfileUnlocked { profile_id, .. } if profile_id == profile_b)
            .then_some(())
    })
    .await;

    send_cmd(&mut ws, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap_b2 = recv_until(&mut ws, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap_b2.client_prefs_json.as_deref(), Some(prefs_b));

    ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn ipc_seamless_seed_signin_multi_device_and_login_screen_local_delete() {
    let node_dir = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;
    let dir = TempDir::new().unwrap();

    // Device 1: Create account "Valkyrie", connect node, publish profile & auto-sync vault
    let ipc1 = spawn_ipc_daemon(&dir, "dev1").await;
    let mut ws1 = connect_ws(ipc1.addr, &ipc1.token, Some("http://localhost:5173")).await;
    send_cmd(
        &mut ws1,
        &ClientCommand::Handshake {
            client_name: "seed-test-1".into(),
            ipc_version: IPC_PROTOCOL_VERSION,
        },
    )
    .await;
    let _ = recv_until(&mut ws1, |ev| {
        matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut ws1,
        &ClientCommand::CreateAccount {
            display_name: "Valkyrie".into(),
            local_password: "dev1-password".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let (pid1, rune_id, mnemonic) = recv_until(&mut ws1, |ev| match ev {
        DaemonEvent::AccountCreated {
            profile_id,
            rune_id,
            mnemonic,
        } => Some((profile_id, rune_id, mnemonic)),
        _ => None,
    })
    .await;

    send_cmd(
        &mut ws1,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut ws1, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "add_known_node").then_some(())
    })
    .await;

    send_cmd(
        &mut ws1,
        &ClientCommand::UpdateProfile {
            display_name: "Valkyrie".into(),
            bio: "Cross-device sync check".into(),
            publish_to_nodes: vec![node_ep.clone()],
        },
    )
    .await;
    let _ = recv_until(&mut ws1, |ev| matches!(ev, DaemonEvent::ProfileUpdated { .. }).then_some(())).await;

    // Default VaultSyncMode is Auto -> SyncVault pushes encrypted SocialGraph to public vault node automatically!
    send_cmd(&mut ws1, &ClientCommand::SyncVault).await;
    let _ = recv_until(&mut ws1, |ev| {
        matches!(ev, DaemonEvent::CommandOk { command } if command == "sync_vault").then_some(())
    })
    .await;

    // Device 2: Sign in by seed phrase with EMPTY display_name -> restores real "Valkyrie" & links Device 2!
    let ipc2 = spawn_ipc_daemon(&dir, "dev2").await;
    let mut ws2 = connect_ws(ipc2.addr, &ipc2.token, Some("http://localhost:5173")).await;
    send_cmd(
        &mut ws2,
        &ClientCommand::Handshake {
            client_name: "seed-test-2".into(),
            ipc_version: IPC_PROTOCOL_VERSION,
        },
    )
    .await;
    let _ = recv_until(&mut ws2, |ev| {
        matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut ws2,
        &ClientCommand::RecoverFromSeed {
            mnemonic,
            display_name: String::new(),
            local_password: "dev2-password".into(),
            hidden: false,
            vault_node: Some(node_ep.clone()),
            vault_address: None,
        },
    )
    .await;
    let (pid2, recovered_id, recovered_name) = recv_until(&mut ws2, |ev| match ev {
        DaemonEvent::ProfileUnlocked {
            profile_id,
            rune_id,
            display_name,
        } => Some((profile_id, rune_id, display_name)),
        _ => None,
    })
    .await;
    assert_eq!(recovered_id, rune_id);
    assert_eq!(recovered_name, "Valkyrie");

    send_cmd(&mut ws2, &ClientCommand::GetWorkspaceSnapshot).await;
    let snap2 = recv_until(&mut ws2, |ev| match ev {
        DaemonEvent::WorkspaceSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(snap2.display_name, "Valkyrie");
    assert_eq!(snap2.bio, "Cross-device sync check");
    let own_card = snap2
        .user_profiles
        .iter()
        .find(|c| c.rune_id == rune_id)
        .expect("own profile card must be present");
    assert!(
        own_card.devices.len() >= 2,
        "expected both Device 1 and Device 2 runes preserved, got {}",
        own_card.devices.len()
    );

    // Lock Device 2 and delete its local profile directly from login screen (unauthenticated local wipe).
    send_cmd(&mut ws2, &ClientCommand::LockProfile).await;
    let _ = recv_until(&mut ws2, |ev| matches!(ev, DaemonEvent::ProfileLocked).then_some(())).await;

    send_cmd(
        &mut ws2,
        &ClientCommand::DeleteLocalProfile { profile_id: pid2 },
    )
    .await;
    let deleted_pid = recv_until(&mut ws2, |ev| match ev {
        DaemonEvent::LocalProfileDeleted { profile_id } => Some(profile_id),
        _ => None,
    })
    .await;
    assert_eq!(deleted_pid, pid2);

    send_cmd(&mut ws2, &ClientCommand::ListLocalProfiles).await;
    let remaining2 = recv_until(&mut ws2, |ev| match ev {
        DaemonEvent::LocalProfiles { profiles } => Some(profiles),
        _ => None,
    })
    .await;
    assert!(remaining2.is_empty());

    // Device 1's profile & account MUST remain completely untouched!
    send_cmd(&mut ws1, &ClientCommand::ListLocalProfiles).await;
    let remaining1 = recv_until(&mut ws1, |ev| match ev {
        DaemonEvent::LocalProfiles { profiles } => Some(profiles),
        _ => None,
    })
    .await;
    assert_eq!(remaining1.len(), 1);
    assert_eq!(remaining1[0].profile_id, pid1);

    ipc1.handle.abort();
    ipc2.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn lock_free_file_blob_backup_and_daemon_enforced_forward_over_ipc() {
    use base64::Engine as _;
    use rune_daemon::ipc::DEFAULT_DM_CHANNEL_ID;

    let dir = tempfile::tempdir().unwrap();
    let node_dir = tempfile::tempdir().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;

    let alice_ipc = spawn_ipc_daemon(&dir, "alice-ipc-fast").await;
    let bob_ipc = spawn_ipc_daemon(&dir, "bob-ipc-fast").await;

    let mut alice_ws =
        connect_ws(alice_ipc.addr, &alice_ipc.token, Some("http://localhost:5173")).await;
    let mut bob_ws =
        connect_ws(bob_ipc.addr, &bob_ipc.token, Some("http://localhost:5173")).await;

    for (ws, name) in [(&mut alice_ws, "alice-fast"), (&mut bob_ws, "bob-fast")] {
        send_cmd(
            ws,
            &ClientCommand::Handshake {
                client_name: name.into(),
                ipc_version: IPC_PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv_until(ws, |ev| {
            matches!(ev, DaemonEvent::HandshakeAck { compatible: true, .. }).then_some(())
        })
        .await;
    }

    // 1. Create Alice & Bob and connect them to the node.
    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "alice-pw".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let _alice_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;
    send_cmd(
        &mut alice_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "bob-pw".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::AccountCreated { rune_id, .. } => Some(rune_id),
        _ => None,
    })
    .await;
    send_cmd(
        &mut bob_ws,
        &ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    // 2. Lock-free UploadFileBlob + DownloadFileBlob + ExportProfileBackup roundtrip over IPC!
    let raw_bytes = b"lock-free-blob-content-1234567890";
    let b64_in = base64::engine::general_purpose::STANDARD.encode(raw_bytes);
    send_cmd(
        &mut alice_ws,
        &ClientCommand::UploadFileBlob {
            node: Some(node_ep.clone()),
            guild_id: None,
            filename: "note.txt".into(),
            mime_type: "text/plain".into(),
            data_b64: b64_in.clone(),
            p2p_only: false,
        },
    )
    .await;
    let (blob_ref_json, size_bytes) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::FileBlobUploaded {
            blob_ref_json,
            size_bytes,
        } => Some((blob_ref_json, size_bytes)),
        _ => None,
    })
    .await;
    assert_eq!(size_bytes, raw_bytes.len() as u64);

    send_cmd(
        &mut alice_ws,
        &ClientCommand::DownloadFileBlob {
            blob_ref_json,
            peer_owner: None,
        },
    )
    .await;
    let (dl_name, dl_b64) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::FileBlobDownloaded {
            filename,
            data_b64,
            ..
        } => Some((filename, data_b64)),
        _ => None,
    })
    .await;
    assert_eq!(dl_name.as_deref(), Some("note.txt"));
    assert_eq!(dl_b64, b64_in);

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ExportProfileBackup {
            backup_password: "backup-pw-lock-free".into(),
        },
    )
    .await;
    let (bk_name, bk_b64) = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::ProfileBackupExported {
            filename,
            bytes_b64,
        } => Some((filename, bytes_b64)),
        _ => None,
    })
    .await;
    assert!(bk_name.ends_with(".rune-profile"));
    assert!(!bk_b64.is_empty());

    // 3. Exchange contact runes, create a Group, send Common & Secret DMs, and verify daemon-enforced ForwardMessage!
    send_cmd(
        &mut bob_ws,
        &ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await;
    let bob_rune = recv_until(&mut bob_ws, |ev| match ev {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .await;
    send_cmd(
        &mut alice_ws,
        &ClientCommand::ImportRuneLink { link: bob_rune },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::FriendAdded { .. } | DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ConfigureSecretLayer {
            secret_password: "sec-pin".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;
    send_cmd(
        &mut alice_ws,
        &ClientCommand::UnlockSecretLayer {
            secret_password: "sec-pin".into(),
        },
    )
    .await;
    let _ = recv_until(&mut alice_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut bob_ws,
        &ClientCommand::PublishKeyPackage {
            node: node_ep.clone(),
        },
    )
    .await;
    let _ = recv_until(&mut bob_ws, |ev| {
        matches!(ev, DaemonEvent::CommandOk { .. }).then_some(())
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::CreateGroup {
            name: "Forward Target Group".into(),
            chat_level: PrivacyLevel::Common,
            primary_node: Some(node_ep.clone()),
            members: vec![bob_id],
        },
    )
    .await;
    let target_group_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::GroupCreated { group_id, .. } => Some(group_id),
        _ => None,
    })
    .await;

    // Send a Common DM and a Secret DM to Bob.
    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: None,
            privacy_level: PrivacyLevel::Common,
            body: "forwardable common text".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let common_msg_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageReceived { msg_id, body, .. }
            if body == "forwardable common text" =>
        {
            Some(msg_id)
        }
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: None,
            privacy_level: PrivacyLevel::Secret,
            body: "forbidden secret text".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await;
    let secret_msg_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageReceived { msg_id, body, .. }
            if body == "forbidden secret text" =>
        {
            Some(msg_id)
        }
        _ => None,
    })
    .await;

    // Forward Common DM -> Group MUST succeed and carry forwarded display metadata!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::ForwardMessage {
            source_scope_id: format!("dm:{}", bob_id.0),
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: common_msg_id,
            target_peer: None,
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: Some(target_group_id),
            hide_original_sender: false,
            forwarded_sender_name: Some("Alice".into()),
            forwarded_original_time: Some("12:00".into()),
        },
    )
    .await;
    let fwd_id = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageForwarded { msg_id, .. } => Some(msg_id),
        _ => None,
    })
    .await;

    send_cmd(
        &mut alice_ws,
        &ClientCommand::ListMessages {
            scope_id: format!("group:{}", target_group_id.0),
            channel_id: DEFAULT_DM_CHANNEL_ID,
            limit: Some(20),
            before_ts: None,
            include_secret: false,
        },
    )
    .await;
    let grp_msgs = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::MessageHistory { messages, .. } => Some(messages),
        _ => None,
    })
    .await;
    let fwd_msg = grp_msgs
        .iter()
        .find(|m| m.msg_id == fwd_id)
        .expect("forwarded message must exist in target group");
    assert!(fwd_msg.body.contains("forwardable common text"));
    assert!(fwd_msg.body.contains("Alice"));

    // Attempting to forward a Secret message over IPC MUST be rejected by daemon policy!
    send_cmd(
        &mut alice_ws,
        &ClientCommand::ForwardMessage {
            source_scope_id: format!("dm:{}", bob_id.0),
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: secret_msg_id,
            target_peer: None,
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: Some(target_group_id),
            hide_original_sender: false,
            forwarded_sender_name: Some("Alice".into()),
            forwarded_original_time: Some("12:01".into()),
        },
    )
    .await;
    let err_msg = recv_until(&mut alice_ws, |ev| match ev {
        DaemonEvent::Error { message, .. } => Some(message),
        _ => None,
    })
    .await;
    assert!(
        err_msg.to_lowercase().contains("forward") || err_msg.to_lowercase().contains("secret"),
        "expected daemon forward policy rejection, got: {err_msg}"
    );

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}

#[tokio::test]
async fn concurrency_lock_free_backup_blob_header_leak_and_strict_forward_policy() {
    use axum::{Router, http::HeaderMap, routing::get};
    use base64::Engine as _;
    use rune_daemon::ipc::DEFAULT_DM_CHANNEL_ID;
    use rune_proto::{
        BlobId, BlobLocation, ExternalBlobRef, FileKeyBytes, Hash32, NodeId, PublicKeyBytes,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    let tmp = TempDir::new().unwrap();
    let node_dir = TempDir::new().unwrap();
    let (node_ep, node_task) = spawn_node(&node_dir).await;
    let alice_ipc = spawn_ipc_daemon(&tmp, "alice-conc").await;
    let bob_ipc = spawn_ipc_daemon(&tmp, "bob-conc").await;

    let http = Client::new();
    let alice_cmd_url = format!("http://{}/v1/command", alice_ipc.addr);
    let bob_cmd_url = format!("http://{}/v1/command", bob_ipc.addr);
    let alice_tok = alice_ipc.token.clone();
    let bob_tok = bob_ipc.token.clone();

    let post_cmd = |url: String, tok: String, cmd: ClientCommand| {
        let client = http.clone();
        async move {
            let resp = client
                .post(&url)
                .header("Authorization", format!("Bearer {tok}"))
                .header("Origin", "http://localhost:5173")
                .json(&cmd)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            resp.json::<Vec<DaemonEvent>>().await.unwrap()
        }
    };

    // 1. Create Alice & Bob accounts over HTTP IPC.
    let alice_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::CreateAccount {
            display_name: "Alice".into(),
            local_password: "alice-pw".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let alice_pid = alice_evs
        .iter()
        .find_map(|e| match e {
            DaemonEvent::AccountCreated { profile_id, .. } => Some(*profile_id),
            _ => None,
        })
        .unwrap();
    post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;

    let bob_evs = post_cmd(
        bob_cmd_url.clone(),
        bob_tok.clone(),
        ClientCommand::CreateAccount {
            display_name: "Bob".into(),
            local_password: "bob-pw".into(),
            hidden: false,
            word_count: 12,
        },
    )
    .await;
    let bob_id = bob_evs
        .iter()
        .find_map(|e| match e {
            DaemonEvent::AccountCreated { rune_id, .. } => Some(*rune_id),
            _ => None,
        })
        .unwrap();
    post_cmd(
        bob_cmd_url.clone(),
        bob_tok.clone(),
        ClientCommand::AddKnownNode {
            node: node_ep.clone(),
        },
    )
    .await;

    // 2. Empirical lock-free proof for `UploadFileBlob`:
    //    Slow mock storage node sleeps 400ms on `/v1/info`; concurrent `GetWorkspaceSnapshot`
    //    MUST acquire `Mutex<DaemonEngine>` and return quickly while upload is still in flight!
    let slow_node_id = NodeId(PublicKeyBytes([0x42; 32]));
    let slow_app = Router::new().route(
        "/v1/info",
        get(move || async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            axum::Json(serde_json::json!({
                "node_id": slow_node_id,
                "relay_mode": "public",
                "storage_mode": "public",
                "allow_public_vaults": true,
                "accepting_new_guilds": true,
                "current_guilds": 0,
                "max_guilds": 10,
                "max_inline_event_kb": 64,
                "max_stored_blob_bytes": 1048576,
                "max_vault_size_kb": 1024,
                "blob_ttl_days": 30,
                "pow_difficulty": 0,
                "envelope_count": 0,
                "blob_count": 0,
                "total_blob_bytes": 0,
                "vault_count": 0
            }))
        }),
    );
    let slow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow_addr = slow_listener.local_addr().unwrap();
    let slow_task = tokio::spawn(async move {
        let _ = axum::serve(slow_listener, slow_app).await;
    });
    let slow_node_ep = NodeEndpoint {
        node_id: slow_node_id,
        relay_url: None,
        api_url: Some(format!("http://{slow_addr}")),
        direct_addrs: vec![],
    };

    let upload_task = tokio::spawn(post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::UploadFileBlob {
            node: Some(slow_node_ep.clone()),
            guild_id: None,
            filename: "slow.bin".into(),
            mime_type: "application/octet-stream".into(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(b"slow-blob-data"),
            p2p_only: false,
        },
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let t0 = Instant::now();
    let snap_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::GetWorkspaceSnapshot,
    )
    .await;
    let snap_elapsed = t0.elapsed();
    assert!(
        snap_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::WorkspaceSnapshot(_))),
        "GetWorkspaceSnapshot must succeed while UploadFileBlob is in flight"
    );
    assert!(
        snap_elapsed < Duration::from_millis(250),
        "GetWorkspaceSnapshot must not block on 400ms UploadFileBlob network I/O (took {snap_elapsed:?})"
    );
    // Lock the profile BEFORE the 400ms slow upload reaches the upload phase -> `session_epoch`
    // guard MUST abort it cleanly with `profile_locked`!
    let _ = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::LockProfile,
    )
    .await;
    let upload_evs = upload_task.await.unwrap();
    assert!(
        upload_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::Error { code, .. } if code == "profile_locked")),
        "UploadFileBlob must fail with profile_locked when session locks mid-flight, got: {upload_evs:?}"
    );
    slow_task.abort();

    // Unlock Alice again.
    let unlock_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::UnlockProfile {
            profile_id: Some(alice_pid),
            password: "alice-pw".into(),
        },
    )
    .await;
    assert!(
        unlock_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::ProfileUnlocked { .. }))
    );

    // 3. Empirical lock-free proof for `ExportProfileBackup` (Argon2id 64 MiB off Tokio worker
    //    and outside `Mutex<DaemonEngine>`) + verify JSON backup parses in `ImportProfileBackup`!
    let backup_task = tokio::spawn(post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ExportProfileBackup {
            backup_password: "backup-pw-conc".into(),
        },
    ));
    tokio::time::sleep(Duration::from_millis(15)).await;
    let t_bk = Instant::now();
    let snap2 = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::GetWorkspaceSnapshot,
    )
    .await;
    let snap2_elapsed = t_bk.elapsed();
    assert!(
        snap2
            .iter()
            .any(|e| matches!(e, DaemonEvent::WorkspaceSnapshot(_)))
    );
    assert!(
        snap2_elapsed < Duration::from_millis(250),
        "GetWorkspaceSnapshot must stay responsive while Argon2id ExportProfileBackup runs (took {snap2_elapsed:?})"
    );
    let backup_evs = backup_task.await.unwrap();
    let exported_b64 = backup_evs
        .iter()
        .find_map(|e| match e {
            DaemonEvent::ProfileBackupExported { bytes_b64, .. } => Some(bytes_b64.clone()),
            _ => None,
        })
        .expect("ExportProfileBackup must succeed");
    // Ensure `import_profile_backup_b64` parses the exported JSON format (reaches decryption/seed check
    // rather than failing with "invalid .rune-profile file"!).
    let imp_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ImportProfileBackup {
            bytes_b64: exported_b64,
            backup_password: "backup-pw-conc".into(),
            local_password: "new-local-pw".into(),
            hidden: false,
        },
    )
    .await;
    let imp_err = imp_evs
        .iter()
        .find_map(|e| match e {
            DaemonEvent::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .unwrap_or_default();
    assert!(
        !imp_err.contains("invalid .rune-profile file"),
        "import_profile_backup_b64 must parse JSON .rune-profile exported by ExportProfileBackup; got: {imp_err}"
    );

    // 4. Signed `x-rune-*` header non-leakage when known node has `api_url: None`:
    //    Register a P2P-only known node (no api_url) and point a blob ref with the SAME `node_id`
    //    at a spy HTTP server -> spy MUST receive ZERO `x-rune-*` headers!
    let p2p_only_node_id = NodeId(PublicKeyBytes([0x77; 32]));
    post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::AddKnownNode {
            node: NodeEndpoint {
                node_id: p2p_only_node_id,
                relay_url: None,
                api_url: None,
                direct_addrs: vec![],
            },
        },
    )
    .await;
    let spy_hit = Arc::new(AtomicBool::new(false));
    let spy_saw_auth = Arc::new(AtomicBool::new(false));
    let spy_hit_c = Arc::clone(&spy_hit);
    let spy_auth_c = Arc::clone(&spy_saw_auth);
    let spy_app = Router::new().route(
        "/v1/blobs/{blob_id}",
        get(move |headers: HeaderMap| {
            let hit = Arc::clone(&spy_hit_c);
            let auth = Arc::clone(&spy_auth_c);
            async move {
                hit.store(true, Ordering::SeqCst);
                for name in headers.keys() {
                    if name.as_str().to_ascii_lowercase().starts_with("x-rune-") {
                        auth.store(true, Ordering::SeqCst);
                    }
                }
                axum::http::StatusCode::NOT_FOUND
            }
        }),
    );
    let spy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let spy_addr = spy_listener.local_addr().unwrap();
    let spy_task = tokio::spawn(async move {
        let _ = axum::serve(spy_listener, spy_app).await;
    });
    let malicious_ref = ExternalBlobRef {
        blob_id: BlobId(Hash32([0xaa; 32])),
        size_bytes: 12,
        mime_type: "text/plain".into(),
        filename: Some("probe.txt".into()),
        blurhash: None,
        thumbnail: None,
        file_key: FileKeyBytes([0x11; 32]),
        nonce: [0x22; 24],
        locations: vec![BlobLocation::StorageNode(NodeEndpoint {
            node_id: p2p_only_node_id,
            relay_url: None,
            api_url: Some(format!("http://{spy_addr}")),
            direct_addrs: vec![],
        })],
    };
    let _ = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::DownloadFileBlob {
            blob_ref_json: serde_json::to_string(&malicious_ref).unwrap(),
            peer_owner: None,
        },
    )
    .await;
    assert!(
        spy_hit.load(Ordering::SeqCst),
        "spy server should have received the unauthenticated blob fetch"
    );
    assert!(
        !spy_saw_auth.load(Ordering::SeqCst),
        "DownloadFileBlob MUST NOT leak signed x-rune-* auth headers to untrusted URL when known node has api_url: None!"
    );
    spy_task.abort();

    // 5. Strict forward policy hardening:
    //    - Mismatched `source_scope_id` rejected
    //    - `hide_original_sender: true` strips prior rich `"r"` and `"f"` fields
    //    - Downgrading a Common DM chat to Secret retroactively blocks forwarding its older messages!
    let bob_rune = post_cmd(
        bob_cmd_url.clone(),
        bob_tok.clone(),
        ClientCommand::GenerateContactRune {
            routing_hints: vec![node_ep.clone()],
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::ContactRuneGenerated { link } => Some(link),
        _ => None,
    })
    .unwrap();
    post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ImportRuneLink { link: bob_rune },
    )
    .await;

    let chat_id = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::Common,
            title: Some("Downgrade Test".into()),
            primary_node: Some(node_ep.clone()),
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::DmChatCreated { chat_id, .. } => Some(chat_id),
        _ => None,
    })
    .unwrap();
    let dm_scope = format!("dm:{}:{}", bob_id.0, chat_id.0);

    let rich_src_body = "\u{2063}RUNE_RICH\u{2063}{\"t\":\"clean body\",\"r\":{\"senderName\":\"OldReply\",\"excerpt\":\"stale\"},\"f\":{\"senderName\":\"HiddenOrigin\",\"originalTime\":\"08:00\"}}";
    let sent_msg_id = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(chat_id),
            privacy_level: PrivacyLevel::Common,
            body: rich_src_body.into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::MessageReceived { msg_id, .. } => Some(msg_id),
        _ => None,
    })
    .unwrap();

    // 5a. Forged/mismatched `source_scope_id` MUST be rejected!
    let bad_scope_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ForwardMessage {
            source_scope_id: format!("dm:{}", bob_id.0),
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: sent_msg_id,
            target_peer: Some(bob_id),
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: None,
            hide_original_sender: false,
            forwarded_sender_name: None,
            forwarded_original_time: None,
        },
    )
    .await;
    assert!(
        bad_scope_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::Error { .. })),
        "mismatched source_scope_id must be rejected, got: {bad_scope_evs:?}"
    );

    // 5b. Forwarding with `hide_original_sender: true` strips prior `"r"` and `"f"` fields!
    let fwd_ok_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ForwardMessage {
            source_scope_id: dm_scope.clone(),
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: sent_msg_id,
            target_peer: Some(bob_id),
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: None,
            hide_original_sender: true,
            forwarded_sender_name: None,
            forwarded_original_time: None,
        },
    )
    .await;
    let fwd_msg_id = fwd_ok_evs
        .iter()
        .find_map(|e| match e {
            DaemonEvent::MessageForwarded { msg_id, .. } => Some(*msg_id),
            _ => None,
        })
        .expect("valid forward must succeed");
    let target_hist = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ListMessages {
            scope_id: format!("dm:{}", bob_id.0),
            channel_id: DEFAULT_DM_CHANNEL_ID,
            include_secret: false,
            limit: Some(20),
            before_ts: None,
        },
    )
    .await;
    let fwd_body = target_hist
        .into_iter()
        .find_map(|e| match e {
            DaemonEvent::MessageHistory { messages, .. } => {
                messages.into_iter().find(|m| m.msg_id == fwd_msg_id).map(|m| m.body)
            }
            _ => None,
        })
        .expect("forwarded message must exist in target DM");
    assert!(fwd_body.contains("clean body"));
    assert!(
        !fwd_body.contains("HiddenOrigin") && !fwd_body.contains("OldReply"),
        "hide_original_sender forward must scrub prior f & r rich fields; got: {fwd_body}"
    );

    // 5c. Create a Secret DM chat, send a Secret message, downgrade the chat Secret -> Common,
    //     and verify forwarding the older Secret message STILL fails with `forward_not_allowed`!
    post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ConfigureSecretLayer {
            secret_password: "sec-pin-conc".into(),
        },
    )
    .await;
    post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::UnlockSecretLayer {
            secret_password: "sec-pin-conc".into(),
        },
    )
    .await;
    let secret_chat_id = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::CreateDmChat {
            peer: bob_id,
            chat_level: PrivacyLevel::Secret,
            title: Some("Secret Chat".into()),
            primary_node: Some(node_ep.clone()),
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::DmChatCreated { chat_id, .. } => Some(chat_id),
        _ => None,
    })
    .unwrap();
    let secret_dm_scope = format!("dm:{}:{}", bob_id.0, secret_chat_id.0);
    let secret_msg_id = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(secret_chat_id),
            privacy_level: PrivacyLevel::Secret,
            body: "top secret message".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: None,
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::MessageReceived { msg_id, .. } => Some(msg_id),
        _ => None,
    })
    .unwrap();
    let dg_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::DowngradeDmChat {
            chat_id: secret_chat_id,
            peer: bob_id,
            new_level: PrivacyLevel::Common,
        },
    )
    .await;
    assert!(
        dg_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::ChatPrivacyChanged { new_level: PrivacyLevel::Common, .. })),
        "Secret -> Common downgrade must succeed, got: {dg_evs:?}"
    );
    let post_downgrade_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ForwardMessage {
            source_scope_id: secret_dm_scope,
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: secret_msg_id,
            target_peer: Some(bob_id),
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: None,
            hide_original_sender: false,
            forwarded_sender_name: None,
            forwarded_original_time: None,
        },
    )
    .await;
    assert!(
        post_downgrade_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::Error { code, .. } if code == "forward_not_allowed")),
        "forwarding a Secret message after downgrading its chat to Common must STILL be rejected with forward_not_allowed, got: {post_downgrade_evs:?}"
    );

    // 5d. Forwarding an expired TTL message MUST be rejected!
    let ttl_msg_id = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::SendDirectMessage {
            peer: bob_id,
            chat_id: Some(chat_id),
            privacy_level: PrivacyLevel::Common,
            body: "ephemeral ttl msg".into(),
            reply_to: None,
            large_file_strategy: None,
            voice_meta: None,
            link_preview: None,
            ttl_secs: Some(1),
        },
    )
    .await
    .into_iter()
    .find_map(|e| match e {
        DaemonEvent::MessageReceived { msg_id, .. } => Some(msg_id),
        _ => None,
    })
    .unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let expired_fwd_evs = post_cmd(
        alice_cmd_url.clone(),
        alice_tok.clone(),
        ClientCommand::ForwardMessage {
            source_scope_id: dm_scope,
            source_channel_id: DEFAULT_DM_CHANNEL_ID,
            source_msg_id: ttl_msg_id,
            target_peer: Some(bob_id),
            target_chat_id: None,
            target_guild_id: None,
            target_channel_id: None,
            target_group_id: None,
            hide_original_sender: false,
            forwarded_sender_name: None,
            forwarded_original_time: None,
        },
    )
    .await;
    assert!(
        expired_fwd_evs
            .iter()
            .any(|e| matches!(e, DaemonEvent::Error { message, .. } if message.contains("expired"))),
        "forwarding an expired TTL message must be rejected, got: {expired_fwd_evs:?}"
    );

    alice_ipc.handle.abort();
    bob_ipc.handle.abort();
    node_task.abort();
}
