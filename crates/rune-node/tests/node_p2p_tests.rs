use std::time::{SystemTime, UNIX_EPOCH};

use iroh::{Endpoint, RelayMode, endpoint::presets};
use rune_core::{
    blob::{decrypt_blob, encrypt_blob},
    guild::{NewGuildParams, create_genesis_guild_config},
    identity::sign_account_tombstone,
    keys::{MasterSeed, SeedWordCount},
};
use rune_node::{
    config::{ByteSize, NodeConfig},
    keys::NodeKeyPair,
    p2p::{
        NodeP2pServer, QuicAuth, QuicRequest, QuicResponse, push_mailbox_auth_input,
        send_quic_request, upload_blob_auth_input,
    },
    service::NodeService,
    storage::NodeStorage,
};
use rune_proto::{
    Envelope, EnvelopeKind, Hash32, HistoryVisibility, JoinPolicy, MessageId, NodeEndpoint,
};
use tempfile::TempDir;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn iroh_quic_zero_n0_relay_direct_rpc_chunked_blobs_and_tombstone() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = NodeConfig::public_preset(tmp.path().to_path_buf(), None);
    cfg.storage.max_stored_blob_bytes = ByteSize(2 * 1024 * 1024);

    let node_kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let node_kp_for_p2p = NodeKeyPair::from_secret_bytes(node_kp.to_secret_bytes());
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let service = NodeService::new(cfg, node_kp, storage);

    // Bind rune-node iroh endpoint strictly offline (RelayMode::Disabled, NO n0 relays!).
    let server = NodeP2pServer::bind(
        service.clone(),
        &node_kp_for_p2p,
        Some("127.0.0.1:0".parse().unwrap()),
        vec![],
    )
    .await
    .unwrap();
    let server_ep = server.endpoint().clone();
    let server_addr = server.endpoint_addr();

    // Verify iroh EndpointId matches our NodeId cryptographically!
    assert_eq!(server_addr.id.as_bytes(), service.node_id().0.as_bytes());

    let accept_task = tokio::spawn(server.run_accept_loop());

    // Bind a pure offline client iroh endpoint (zero n0 relays!).
    let client_ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();

    let max_frame = 4 * 1024 * 1024;

    // 1. GetInfo over direct QUIC.
    match send_quic_request(&client_ep, server_addr.clone(), &QuicRequest::GetInfo, max_frame)
        .await
        .unwrap()
    {
        QuicResponse::Info(info) => {
            assert_eq!(info.node_id, service.node_id());
            assert!(info.accepting_new_guilds);
        }
        other => panic!("expected Info, got {other:?}"),
    }

    // 2. Submit genesis GuildConfig + Envelope over QUIC.
    let (s_alice, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = s_alice.derive_identity_keypair().unwrap();

    let (_gkp, gcfg) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "QUIC Guild".into(),
            description: "Direct P2P QUIC".into(),
            primary_node: NodeEndpoint {
                node_id: service.node_id(),
                relay_url: None,
                api_url: None,
                direct_addrs: vec![],
            },
            backup_nodes: vec![],
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 2 * 1024 * 1024,
            auto_failover: false,
            failover_timeout_secs: 0,
            now: now_secs(),
        },
    )
    .unwrap();

    assert!(matches!(
        send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::SubmitGuildConfig {
                config: Box::new(gcfg.clone()),
                ticket: None,
            },
            max_frame,
        )
        .await
        .unwrap(),
        QuicResponse::GuildConfig(_)
    ));

    let env = Envelope {
        guild_id: gcfg.guild_id,
        seq: 0,
        msg_id: MessageId::new(),
        prev_hash: Hash32::ZERO,
        sender_pubkey: alice.rune_id(),
        mls_epoch: 1,
        kind: EnvelopeKind::MlsApplication,
        ciphertext: b"quic-mls-ciphertext".to_vec(),
        created_at: now_secs(),
        expires_at: None,
    };
    let env_bytes = postcard::to_allocvec(&env).unwrap();
    let env_auth = QuicAuth::sign(&alice, "submit_envelope", &env_bytes, now_secs());

    match send_quic_request(
        &client_ep,
        server_addr.clone(),
        &QuicRequest::SubmitEnvelope {
            envelope: env.clone(),
            auth: env_auth,
        },
        max_frame,
    )
    .await
    .unwrap()
    {
        QuicResponse::Envelope(saved) => {
            assert_eq!(saved.seq, 1);
            assert_eq!(saved.msg_id, env.msg_id);
        }
        other => panic!("expected saved Envelope, got {other:?}"),
    }

    // 3. Upload a 320 KiB E2EE blob and download it in resumable 128 KiB chunks over QUIC!
    let original = vec![0x42u8; 320 * 1024];
    let enc_blob = encrypt_blob(&original).unwrap();
    let up_bound = upload_blob_auth_input(&gcfg.guild_id, &enc_blob.blob_id);
    let up_auth = QuicAuth::sign(&alice, "upload_blob", &up_bound, now_secs());
    assert!(matches!(
        send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::UploadBlob {
                guild_id: gcfg.guild_id,
                blob_id: enc_blob.blob_id,
                ciphertext: enc_blob.ciphertext.clone(),
                auth: up_auth,
                ticket: None,
            },
            max_frame,
        )
        .await
        .unwrap(),
        QuicResponse::Ok
    ));

    // Security check: PushMailbox cross-recipient replay fails cleanly!
    let (s_bob, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_charlie, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let bob_id = s_bob.derive_identity_keypair().unwrap().rune_id();
    let charlie_id = s_charlie.derive_identity_keypair().unwrap().rune_id();
    let dm_id = MessageId::new();
    let dm_ct = b"encrypted-dm".to_vec();
    let bob_auth = QuicAuth::sign(
        &alice,
        "push_mailbox",
        &push_mailbox_auth_input(&bob_id, &dm_id, &dm_ct),
        now_secs(),
    );
    // Replaying Bob's auth against Charlie MUST fail with `unauthorized`!
    assert!(matches!(
        send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::PushMailbox {
                recipient: charlie_id,
                msg_id: dm_id,
                ciphertext: dm_ct.clone(),
                auth: bob_auth.clone(),
                ticket: None,
            },
            max_frame,
        )
        .await
        .unwrap(),
        QuicResponse::Error { ref code, .. } if code == "unauthorized"
    ));
    // Sending to the actual signed recipient Bob succeeds!
    assert!(matches!(
        send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::PushMailbox {
                recipient: bob_id,
                msg_id: dm_id,
                ciphertext: dm_ct,
                auth: bob_auth,
                ticket: None,
            },
            max_frame,
        )
        .await
        .unwrap(),
        QuicResponse::MailboxSeq(1)
    ));

    // Reassemble via 3 resumable chunk fetches (authenticated as private guild member Alice!).
    let mut reassembled = Vec::new();
    let mut offset = 0u64;
    loop {
        let dl_auth = QuicAuth::sign(&alice, "download_blob_chunk", enc_blob.blob_id.0.as_bytes(), now_secs());
        match send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::DownloadBlobChunk {
                blob_id: enc_blob.blob_id,
                offset,
                len: 128 * 1024,
                auth: Some(dl_auth),
                ticket: None,
            },
            max_frame,
        )
        .await
        .unwrap()
        {
            QuicResponse::BlobChunk {
                total_size,
                offset: got_off,
                data,
            } => {
                assert_eq!(got_off, offset);
                reassembled.extend_from_slice(&data);
                offset += data.len() as u64;
                if offset >= total_size || data.is_empty() {
                    break;
                }
            }
            other => panic!("expected BlobChunk, got {other:?}"),
        }
    }
    let decrypted = decrypt_blob(
        &enc_blob.blob_id,
        &enc_blob.file_key,
        &enc_blob.nonce,
        &reassembled,
    )
    .unwrap();
    assert_eq!(decrypted, original);

    // 4. AccountTombstone over QUIC returns `QuicResponse::AccountDeleted { tombstone }` on next call!
    let ts = sign_account_tombstone(&alice, now_secs()).unwrap();
    assert!(matches!(
        send_quic_request(
            &client_ep,
            server_addr.clone(),
            &QuicRequest::SubmitAccountTombstone {
                tombstone: ts.clone(),
            },
            max_frame,
        )
        .await
        .unwrap(),
        QuicResponse::Ok
    ));

    let fetch_auth = QuicAuth::sign(&alice, "fetch_envelopes", gcfg.guild_id.0.as_bytes(), now_secs());
    match send_quic_request(
        &client_ep,
        server_addr.clone(),
        &QuicRequest::FetchEnvelopes {
            guild_id: gcfg.guild_id,
            after_seq: 0,
            limit: 10,
            auth: fetch_auth,
        },
        max_frame,
    )
    .await
    .unwrap()
    {
        QuicResponse::AccountDeleted {
            tombstone: Some(returned_ts),
        } => assert_eq!(returned_ts, ts),
        other => panic!("expected AccountDeleted with signed tombstone, got {other:?}"),
    }

    client_ep.close().await;
    server_ep.close().await;
    let _ = accept_task.await;
}
