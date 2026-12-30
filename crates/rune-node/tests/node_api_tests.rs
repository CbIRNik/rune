use std::{
    collections::BTreeSet,
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use rune_core::{
    blob::encrypt_blob,
    guild::{
        NewGuildParams, ROLE_ID_ADMIN, ROLE_ID_MEMBER, create_genesis_guild_config,
        sign_envelope_delete, sign_guild_config_update, sign_knock_request, verify_knock_request,
    },
    identity::{
        encrypt_vault_blob, sign_account_tombstone, sign_device_certificate,
        sign_node_access_ticket, sign_user_profile_card,
    },
    keys::{DeviceKeyPair, IdentityKeyPair, MasterSeed, SeedWordCount},
};
use rune_node::{
    api::{
        HEADER_ACCESS_TICKET, HEADER_PUBKEY, HEADER_SIGNATURE, HEADER_TIMESTAMP, build_router,
    },
    config::{ByteSize, NodeConfig},
    keys::NodeKeyPair,
    service::{NodeInfoResponse, NodeService, canonical_auth_bytes},
    storage::NodeStorage,
    ws::NodePushEvent,
};
use rune_proto::{
    AccountTombstone, Envelope, EnvelopeKind, ExploreGuildEntry, GuildRuneLink, Hash32,
    HistoryVisibility, JoinPolicy, KnockRequest, MessageId, NodeAccessTicket, NodeEndpoint,
    ProfileVaultBlob, RuneLink, SocialGraph, UserProfileCard,
};
use tempfile::TempDir;
use tokio_tungstenite::{connect_async, tungstenite::Message as TungMsg};

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn spawn_test_node(cfg: NodeConfig) -> (SocketAddr, NodeKeyPair, tokio::task::JoinHandle<()>) {
    let kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let kp_clone = NodeKeyPair::from_secret_bytes(kp.to_secret_bytes());
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let svc = NodeService::new(cfg, kp, storage);
    let app = build_router(svc);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, kp_clone, handle)
}

fn signed_headers(
    id: &IdentityKeyPair,
    method: &str,
    path: &str,
    body: &[u8],
    ticket: Option<&NodeAccessTicket>,
) -> reqwest::header::HeaderMap {
    let ts = now_secs();
    let msg = canonical_auth_bytes(method, path, ts, body);
    let sig = id.sign(&msg);
    let mut map = reqwest::header::HeaderMap::new();
    map.insert(HEADER_PUBKEY, id.public_key().to_hex().parse().unwrap());
    map.insert(HEADER_TIMESTAMP, ts.to_string().parse().unwrap());
    map.insert(HEADER_SIGNATURE, sig.to_hex().parse().unwrap());
    if let Some(t) = ticket {
        let b64 = URL_SAFE_NO_PAD.encode(postcard::to_allocvec(t).unwrap());
        map.insert(HEADER_ACCESS_TICKET, b64.parse().unwrap());
    }
    map
}

#[tokio::test]
async fn public_node_full_http_ws_flow_and_security_checks() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = NodeConfig::public_preset(tmp.path().to_path_buf(), None);
    cfg.storage.max_stored_blob_bytes = ByteSize(64 * 1024); // 64 KB cap
    let (addr, node_kp, server_handle) = spawn_test_node(cfg).await;
    let base = format!("http://{addr}");
    let http = Client::new();

    // 1. Health & /v1/info
    assert_eq!(
        http.get(format!("{base}/health")).send().await.unwrap().status(),
        StatusCode::OK
    );
    let info: NodeInfoResponse = http
        .get(format!("{base}/v1/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info.node_id, node_kp.node_id());
    assert!(info.accepting_new_guilds);
    assert_eq!(info.max_stored_blob_bytes, 64 * 1024);

    // 2. Create Alice (owner) and Bob (member) + Charlie (outsider).
    let (s_a, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_b, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_c, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = s_a.derive_identity_keypair().unwrap();
    let bob = s_b.derive_identity_keypair().unwrap();
    let charlie = s_c.derive_identity_keypair().unwrap();
    let alice_vk = s_a.derive_vault_key().unwrap();

    // 3. Alice creates a private guild genesis config and submits it.
    let node_ep = NodeEndpoint {
        node_id: node_kp.node_id(),
        relay_url: None,
        api_url: Some(base.clone()),
        direct_addrs: vec![],
    };
    let (_gkp, v1) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "<script>alert(1)</script>".into(),
            description: "Test".into(),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();
    let ghex = v1.guild_id.0.to_hex();
    let res = http
        .put(format!("{base}/v1/guilds/{ghex}/config"))
        .json(&v1)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // 4. Web invite landing page MUST strictly HTML-escape XSS payloads & set CSP!
    let guild_link = RuneLink::Guild(GuildRuneLink {
        guild_id: v1.guild_id,
        guild_name_hint: Some("<script>alert(1)</script>".into()),
        primary_node: node_ep,
        backup_nodes: vec![],
        relays: vec![],
        invite_ticket: None,
    });
    let join_url = guild_link.to_web_join_url(&base).unwrap();
    let html_resp = http.get(&join_url).send().await.unwrap();
    assert_eq!(html_resp.status(), StatusCode::OK);
    assert!(html_resp.headers().get("content-security-policy").is_some());
    let html = html_resp.text().await.unwrap();
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;"));

    // 5. Alice promotes Bob to Member (v2).
    let mut v2_draft = v1.clone();
    v2_draft
        .member_roles
        .insert(bob.rune_id(), BTreeSet::from([ROLE_ID_MEMBER]));
    let v2 = sign_guild_config_update(&v1, v2_draft, &alice).unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{ghex}/config"))
            .json(&v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 6. Security check: Bob tries to forge v3 making himself Admin -> 403 Forbidden!
    let mut forged = v2.clone();
    forged.version = 3;
    forged.prev_hash = v2.config_hash().unwrap();
    forged.signed_by = bob.rune_id();
    forged
        .member_roles
        .insert(bob.rune_id(), BTreeSet::from([ROLE_ID_ADMIN]));
    let forged_bytes = forged.canonical_signing_bytes().unwrap();
    forged.signature = bob.sign(&forged_bytes);
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{ghex}/config"))
            .json(&forged)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 7. WebSocket real-time subscription: Bob connects, authenticates, subscribes to guild.
    let (mut ws, _) = connect_async(format!("ws://{addr}/v1/ws")).await.unwrap();
    let ws_ts = now_secs();
    let ws_sig = bob.sign(&canonical_auth_bytes("WS", "/v1/ws", ws_ts, &[]));
    ws.send(TungMsg::Text(
        serde_json::json!({
            "type": "auth",
            "pubkey": bob.public_key(),
            "timestamp": ws_ts,
            "signature": ws_sig,
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let auth_ack: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(auth_ack, NodePushEvent::Authenticated { .. }));

    ws.send(TungMsg::Text(
        serde_json::json!({ "type": "subscribe_guild", "guild_id": v1.guild_id })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let sub_ack: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(sub_ack, NodePushEvent::Subscribed { .. }));

    // 8. Alice posts an encrypted envelope -> Bob receives it LIVE via WebSocket!
    let env_path = format!("/v1/guilds/{ghex}/envelopes");
    let msg_id = MessageId::new();
    let env = Envelope {
        guild_id: v1.guild_id,
        seq: 0,
        msg_id,
        prev_hash: Hash32::ZERO,
        sender_pubkey: alice.rune_id(),
        mls_epoch: 1,
        kind: EnvelopeKind::MlsApplication,
        ciphertext: b"mls-ciphertext-hello".to_vec(),
        created_at: now_secs(),
        expires_at: None,
    };
    let env_body = serde_json::to_vec(&env).unwrap();
    let post_res = http
        .post(format!("{base}{env_path}"))
        .headers(signed_headers(&alice, "POST", &env_path, &env_body, None))
        .body(env_body)
        .send()
        .await
        .unwrap();
    assert_eq!(post_res.status(), StatusCode::CREATED);

    let ws_ev: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    match ws_ev {
        NodePushEvent::Envelope { envelope } => {
            assert_eq!(envelope.seq, 1);
            assert_eq!(envelope.msg_id, msg_id);
        }
        other => panic!("expected live Envelope push, got {other:?}"),
    }

    // 9. Security check: Charlie (outsider) cannot read private guild envelopes -> 403!
    let charlie_fetch = http
        .get(format!("{base}{env_path}"))
        .headers(signed_headers(&charlie, "GET", &env_path, &[], None))
        .send()
        .await
        .unwrap();
    assert_eq!(charlie_fetch.status(), StatusCode::FORBIDDEN);

    // 10. Security check: Bob (normal member) cannot delete Alice's message -> 403; Alice CAN -> 204!
    let bad_del = sign_envelope_delete(&bob, v1.guild_id, msg_id, now_secs()).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/guilds/{ghex}/envelopes/delete"))
            .json(&bad_del)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let good_del = sign_envelope_delete(&alice, v1.guild_id, msg_id, now_secs()).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/guilds/{ghex}/envelopes/delete"))
            .json(&good_del)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    let del_push: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(del_push, NodePushEvent::EnvelopeDeleted { msg_id: id, .. } if id == msg_id));

    // 11. Blob upload: within limit succeeds & downloads; > max_stored_blob_bytes rejected (413)!
    let small_blob = encrypt_blob(&vec![0x55; 1024]).unwrap();
    let bpath = format!("/v1/guilds/{ghex}/blobs/{}", small_blob.blob_id.0.to_hex());
    assert_eq!(
        http.put(format!("{base}{bpath}"))
            .headers(signed_headers(&alice, "PUT", &bpath, &small_blob.ciphertext, None))
            .body(small_blob.ciphertext.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    // Private guild blob MUST reject unauthenticated & non-member downloads (IDOR fix),
    // while authenticated guild member Alice downloads it cleanly!
    let dl_path = format!("/v1/blobs/{}", small_blob.blob_id.0.to_hex());
    assert_eq!(
        http.get(format!("{base}{dl_path}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.get(format!("{base}{dl_path}"))
            .headers(signed_headers(&charlie, "GET", &dl_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let downloaded = http
        .get(format!("{base}{dl_path}"))
        .headers(signed_headers(&alice, "GET", &dl_path, &[], None))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(downloaded.as_ref(), small_blob.ciphertext.as_slice());

    let huge_blob = encrypt_blob(&vec![0x66; 80 * 1024]).unwrap();
    let huge_path = format!("/v1/guilds/{ghex}/blobs/{}", huge_blob.blob_id.0.to_hex());
    let huge_res = http
        .put(format!("{base}{huge_path}"))
        .headers(signed_headers(&alice, "PUT", &huge_path, &huge_blob.ciphertext, None))
        .body(huge_blob.ciphertext)
        .send()
        .await
        .unwrap();
    assert_eq!(huge_res.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 12. Security check: Alice bans Bob -> Bob's active WebSocket immediately receives access_revoked!
    let mut v3_draft = v2.clone();
    v3_draft.banned.insert(bob.rune_id());
    let v3 = sign_guild_config_update(&v2, v3_draft, &alice).unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{ghex}/config"))
            .json(&v3)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let revoked_ev: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(
        revoked_ev,
        NodePushEvent::Error { ref code, .. } if code == "access_revoked"
    ));

    // 13. Mailbox isolation: Bob cannot read Alice's mailbox; Alice can!
    let mb_path = format!("/v1/mailboxes/{}", alice.rune_id().to_hex());
    let mb_body = serde_json::to_vec(&serde_json::json!({
        "msg_id": MessageId::new(),
        "ciphertext": [1, 2, 3, 4],
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}{mb_path}"))
            .headers(signed_headers(&charlie, "POST", &mb_path, &mb_body, None))
            .body(mb_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.get(format!("{base}{mb_path}"))
            .headers(signed_headers(&charlie, "GET", &mb_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.get(format!("{base}{mb_path}"))
            .headers(signed_headers(&alice, "GET", &mb_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 14. Vault upload + AccountTombstone -> 410 Gone carrying signed tombstone for offline devices!
    let graph = SocialGraph::new("Alice", now_secs());
    let vault = encrypt_vault_blob(&alice, &alice_vk, &graph).unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/vaults"))
            .json(&vault)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    let vault_path = format!("/v1/vaults/{}", alice.rune_id().to_hex());
    // Unauthenticated & non-owner vault scraping MUST be rejected even on a Public node!
    assert_eq!(
        http.get(format!("{base}{vault_path}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.get(format!("{base}{vault_path}"))
            .headers(signed_headers(&bob, "GET", &vault_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let fetched_vault: ProfileVaultBlob = http
        .get(format!("{base}{vault_path}"))
        .headers(signed_headers(&alice, "GET", &vault_path, &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched_vault, vault);

    let tombstone = sign_account_tombstone(&alice, now_secs()).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/tombstones"))
            .json(&tombstone)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    // Reconnecting offline device of Alice hits her mailbox -> gets 410 Gone WITH verified AccountTombstone!
    let gone_resp = http
        .get(format!("{base}{mb_path}"))
        .headers(signed_headers(&alice, "GET", &mb_path, &[], None))
        .send()
        .await
        .unwrap();
    assert_eq!(gone_resp.status(), StatusCode::GONE);
    let gone_json: serde_json::Value = gone_resp.json().await.unwrap();
    let returned_ts: AccountTombstone =
        serde_json::from_value(gone_json["tombstone"].clone()).unwrap();
    assert_eq!(returned_ts, tombstone);

    server_handle.abort();
}

#[tokio::test]
async fn private_node_enforces_owner_and_access_ticket_admission() {
    let tmp = TempDir::new().unwrap();
    let (s_owner, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_friend, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_stranger, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = s_owner.derive_identity_keypair().unwrap();
    let friend = s_friend.derive_identity_keypair().unwrap();
    let stranger = s_stranger.derive_identity_keypair().unwrap();

    let cfg = NodeConfig::private_preset(tmp.path().to_path_buf(), Some(owner.rune_id()));
    let (addr, node_kp, server_handle) = spawn_test_node(cfg).await;
    let base = format!("http://{addr}");
    let http = Client::new();

    // Stranger without ticket cannot upload vault or push mailbox -> 403 Forbidden!
    let stranger_vk = s_stranger.derive_vault_key().unwrap();
    let stranger_vault =
        encrypt_vault_blob(&stranger, &stranger_vk, &SocialGraph::new("Stranger", now_secs()))
            .unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/vaults"))
            .json(&stranger_vault)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Owner issues a signed NodeAccessTicket specifically for Friend -> Friend succeeds!
    let ticket = sign_node_access_ticket(
        &owner,
        node_kp.node_id(),
        Some(friend.rune_id()),
        Some(now_secs() + 3600),
    )
    .unwrap();
    let friend_vk = s_friend.derive_vault_key().unwrap();
    let friend_vault =
        encrypt_vault_blob(&friend, &friend_vk, &SocialGraph::new("Friend", now_secs())).unwrap();
    let ticket_b64 = URL_SAFE_NO_PAD.encode(postcard::to_allocvec(&ticket).unwrap());

    assert_eq!(
        http.put(format!("{base}/v1/vaults"))
            .header(HEADER_ACCESS_TICKET, &ticket_b64)
            .json(&friend_vault)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    // Stranger trying to reuse Friend's ticket -> 403 Forbidden!
    assert_eq!(
        http.put(format!("{base}/v1/vaults"))
            .header(HEADER_ACCESS_TICKET, &ticket_b64)
            .json(&stranger_vault)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Private node /v1/explore requires auth (401 unauthenticated, 200 for owner).
    assert_eq!(
        http.get(format!("{base}/v1/explore"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.get(format!("{base}/v1/explore"))
            .headers(signed_headers(&owner, "GET", "/v1/explore", &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    server_handle.abort();
}

#[tokio::test]
async fn v11_ttl_profiles_knocks_and_explore_http_endpoints() {
    let tmp = TempDir::new().unwrap();
    let cfg = NodeConfig::public_preset(tmp.path().to_path_buf(), None);
    let kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let node_id = kp.node_id();
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let svc = NodeService::new(cfg, kp, storage);
    let app = build_router(svc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");
    let http = Client::new();

    let (s_a, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_b, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_c, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = s_a.derive_identity_keypair().unwrap();
    let bob = s_b.derive_identity_keypair().unwrap();
    let charlie = s_c.derive_identity_keypair().unwrap();
    let alice_dev = DeviceKeyPair::generate();

    let node_ep = NodeEndpoint {
        node_id,
        relay_url: None,
        api_url: Some(base.clone()),
        direct_addrs: vec![],
    };

    // 1. Create one Public, one Knock (with Bob as normal Member), and one Private guild.
    let (_, pub_g) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "Rune Public".into(),
            description: "Open community".into(),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            join_policy: JoinPolicy::Public,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: true,
            failover_timeout_secs: 30,
            now: now_secs(),
        },
    )
    .unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{}/config", pub_g.guild_id.0.to_hex()))
            .json(&pub_g)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let (_, knock_v1) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "Knock Citadel".into(),
            description: "Moderated guild".into(),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            join_policy: JoinPolicy::Knock,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();
    let mut knock_v2_draft = knock_v1.clone();
    knock_v2_draft
        .member_roles
        .insert(bob.rune_id(), BTreeSet::from([ROLE_ID_MEMBER]));
    let knock_v2 = sign_guild_config_update(&knock_v1, knock_v2_draft, &alice).unwrap();
    let khex = knock_v1.guild_id.0.to_hex();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{khex}/config"))
            .json(&knock_v1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{khex}/config"))
            .json(&knock_v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let (_, priv_g) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "Hidden Vault".into(),
            description: "Secret".into(),
            primary_node: node_ep,
            backup_nodes: vec![],
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();
    let phex = priv_g.guild_id.0.to_hex();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{phex}/config"))
            .json(&priv_g)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 2. GET /v1/explore returns Public & Knock, NEVER Private!
    let explored: Vec<ExploreGuildEntry> = http
        .get(format!("{base}/v1/explore"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(explored.len(), 2);
    assert!(explored.iter().all(|g| g.guild_id != priv_g.guild_id));

    let filtered: Vec<ExploreGuildEntry> = http
        .get(format!("{base}/v1/explore?q=citadel"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].guild_id, knock_v1.guild_id);

    // 3. TTL envelope: past expires_at rejected (400); future expires_at stored then shredded!
    let env_path = format!("/v1/guilds/{khex}/envelopes");
    let expired_env = Envelope {
        guild_id: knock_v1.guild_id,
        seq: 0,
        msg_id: MessageId::new(),
        prev_hash: Hash32::ZERO,
        sender_pubkey: alice.rune_id(),
        mls_epoch: 1,
        kind: EnvelopeKind::MlsApplication,
        ciphertext: b"already-expired".to_vec(),
        created_at: now_secs(),
        expires_at: Some(now_secs() - 10),
    };
    let expired_body = serde_json::to_vec(&expired_env).unwrap();
    assert_eq!(
        http.post(format!("{base}{env_path}"))
            .headers(signed_headers(&alice, "POST", &env_path, &expired_body, None))
            .body(expired_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let ttl_msg_id = MessageId::new();
    let future_exp = now_secs() + 60;
    let ttl_env = Envelope {
        guild_id: knock_v1.guild_id,
        seq: 0,
        msg_id: ttl_msg_id,
        prev_hash: Hash32::ZERO,
        sender_pubkey: alice.rune_id(),
        mls_epoch: 1,
        kind: EnvelopeKind::MlsApplication,
        ciphertext: b"ephemeral-ct".to_vec(),
        created_at: now_secs(),
        expires_at: Some(future_exp),
    };
    let ttl_body = serde_json::to_vec(&ttl_env).unwrap();
    assert_eq!(
        http.post(format!("{base}{env_path}"))
            .headers(signed_headers(&alice, "POST", &env_path, &ttl_body, None))
            .body(ttl_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    // Simulate time passing beyond `future_exp` -> ciphertext shredded to Tombstone!
    assert_eq!(svc.purge_expired_envelopes(future_exp + 1).await.unwrap(), 1);
    let fetched: Vec<Envelope> = http
        .get(format!("{base}{env_path}"))
        .headers(signed_headers(&alice, "GET", &env_path, &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].msg_id, ttl_msg_id);
    assert_eq!(fetched[0].kind, EnvelopeKind::Tombstone);
    assert!(fetched[0].ciphertext.is_empty());

    // 4. Knock workflow: Charlie knocks on Knock guild -> 201, Private guild -> 403!
    let knock_req = sign_knock_request(&charlie, knock_v1.guild_id, "Hey Alice!", now_secs() - 5).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/guilds/{khex}/knock"))
            .json(&knock_req)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let priv_knock = sign_knock_request(&charlie, priv_g.guild_id, "Sneak", now_secs()).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/guilds/{phex}/knock"))
            .json(&priv_knock)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Regular member Bob cannot list knocks (403); owner Alice CAN (200) and signature verifies!
    let klist_path = format!("/v1/guilds/{khex}/knock");
    assert_eq!(
        http.get(format!("{base}{klist_path}"))
            .headers(signed_headers(&bob, "GET", &klist_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let knocks: Vec<KnockRequest> = http
        .get(format!("{base}{klist_path}"))
        .headers(signed_headers(&alice, "GET", &klist_path, &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(knocks.len(), 1);
    assert_eq!(knocks[0].applicant, charlie.rune_id());
    verify_knock_request(&knocks[0]).unwrap();

    // Owner deletes knock -> 204!
    let kdel_path = format!("/v1/guilds/{khex}/knock/{}", charlie.rune_id().to_hex());
    assert_eq!(
        http.delete(format!("{base}{kdel_path}"))
            .headers(signed_headers(&alice, "DELETE", &kdel_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    // 5. UserProfileCard: PUT /v1/profiles, GET /v1/profiles/{id}, rollback 409, forged 401!
    let cert = sign_device_certificate(&alice, &alice_dev, "MacBook", now_secs()).unwrap();
    let card_v2 = sign_user_profile_card(
        &alice,
        2,
        "Alice",
        "Builder",
        None,
        vec![cert.clone()],
        vec![],
        now_secs(),
    )
    .unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/profiles"))
            .json(&card_v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    let got_card: UserProfileCard = http
        .get(format!("{base}/v1/profiles/{}", alice.rune_id().to_hex()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got_card, card_v2);

    // Rollback to v1 -> 409 Conflict!
    let card_v1 =
        sign_user_profile_card(&alice, 1, "Old", "", None, vec![cert], vec![], now_secs()).unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/profiles"))
            .json(&card_v1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    // Forged signature -> 401 Unauthorized!
    let mut forged_card = card_v2.clone();
    forged_card.version = 3;
    forged_card.display_name = "Hacked".into();
    assert_eq!(
        http.put(format!("{base}/v1/profiles"))
            .json(&forged_card)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    server_handle.abort();
}

#[tokio::test]
async fn node_hybrid_self_update_via_peer_mirror_snapshot_and_atomic_swap() {
    use rune_node::updater::{NodeUpdateOptions, NodeUpdateOutcome, run_node_update};
    use rune_updater::manifest::{
        DEFAULT_CHUNK_SIZE, ReleaseManifest, TrustedReleaseKey, compute_artifact_metadata,
        current_node_platform_artifact_keys, parse_signing_key_hex,
    };

    let work = TempDir::new().unwrap();
    let sk_hex = "99".repeat(32);
    let sk = parse_signing_key_hex(&sk_hex).unwrap();
    let vk_hex = hex::encode(sk.verifying_key().to_bytes());
    let trusted_key = TrustedReleaseKey::from_hex("node-upd-key", &vk_hex).unwrap();

    // 1. Build a real .tar.gz containing a fake new `rune-node` binary (padded >300 KiB for multi-chunk BLAKE3!)
    let pkg_src = work.path().join("pkg-src");
    std::fs::create_dir_all(&pkg_src).unwrap();
    let mut new_bin_bytes = b"#!/bin/sh\necho rune-node 9.9.9\n# ".to_vec();
    new_bin_bytes.extend((0usize..(320 * 1024)).map(|i| b'a' + (i % 26) as u8));
    std::fs::write(pkg_src.join("rune-node"), &new_bin_bytes).unwrap();

    let tarball_path = work.path().join("rune-node-9.9.9-linux-x86_64.tar.gz");
    let tar_status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&tarball_path)
        .arg("-C")
        .arg(&pkg_src)
        .arg("rune-node")
        .status()
        .unwrap();
    assert!(tar_status.success());
    let tarball_bytes = std::fs::read(&tarball_path).unwrap();

    let node_key = current_node_platform_artifact_keys()[0].to_string();
    let art_meta = compute_artifact_metadata(
        &tarball_path,
        "http://127.0.0.1:1/unreachable-github/rune-node-9.9.9-linux-x86_64.tar.gz".into(),
        DEFAULT_CHUNK_SIZE,
    )
    .unwrap();
    let mut artifacts = std::collections::BTreeMap::new();
    artifacts.insert(node_key.clone(), art_meta.clone());
    let mut manifest = ReleaseManifest {
        version: "9.9.9".into(),
        min_protocol_version: 1,
        published_at: "2026-12-25T21:20:00Z".into(),
        changelog: "Node hybrid self-update test".into(),
        artifacts,
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    manifest
        .sign(&sk, Some(trusted_key.key_id.clone()))
        .unwrap();

    // 2. Start a peer mirror `rune-node` with `mirror_releases = true` holding the signed release
    let peer_dir = TempDir::new().unwrap();
    let mut peer_cfg = NodeConfig::public_preset(peer_dir.path().to_path_buf(), None);
    peer_cfg.node.mirror_releases = true;
    let peer_kp = NodeKeyPair::load_or_generate(&peer_cfg.key_path()).unwrap();
    let peer_storage = NodeStorage::open(&peer_cfg.db_path(), &peer_cfg.blobs_dir())
        .await
        .unwrap();
    let peer_svc = NodeService::new(peer_cfg, peer_kp, peer_storage)
        .with_trusted_release_keys(vec![trusted_key.clone()]);
    peer_svc.put_release_manifest(manifest.clone()).unwrap();
    peer_svc
        .put_release_artifact(&art_meta.blake3, &tarball_bytes)
        .unwrap();

    let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer_listener.local_addr().unwrap();
    let peer_handle = tokio::spawn(async move {
        let _ = axum::serve(peer_listener, build_router(peer_svc)).await;
    });
    let peer_url = format!("http://{peer_addr}");

    // 3. Prepare target node installation (SQLite DB + `node.toml` with `mirror_releases = true` + old binary)
    let target_dir = TempDir::new().unwrap();
    let cfg_path = target_dir.path().join("node.toml");
    let mut target_cfg = NodeConfig::public_preset(target_dir.path().join("data"), None);
    target_cfg.node.mirror_releases = true;
    target_cfg.save_toml(&cfg_path).unwrap();
    let _target_storage = NodeStorage::open(&target_cfg.db_path(), &target_cfg.blobs_dir())
        .await
        .unwrap();

    let target_bin = target_dir.path().join("rune-node");
    std::fs::write(&target_bin, b"old-binary-v0.1.2").unwrap();

    // 4. First verify `--check-only` discovers v9.9.9 from the P2P mirror when GitHub URL fails!
    let check_outcome = run_node_update(NodeUpdateOptions {
        config_path: Some(cfg_path.clone()),
        current_version: "0.1.2".into(),
        manifest_url: "http://127.0.0.1:1/unreachable-github/latest.json".into(),
        peer_mirror_urls: vec![peer_url.clone()],
        trusted_keys: vec![trusted_key.clone()],
        target_binary: target_bin.clone(),
        check_only: true,
        sync_mirror: true,
        restart_service: None,
        skip_exec_smoke_test: true,
    })
    .await
    .unwrap();
    assert!(matches!(
        check_outcome,
        NodeUpdateOutcome::UpdateAvailable {
            ref latest_version,
            ref source,
            ..
        } if latest_version == "9.9.9" && source == "node_mirror_p2p"
    ));

    // 5. Run full 1-command update -> falls back to P2P mirror, creates SQLite snapshot, atomically swaps binary, syncs mirror!
    let updated = run_node_update(NodeUpdateOptions {
        config_path: Some(cfg_path.clone()),
        current_version: "0.1.2".into(),
        manifest_url: "http://127.0.0.1:1/unreachable-github/latest.json".into(),
        peer_mirror_urls: vec![peer_url.clone()],
        trusted_keys: vec![trusted_key.clone()],
        target_binary: target_bin.clone(),
        check_only: false,
        sync_mirror: true,
        restart_service: None,
        skip_exec_smoke_test: true,
    })
    .await
    .unwrap();

    match updated {
        NodeUpdateOutcome::Updated {
            previous_version,
            new_version,
            source,
            db_backup_path,
            mirror_synced,
            ..
        } => {
            assert_eq!(previous_version, "0.1.2");
            assert_eq!(new_version, "9.9.9");
            assert_eq!(source, "node_mirror_p2p");
            assert!(db_backup_path.unwrap().is_file());
            assert_eq!(mirror_synced, 1);
        }
        other => panic!("expected Updated outcome, got {other:?}"),
    }
    assert_eq!(std::fs::read(&target_bin).unwrap(), new_bin_bytes);

    peer_handle.abort();
}

#[tokio::test]
async fn audit_security_v2_anti_replay_vault_conflict_and_private_voice_authz() {
    use rune_node::{
        api::{HEADER_NONCE, HEADER_SIGNATURE_V2},
        service::canonical_auth_v2_bytes,
    };

    let (owner_seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner_id = owner_seed.derive_identity_keypair().unwrap();
    let (stranger_seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let stranger_id = stranger_seed.derive_identity_keypair().unwrap();

    // 1. Private node: unticketed stranger MUST be rejected on voice room & call signal endpoints!
    let priv_tmp = TempDir::new().unwrap();
    let priv_cfg =
        NodeConfig::private_preset(priv_tmp.path().to_path_buf(), Some(owner_id.rune_id()));
    let (priv_addr, priv_kp, priv_handle) = spawn_test_node(priv_cfg).await;
    let priv_base = format!("http://{priv_addr}");
    let http = Client::new();

    let voice_path = "/v1/voice/peers";
    let res_voice = http
        .get(format!("{priv_base}{voice_path}?room_id=dm-test-room"))
        .headers(signed_headers(&stranger_id, "GET", voice_path, &[], None))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res_voice.status(),
        StatusCode::FORBIDDEN,
        "stranger without ticket must not read private node voice room"
    );

    let sig_body = serde_json::to_vec(&serde_json::json!({
        "room_id": "dm-test-room",
        "target": owner_id.rune_id(),
        "signal_json": "{\"type\":\"offer\"}",
    }))
    .unwrap();
    let res_sig = http
        .post(format!("{priv_base}/v1/voice/signal"))
        .headers(signed_headers(
            &stranger_id,
            "POST",
            "/v1/voice/signal",
            &sig_body,
            None,
        ))
        .body(sig_body)
        .send()
        .await
        .unwrap();
    assert_eq!(
        res_sig.status(),
        StatusCode::FORBIDDEN,
        "stranger without ticket must not push call signals to private node"
    );

    // 2. V2 query-bound auth + anti-replay nonce check (same nonce rejected on replay, tampered query rejected!)
    let ts = now_secs();
    let nonce = "test-nonce-0123456789abcdef";
    let path_and_query = "/v1/voice/peers?room_id=dm-room-alpha";
    let v1_msg = canonical_auth_bytes("GET", "/v1/voice/peers", ts, &[]);
    let v2_msg = canonical_auth_v2_bytes("GET", path_and_query, ts, nonce, &[]);
    let mut v2_headers = reqwest::header::HeaderMap::new();
    v2_headers.insert(HEADER_PUBKEY, owner_id.public_key().to_hex().parse().unwrap());
    v2_headers.insert(HEADER_TIMESTAMP, ts.to_string().parse().unwrap());
    v2_headers.insert(
        HEADER_SIGNATURE,
        owner_id.sign(&v1_msg).to_hex().parse().unwrap(),
    );
    v2_headers.insert(HEADER_NONCE, nonce.parse().unwrap());
    v2_headers.insert(
        HEADER_SIGNATURE_V2,
        owner_id.sign(&v2_msg).to_hex().parse().unwrap(),
    );

    // Tampered query string with v2 signature signed for another query MUST fail!
    let tampered_res = http
        .get(format!("{priv_base}/v1/voice/peers?room_id=dm-room-tampered"))
        .headers(v2_headers.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(tampered_res.status(), StatusCode::UNAUTHORIZED);

    // Exact query succeeds the first time...
    let ok_res = http
        .get(format!("{priv_base}{path_and_query}"))
        .headers(v2_headers.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);

    // ...and exact same nonce replayed a second time MUST be rejected!
    let replay_res = http
        .get(format!("{priv_base}{path_and_query}"))
        .headers(v2_headers)
        .send()
        .await
        .unwrap();
    assert_eq!(replay_res.status(), StatusCode::UNAUTHORIZED);

    // 3. Vault same-version conflict check: idempotent retry -> 204, divergent same-version payload -> 409!
    let vault_key = owner_seed.derive_vault_key().unwrap();
    let mut g1 = SocialGraph::new("Owner", now_secs());
    g1.version = 1;
    let blob1 = encrypt_vault_blob(&owner_id, &vault_key, &g1).unwrap();

    let put1 = http
        .put(format!("{priv_base}/v1/vaults"))
        .json(&blob1)
        .send()
        .await
        .unwrap();
    assert_eq!(put1.status(), StatusCode::NO_CONTENT);

    // Idempotent exact retry at version 1 -> 204
    let put1_retry = http
        .put(format!("{priv_base}/v1/vaults"))
        .json(&blob1)
        .send()
        .await
        .unwrap();
    assert_eq!(put1_retry.status(), StatusCode::NO_CONTENT);

    // Divergent payload still claiming version 1 -> 409 Conflict!
    let mut g1_div = SocialGraph::new("Owner-Diverged", now_secs());
    g1_div.version = 1;
    g1_div.known_nodes.push(NodeEndpoint {
        node_id: priv_kp.node_id(),
        relay_url: None,
        api_url: Some("https://divergent.example".into()),
        direct_addrs: vec![],
    });
    let blob1_div = encrypt_vault_blob(&owner_id, &vault_key, &g1_div).unwrap();
    let put_conflict = http
        .put(format!("{priv_base}/v1/vaults"))
        .json(&blob1_div)
        .send()
        .await
        .unwrap();
    assert_eq!(put_conflict.status(), StatusCode::CONFLICT);

    // 4. Call signaling queue must preserve SDP `offer` under heavy ICE candidate bursts (>130 ICE packets)!
    let offer_body = serde_json::to_vec(&serde_json::json!({
        "room_id": "voice:dm:burst-test",
        "target": owner_id.rune_id(),
        "signal_json": "{\"kind\":\"offer\",\"sdp\":{\"type\":\"offer\",\"sdp\":\"v=0\"}}",
    }))
    .unwrap();
    let offer_res = http
        .post(format!("{priv_base}/v1/voice/signal"))
        .headers(signed_headers(
            &owner_id,
            "POST",
            "/v1/voice/signal",
            &offer_body,
            None,
        ))
        .body(offer_body)
        .send()
        .await
        .unwrap();
    assert_eq!(offer_res.status(), StatusCode::NO_CONTENT);

    for i in 0..140 {
        let ice_body = serde_json::to_vec(&serde_json::json!({
            "room_id": "voice:dm:burst-test",
            "target": owner_id.rune_id(),
            "signal_json": format!("{{\"kind\":\"ice\",\"candidate\":{{\"candidate\":\"cand-{i}\"}}}}"),
        }))
        .unwrap();
        let ice_res = http
            .post(format!("{priv_base}/v1/voice/signal"))
            .headers(signed_headers(
                &owner_id,
                "POST",
                "/v1/voice/signal",
                &ice_body,
                None,
            ))
            .body(ice_body)
            .send()
            .await
            .unwrap();
        assert_eq!(ice_res.status(), StatusCode::NO_CONTENT);
    }

    let poll_res = http
        .get(format!("{priv_base}/v1/voice/signal/poll?room_id=voice:dm:burst-test"))
        .headers(signed_headers(
            &owner_id,
            "GET",
            "/v1/voice/signal/poll",
            &[],
            None,
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(poll_res.status(), StatusCode::OK);
    let polled: Vec<serde_json::Value> = poll_res.json().await.unwrap();
    assert!(
        polled.iter().any(|p| p["signal_json"]
            .as_str()
            .is_some_and(|s| s.contains("\"kind\":\"offer\""))),
        "SDP offer must NEVER be evicted by an ICE candidate burst"
    );

    priv_handle.abort();
}

#[tokio::test]
async fn stable_node_rejects_canary_manifest_mirroring() {
    use ed25519_dalek::SigningKey;
    use rune_updater::manifest::{ReleaseManifest, TrustedReleaseKey};
    use std::collections::BTreeMap;

    let sk = SigningKey::from_bytes(&[0x42; 32]);
    let vk_hex = hex::encode(sk.verifying_key().to_bytes());
    let trusted_key = TrustedReleaseKey::from_hex("canary-test-key", &vk_hex).unwrap();

    let mut canary_manifest = ReleaseManifest {
        version: "0.1.24-canary.1".into(),
        min_protocol_version: 1,
        published_at: "2026-12-28T16:00:00Z".into(),
        changelog: "Canary build".into(),
        artifacts: BTreeMap::new(),
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    canary_manifest
        .sign(&sk, Some(trusted_key.key_id.clone()))
        .unwrap();

    let tmp = TempDir::new().unwrap();
    let mut cfg = NodeConfig::public_preset(tmp.path().join("stable-node"), None);
    cfg.node.mirror_releases = true;
    cfg.node.update_manifest_url = None;
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let svc = NodeService::new(cfg, NodeKeyPair::generate(), storage)
        .with_trusted_release_keys(vec![trusted_key]);

    let err = svc.put_release_manifest(canary_manifest).unwrap_err();
    assert!(
        err.to_string().contains("pre-release/canary"),
        "expected stable node to refuse canary manifest, got: {err}"
    );
}

#[tokio::test]
async fn embedded_turn_stun_auth_relay_and_anti_ssrf_e2e() {
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use tokio::net::UdpSocket;
    use turn::client::{Client as TurnClient, ClientConfig as TurnClientConfig};
    use webrtc_util::Conn;

    let tmp = TempDir::new().unwrap();
    let owner = IdentityKeyPair::from_secret_bytes([0x11; 32]);
    let outsider = IdentityKeyPair::from_secret_bytes([0x22; 32]);

    let mut cfg = NodeConfig::private_preset(tmp.path().join("turn-node"), Some(owner.rune_id()));
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();

    // 1. Start embedded TURN with loopback relay enabled ONLY for localhost media-relay E2E test.
    let turn_srv = rune_node::turn::EmbeddedTurnServer::start_custom(
        "127.0.0.1:0",
        "127.0.0.1".into(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "rune".into(),
        51000,
        51200,
        16,
        3600,
        true,
        true,
    )
    .await
    .unwrap();
    let turn_port = turn_srv.bound_addr().port();

    let svc = NodeService::new(cfg.clone(), NodeKeyPair::generate(), storage)
        .with_turn_runtime(turn_srv.runtime_info());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(svc)).await;
    });

    let http = Client::new();

    // 2. `/v1/info` advertises embedded TURN availability and port.
    let info: NodeInfoResponse = http
        .get(format!("{base}/v1/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(info.turn_enabled);
    assert_eq!(info.turn_port, Some(turn_port));

    // 3. Unauthenticated request to `/v1/voice/ice` is rejected (401),
    //    and outsider without NodeAccessTicket on private node is rejected (403).
    let unauth = http.get(format!("{base}/v1/voice/ice")).send().await.unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let forbidden = http
        .get(format!("{base}/v1/voice/ice"))
        .headers(signed_headers(&outsider, "GET", "/v1/voice/ice", &[], None))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 4. Owner fetches real ephemeral STUN + TURN credentials via `/v1/voice/ice`.
    let ice_resp = http
        .get(format!("{base}/v1/voice/ice"))
        .headers(signed_headers(&owner, "GET", "/v1/voice/ice", &[], None))
        .send()
        .await
        .unwrap();
    assert_eq!(ice_resp.status(), StatusCode::OK);
    let servers: Vec<rune_proto::IceServerCredential> = ice_resp.json().await.unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].urls, vec![format!("stun:127.0.0.1:{turn_port}")]);
    let turn_entry = &servers[1];
    assert_eq!(
        turn_entry.urls,
        vec![
            format!("turn:127.0.0.1:{turn_port}?transport=udp"),
            format!("turn:127.0.0.1:{turn_port}?transport=tcp"),
        ]
    );
    let username = turn_entry.username.clone().unwrap();
    let password = turn_entry.credential.clone().unwrap();
    assert!(turn_entry.ttl_secs >= 60);

    // 5. Real STUN Binding + TURN Allocate + UDP media relay end-to-end!
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let turn_addr = format!("127.0.0.1:{turn_port}");
    let turn_client = TurnClient::new(TurnClientConfig {
        stun_serv_addr: turn_addr.clone(),
        turn_serv_addr: turn_addr.clone(),
        username: username.clone(),
        password: password.clone(),
        realm: "rune".into(),
        software: "rune-test".into(),
        rto_in_ms: 0,
        conn: client_sock,
        vnet: None,
    })
    .await
    .unwrap();
    turn_client.listen().await.unwrap();

    // STUN binding succeeds
    let mapped = turn_client.send_binding_request().await.unwrap();
    assert_eq!(mapped.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));

    // TURN allocation succeeds inside configured port range
    let relay_conn = turn_client.allocate().await.unwrap();
    let relayed_addr = relay_conn.local_addr().unwrap();
    assert!((51000..=51200).contains(&relayed_addr.port()));

    // Relay a real UDP datagram from TURN client -> peer socket
    let peer_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer_sock.local_addr().unwrap();
    relay_conn
        .send_to(b"hello-through-rune-turn", peer_addr)
        .await
        .unwrap();
    let mut recv_buf = [0u8; 64];
    let (n, from_addr) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        peer_sock.recv_from(&mut recv_buf),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&recv_buf[..n], b"hello-through-rune-turn");
    assert_eq!(from_addr.port(), relayed_addr.port());

    turn_client.close().await.unwrap();
    turn_srv.close().await.unwrap();

    // 6. Production anti-SSRF mode (`allow_loopback = false`): relaying to 127.0.0.1 MUST be blocked!
    let strict_turn = rune_node::turn::EmbeddedTurnServer::start_custom(
        "127.0.0.1:0",
        "127.0.0.1".into(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "rune".into(),
        51201,
        51400,
        8,
        3600,
        false,
        false,
    )
    .await
    .unwrap();
    let strict_port = strict_turn.bound_addr().port();
    let strict_creds = strict_turn
        .runtime_info()
        .issue_ice_servers("node".into())
        .unwrap();
    let strict_user = strict_creds[1].username.clone().unwrap();
    let strict_pass = strict_creds[1].credential.clone().unwrap();

    let c2_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let strict_addr = format!("127.0.0.1:{strict_port}");
    let c2 = TurnClient::new(TurnClientConfig {
        stun_serv_addr: strict_addr.clone(),
        turn_serv_addr: strict_addr,
        username: strict_user,
        password: strict_pass,
        realm: "rune".into(),
        software: "rune-ssrf-test".into(),
        rto_in_ms: 0,
        conn: c2_sock,
        vnet: None,
    })
    .await
    .unwrap();
    c2.listen().await.unwrap();
    let strict_relay = c2.allocate().await.unwrap();
    let victim_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let victim_addr = victim_sock.local_addr().unwrap();
    let _ = strict_relay.send_to(b"ssrf-probe", victim_addr).await;
    let recv_res = tokio::time::timeout(
        std::time::Duration::from_millis(350),
        victim_sock.recv_from(&mut recv_buf),
    )
    .await;
    assert!(
        recv_res.is_err(),
        "anti-SSRF filter MUST drop TURN packets targeted at loopback 127.0.0.1"
    );

    c2.close().await.unwrap();
    strict_turn.close().await.unwrap();
    cfg.turn.enabled = false;
    handle.abort();
}

#[tokio::test]
async fn embedded_turn_relay_hairpin_tcp_udp_and_send_indication_burst_e2e() {
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use tokio::net::{TcpStream, UdpSocket};
    use turn::client::{Client as TurnClient, ClientConfig as TurnClientConfig};
    use turn::stream::stream_conn;
    use webrtc_util::Conn;

    let turn_srv = rune_node::turn::EmbeddedTurnServer::start_custom(
        "127.0.0.1:0",
        "127.0.0.1".into(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "rune".into(),
        51401,
        51600,
        16,
        3600,
        false,
        true,
    )
    .await
    .unwrap();
    let runtime = turn_srv.runtime_info();
    assert!(runtime.tcp_enabled, "embedded TURN MUST expose TCP fallback");
    let turn_port = turn_srv.bound_addr().port();
    let turn_addr = format!("127.0.0.1:{turn_port}");
    let creds = runtime.issue_ice_servers("node".into()).unwrap();
    assert_eq!(
        creds[1].urls,
        vec![
            format!("turn:127.0.0.1:{turn_port}?transport=udp"),
            format!("turn:127.0.0.1:{turn_port}?transport=tcp"),
        ]
    );
    let username = creds[1].username.clone().unwrap();
    let password = creds[1].credential.clone().unwrap();

    // Client A connects via TURN-over-TCP (RFC 8656 §12.5 stream framing)
    let tcp_stream = TcpStream::connect(&turn_addr).await.unwrap();
    tcp_stream.set_nodelay(true).unwrap();
    let tcp_local = tcp_stream.local_addr().unwrap();
    let tcp_peer = tcp_stream.peer_addr().unwrap();
    let client_a = TurnClient::new(TurnClientConfig {
        stun_serv_addr: turn_addr.clone(),
        turn_serv_addr: turn_addr.clone(),
        username: username.clone(),
        password: password.clone(),
        realm: "rune".into(),
        software: "rune-tcp-test".into(),
        rto_in_ms: 0,
        conn: stream_conn(tcp_stream, tcp_local, tcp_peer),
        vnet: None,
    })
    .await
    .unwrap();
    client_a.listen().await.unwrap();
    let relay_a = client_a.allocate().await.unwrap();
    let relay_a_addr = relay_a.local_addr().unwrap();

    // Client B connects via TURN-over-UDP to the exact same server
    let udp_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let client_b = TurnClient::new(TurnClientConfig {
        stun_serv_addr: turn_addr.clone(),
        turn_serv_addr: turn_addr,
        username,
        password,
        realm: "rune".into(),
        software: "rune-udp-test".into(),
        rto_in_ms: 0,
        conn: udp_sock,
        vnet: None,
    })
    .await
    .unwrap();
    client_b.listen().await.unwrap();
    let relay_b = client_b.allocate().await.unwrap();
    let relay_b_addr = relay_b.local_addr().unwrap();

    assert_ne!(relay_a_addr.port(), relay_b_addr.port());
    assert_eq!(turn_srv.active_allocations(), 2);

    // Establish permissions on both sides by exchanging initial hairpin packets (`SendIndication` -> `DataIndication`)
    // and then verify a 25-packet burst crosses TCP <-> UDP relay hairpinning with ZERO rate-limit drops!
    relay_b
        .send_to(b"bootstrap-b-to-a", relay_a_addr)
        .await
        .unwrap();
    relay_a
        .send_to(b"bootstrap-a-to-b", relay_b_addr)
        .await
        .unwrap();
    let mut buf = [0u8; 256];
    let (n, from_a) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        relay_b.recv_from(&mut buf),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&buf[..n], b"bootstrap-a-to-b");
    assert_eq!(from_a.port(), relay_a_addr.port());

    for i in 0u32..25 {
        let payload = format!("hairpin-pkt-{i}");
        relay_a
            .send_to(payload.as_bytes(), relay_b_addr)
            .await
            .unwrap();
        let (n, src) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            relay_b.recv_from(&mut buf),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&buf[..n], payload.as_bytes());
        assert_eq!(src.port(), relay_a_addr.port());

        let reply = format!("reply-pkt-{i}");
        relay_b
            .send_to(reply.as_bytes(), relay_a_addr)
            .await
            .unwrap();
        let (rn, rsrc) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            relay_a.recv_from(&mut buf),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&buf[..rn], reply.as_bytes());
        assert_eq!(rsrc.port(), relay_b_addr.port());
    }

    client_a.close().await.unwrap();
    client_b.close().await.unwrap();
    turn_srv.close().await.unwrap();
}

#[tokio::test]
async fn audit_p0_p1_node_fixes_hot_cache_mailbox_seq_idor_ws_turn_relay_and_voice() {
    use rune_core::{
        mls::MlsClient,
        voice::sign_voice_state,
    };
    use rune_node::{
        api::{HEADER_NONCE, HEADER_SIGNATURE_V2},
        service::canonical_auth_v2_bytes,
    };

    let tmp = TempDir::new().unwrap();
    let cfg = NodeConfig::public_preset(tmp.path().join("pub-node"), None);
    let (addr, node_kp, handle) = spawn_test_node(cfg).await;
    let base = format!("http://{addr}");
    let http = Client::new();

    let (s_a, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_b, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = s_a.derive_identity_keypair().unwrap();
    let bob = s_b.derive_identity_keypair().unwrap();

    // 1. Mailbox monotonic seq NEVER resets after `purge_mailbox`!
    let mb_path = format!("/v1/mailboxes/{}", alice.rune_id().to_hex());
    let mut last_seq = 0u64;
    for i in 0..3 {
        let body = serde_json::to_vec(&serde_json::json!({
            "msg_id": MessageId::new(),
            "ciphertext": vec![i as u8; 8],
        }))
        .unwrap();
        let resp = http
            .post(format!("{base}{mb_path}"))
            .headers(signed_headers(&bob, "POST", &mb_path, &body, None))
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let j: serde_json::Value = resp.json().await.unwrap();
        last_seq = j["seq"].as_u64().unwrap();
    }
    assert_eq!(last_seq, 3);
    assert_eq!(
        http.delete(format!("{base}{mb_path}"))
            .headers(signed_headers(&alice, "DELETE", &mb_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let post_purge_body = serde_json::to_vec(&serde_json::json!({
        "msg_id": MessageId::new(),
        "ciphertext": vec![9u8; 8],
    }))
    .unwrap();
    let after_purge = http
        .post(format!("{base}{mb_path}"))
        .headers(signed_headers(&bob, "POST", &mb_path, &post_purge_body, None))
        .body(post_purge_body)
        .send()
        .await
        .unwrap();
    assert_eq!(after_purge.status(), StatusCode::CREATED);
    let next_seq = after_purge.json::<serde_json::Value>().await.unwrap()["seq"]
        .as_u64()
        .unwrap();
    assert_eq!(next_seq, 4, "mailbox seq MUST NOT reset to 1 after purge!");

    // 2. Private guild config IDOR on Public node: outsider Bob gets 403 Forbidden!
    let node_ep = NodeEndpoint {
        node_id: node_kp.node_id(),
        relay_url: None,
        api_url: Some(base.clone()),
        direct_addrs: vec![],
    };
    let (_gkp, priv_g) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "Private Vault Guild".into(),
            description: "Secret".into(),
            primary_node: node_ep,
            backup_nodes: vec![],
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();
    let ghex = priv_g.guild_id.0.to_hex();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{ghex}/config"))
            .json(&priv_g)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let cfg_path = format!("/v1/guilds/{ghex}/config");
    assert_eq!(
        http.get(format!("{base}{cfg_path}"))
            .headers(signed_headers(&bob, "GET", &cfg_path, &[], None))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
        "outsider must NOT read Private guild config even on Public node!"
    );

    // 3. No hot_cache poisoning: 215 envelopes with expired TTL inside first 200 STILL paginates past 200!
    let env_path = format!("/v1/guilds/{ghex}/envelopes");
    for i in 0..215u64 {
        let env = Envelope {
            guild_id: priv_g.guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: alice.rune_id(),
            mls_epoch: 1,
            kind: EnvelopeKind::MlsApplication,
            ciphertext: format!("msg-{i}").into_bytes(),
            created_at: now_secs(),
            expires_at: if i == 5 { Some(now_secs() + 1) } else { None },
        };
        let b = serde_json::to_vec(&env).unwrap();
        let st = http
            .post(format!("{base}{env_path}"))
            .headers(signed_headers(&alice, "POST", &env_path, &b, None))
            .body(b)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(st, StatusCode::CREATED);
    }
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let p1: Vec<Envelope> = http
        .get(format!("{base}{env_path}?after_seq=0&limit=200"))
        .headers(signed_headers(&alice, "GET", &env_path, &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(p1.len() >= 199);
    let p2: Vec<Envelope> = http
        .get(format!("{base}{env_path}?after_seq=200&limit=200"))
        .headers(signed_headers(&alice, "GET", &env_path, &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p2.len(), 15, "envelopes 201..=215 MUST NOT be hidden!");

    // 4. KeyPackage upload rejects unsigned/spoofed credentials and accepts certified KeyPackage!
    let bob_dev = DeviceKeyPair::generate();
    let spoofed_mls = MlsClient::new(alice.rune_id(), bob_dev.device_id()).unwrap();
    let spoofed_kp = spoofed_mls.generate_key_package().unwrap();
    let bad_kp_body = serde_json::to_vec(&serde_json::json!({
        "device_id": bob_dev.device_id().0,
        "raw_key_package": spoofed_kp,
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/key-packages"))
            .headers(signed_headers(&bob, "POST", "/v1/key-packages", &bad_kp_body, None))
            .body(bad_kp_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let bob_cert = sign_device_certificate(&bob, &bob_dev, "BobMac", now_secs()).unwrap();
    let good_mls = MlsClient::new_certified(&bob_dev, bob_cert).unwrap();
    let good_kp = good_mls.generate_key_package().unwrap();
    let good_kp_body = serde_json::to_vec(&serde_json::json!({
        "device_id": bob_dev.device_id().0,
        "raw_key_package": good_kp,
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/key-packages"))
            .headers(signed_headers(&bob, "POST", "/v1/key-packages", &good_kp_body, None))
            .body(good_kp_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    // 5. Pure-v2 HTTP auth (NO legacy v1 signature) works AND rejects replay!
    let ts = now_secs();
    let nonce = "pure-v2-nonce-abcdef123456";
    let pq = format!("{env_path}?after_seq=200&limit=10");
    let v2_sig = alice.sign(&canonical_auth_v2_bytes("GET", &pq, ts, nonce, &[]));
    let mut pure_v2 = reqwest::header::HeaderMap::new();
    pure_v2.insert(HEADER_PUBKEY, alice.public_key().to_hex().parse().unwrap());
    pure_v2.insert(HEADER_TIMESTAMP, ts.to_string().parse().unwrap());
    pure_v2.insert(HEADER_NONCE, nonce.parse().unwrap());
    pure_v2.insert(HEADER_SIGNATURE_V2, v2_sig.to_hex().parse().unwrap());
    assert_eq!(
        http.get(format!("{base}{pq}"))
            .headers(pure_v2.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!("{base}{pq}"))
            .headers(pure_v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // 6. Multi-device Ephemeral Relay per-device cursors: devA polling does NOT erase packet for devB!
    let relay_push_path = format!("/v1/relay/{}", alice.rune_id().to_hex());
    let relay_body = serde_json::to_vec(&serde_json::json!({
        "payload": [1, 2, 3, 4, 5],
        "require_online": false,
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}{relay_push_path}"))
            .headers(signed_headers(&bob, "POST", &relay_push_path, &relay_body, None))
            .body(relay_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );
    let poll_path = format!("/v1/relay/{}/poll", alice.rune_id().to_hex());
    let dev_a_pkts: Vec<serde_json::Value> = http
        .get(format!("{base}{poll_path}"))
        .headers(signed_headers(&alice, "GET", &poll_path, &[], None))
        .header("x-rune-device-id", "dev-A")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_a_pkts.len(), 1);
    let dev_a_again: Vec<serde_json::Value> = http
        .get(format!("{base}{poll_path}"))
        .headers(signed_headers(&alice, "GET", &poll_path, &[], None))
        .header("x-rune-device-id", "dev-A")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_a_again.len(), 0, "Device A must not see duplicate packets on second poll");
    let dev_b_pkts: Vec<serde_json::Value> = http
        .get(format!("{base}{poll_path}"))
        .headers(signed_headers(&alice, "GET", &poll_path, &[], None))
        .header("x-rune-device-id", "dev-B")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        dev_b_pkts.len(),
        1,
        "Device B MUST still receive ephemeral relay packet after Device A polled!"
    );

    // 7. Multi-device VoiceState: old device leaving MUST NOT evict transferred new device!
    let dev1 = DeviceKeyPair::generate();
    let dev2 = DeviceKeyPair::generate();
    let c1 = sign_device_certificate(&alice, &dev1, "Mac1", now_secs()).unwrap();
    let c2 = sign_device_certificate(&alice, &dev2, "Mac2", now_secs()).unwrap();
    let vs1 = sign_voice_state(&dev1, c1.clone(), "voice:dm:room1", 10, true, false, false, false, now_secs()).unwrap();
    let vs2 = sign_voice_state(&dev2, c2, "voice:dm:room1", 20, true, false, false, false, now_secs()).unwrap();
    let vs1_leave = sign_voice_state(&dev1, c1, "voice:dm:room1", 30, false, false, false, false, now_secs()).unwrap();
    for st in [&vs1, &vs2, &vs1_leave] {
        let b = serde_json::to_vec(st).unwrap();
        assert_eq!(
            http.post(format!("{base}/v1/voice/state"))
                .header("content-type", "application/json")
                .headers(signed_headers(&alice, "POST", "/v1/voice/state", &b, None))
                .body(b)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }
    let peers: Vec<rune_proto::VoiceState> = http
        .get(format!("{base}/v1/voice/peers?room_id=voice:dm:room1"))
        .headers(signed_headers(&alice, "GET", "/v1/voice/peers", &[], None))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].device_id, dev2.device_id());

    handle.abort();

    // 8. Private node WS admission check: unadmitted stranger MUST be rejected on WS Auth!
    let priv_cfg = NodeConfig::private_preset(tmp.path().join("priv-ws-node"), Some(alice.rune_id()));
    let (p_addr, _p_kp, p_handle) = spawn_test_node(priv_cfg).await;
    let (mut ws, _) = connect_async(format!("ws://{p_addr}/v1/ws")).await.unwrap();
    let ws_ts = now_secs();
    let ws_nonce = "ws-nonce-xyz-123";
    let ws_sig = bob.sign(&canonical_auth_v2_bytes("WS", "/v1/ws", ws_ts, ws_nonce, &[]));
    ws.send(TungMsg::Text(
        serde_json::json!({
            "type": "auth",
            "pubkey": bob.public_key(),
            "timestamp": ws_ts,
            "nonce": ws_nonce,
            "signature": ws_sig,
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ws_reply: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(
        matches!(ws_reply, NodePushEvent::Error { ref code, .. } if code == "forbidden"),
        "private node WS Auth MUST reject unadmitted stranger, got {ws_reply:?}"
    );
    p_handle.abort();
}

#[tokio::test]
async fn review_fixes_v2_auth_extension_room_switch_disconnect_and_garbage_group_info() {
    use rune_core::voice::sign_voice_state;
    use rune_node::{
        api::{HEADER_NONCE, HEADER_SIGNATURE_V2},
        service::canonical_auth_v2_bytes,
    };

    let tmp = TempDir::new().unwrap();
    let cfg = NodeConfig::public_preset(tmp.path().join("node-review"), None);
    let (addr, node_kp, handle) = spawn_test_node(cfg).await;
    let base = format!("http://{addr}");
    let http = Client::new();

    let (s_a, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_b, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = s_a.derive_identity_keypair().unwrap();
    let bob = s_b.derive_identity_keypair().unwrap();

    // 1. Forged v2 headers (garbage signature) MUST fail closed with 401 across ALL routes
    //    (including `/v1/updates/artifacts/{blake3}` AND `/v1/voice/peers`)!
    let mut forged = reqwest::header::HeaderMap::new();
    forged.insert(HEADER_PUBKEY, alice.public_key().to_hex().parse().unwrap());
    forged.insert(HEADER_TIMESTAMP, now_secs().to_string().parse().unwrap());
    forged.insert(HEADER_NONCE, "forged-nonce-1".parse().unwrap());
    forged.insert(HEADER_SIGNATURE_V2, "00".repeat(64).parse().unwrap());
    let r_voice = http
        .get(format!("{base}/v1/voice/peers?room_id=voice:dm:test"))
        .headers(forged.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r_voice.status(), StatusCode::UNAUTHORIZED);

    let fake_b3 = "ab".repeat(32);
    let r_rel = http
        .put(format!("{base}/v1/updates/artifacts/{fake_b3}"))
        .headers(forged)
        .body(b"evil".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(r_rel.status(), StatusCode::UNAUTHORIZED);

    // 2. Garbage `PUT /v1/guilds/{id}/group-info` MUST be rejected (cannot poison External Commit!).
    let (_gkp, gcfg) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "GroupInfo Validated Guild".into(),
            description: String::new(),
            primary_node: NodeEndpoint {
                node_id: node_kp.node_id(),
                relay_url: None,
                api_url: Some(base.clone()),
                direct_addrs: vec![],
            },
            backup_nodes: vec![],
            join_policy: JoinPolicy::Public,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 64 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();
    let gid = gcfg.guild_id;
    let gcfg_body = serde_json::to_vec(&gcfg).unwrap();
    assert_eq!(
        http.put(format!("{base}/v1/guilds/{}/config", gid.0))
            .header("content-type", "application/json")
            .headers(signed_headers(
                &alice,
                "PUT",
                &format!("/v1/guilds/{}/config", gid.0),
                &gcfg_body,
                None,
            ))
            .body(gcfg_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let bad_gi_body = serde_json::to_vec(&serde_json::json!({
        "epoch": 0,
        "raw_group_info": b"garbage-not-tls-group-info".to_vec(),
    }))
    .unwrap();
    let gi_path = format!("/v1/guilds/{}/group-info", gid.0);
    let gi_resp = http
        .put(format!("{base}{gi_path}"))
        .header("content-type", "application/json")
        .headers(signed_headers(&alice, "PUT", &gi_path, &bad_gi_body, None))
        .body(bad_gi_body)
        .send()
        .await
        .unwrap();
    assert_eq!(
        gi_resp.status(),
        StatusCode::BAD_REQUEST,
        "malformed GroupInfo bytes MUST be rejected"
    );

    // 3. Room-switch on live voice emits `VoicePeerDisconnected` (NOT an invalid mutated VoiceState!)
    //    to subscribers of the departed room, and WS resubscribe after unsubscribe works without dupes!
    let (mut ws, _) = connect_async(format!("ws://{addr}/v1/ws")).await.unwrap();
    let ws_ts = now_secs();
    let ws_nonce = "ws-review-nonce-1";
    let ws_sig = bob.sign(&canonical_auth_v2_bytes("WS", "/v1/ws", ws_ts, ws_nonce, &[]));
    ws.send(TungMsg::Text(
        serde_json::json!({
            "type": "auth",
            "pubkey": bob.public_key(),
            "timestamp": ws_ts,
            "nonce": ws_nonce,
            "signature": ws_sig,
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let _auth_ev: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();

    // Subscribe -> Unsubscribe -> Re-subscribe to voice:dm:roomA (verifies mux generation fix!)
    for msg in [
        serde_json::json!({"type": "subscribe_voice_room", "room_id": "voice:dm:roomA"}),
        serde_json::json!({"type": "unsubscribe_voice_room", "room_id": "voice:dm:roomA"}),
        serde_json::json!({"type": "subscribe_voice_room", "room_id": "voice:dm:roomA"}),
    ] {
        ws.send(TungMsg::Text(msg.to_string().into())).await.unwrap();
        let _ack = ws.next().await.unwrap().unwrap();
    }

    let dev = DeviceKeyPair::generate();
    let cert = sign_device_certificate(&alice, &dev, "Mac", now_secs()).unwrap();
    let vs_a = sign_voice_state(&dev, cert.clone(), "voice:dm:roomA", 1, true, false, false, false, now_secs()).unwrap();
    let vs_b = sign_voice_state(&dev, cert, "voice:dm:roomB", 2, true, false, false, false, now_secs()).unwrap();
    for st in [&vs_a, &vs_b] {
        let b = serde_json::to_vec(st).unwrap();
        assert_eq!(
            http.post(format!("{base}/v1/voice/state"))
                .header("content-type", "application/json")
                .headers(signed_headers(&alice, "POST", "/v1/voice/state", &b, None))
                .body(b)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }

    // Bob subscribed to roomA MUST receive: (1) VoiceStateUpdated(active=true), (2) VoicePeerDisconnected!
    let ev1: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let ev2: NodePushEvent =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(ev1, NodePushEvent::VoiceStateUpdated { ref state } if state.active && state.room_id == "voice:dm:roomA"));
    assert!(
        matches!(
            ev2,
            NodePushEvent::VoicePeerDisconnected { ref room_id, rune_id, device_id, .. }
                if room_id == "voice:dm:roomA" && rune_id == alice.rune_id() && device_id == dev.device_id()
        ),
        "room switch MUST publish VoicePeerDisconnected instead of invalidly mutating signed VoiceState, got {ev2:?}"
    );
    // And NO duplicate ev1/ev2 from leaked unsubscribed receiver!
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(120), ws.next())
            .await
            .is_err(),
        "unsubscribed WS receiver must not leak duplicate events after re-subscribe"
    );

    handle.abort();
}
