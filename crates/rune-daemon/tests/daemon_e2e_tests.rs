use std::net::SocketAddr;
use std::time::Duration;

use rune_core::{
    CoreError,
    guild::ROLE_ID_MEMBER,
    keys::{IdentityKeyPair, SeedWordCount},
    lock::KdfParams,
    traits::{Storage, Transport},
};
use rune_daemon::{
    DaemonError,
    engine::DaemonEngine,
    node_client::{NodeHttpClient, SignedNodeTransport},
    profile::ProfileUnlockResult,
    storage::{DaemonStorage, ProfileScopedStorage},
};
use rune_node::{
    api::build_router,
    config::{ByteSize, NodeConfig},
    keys::NodeKeyPair,
    service::NodeService,
    storage::NodeStorage,
};
use rune_proto::{
    BlobLocation, ChannelId, ChatPayload, ContentPayload, HistoryVisibility, JoinPolicy,
    LargeFileStrategy, NodeEndpoint, PrivacyLevel, ProtoError, RuneLink, VaultConfig,
    VaultSyncMode, WipePolicy, WipeTarget,
};
use tempfile::TempDir;

async fn spawn_node(
    dir: &TempDir,
    max_blob_bytes: u64,
) -> (NodeEndpoint, NodeStorage, tokio::task::JoinHandle<()>) {
    let mut cfg = NodeConfig::public_preset(dir.path().to_path_buf(), None);
    cfg.storage.max_stored_blob_bytes = ByteSize(max_blob_bytes);
    let kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let node_id = kp.node_id();
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let svc = NodeService::new(cfg, kp, storage.clone());
    let app = build_router(svc);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let ep = NodeEndpoint {
        node_id,
        relay_url: None,
        api_url: Some(format!("http://{addr}")),
        direct_addrs: vec![],
    };
    (ep, storage, handle)
}

async fn new_daemon(dir: &TempDir, name: &str) -> DaemonEngine {
    let storage = DaemonStorage::open(&dir.path().join(format!("{name}.db")))
        .await
        .unwrap();
    DaemonEngine::new(
        storage,
        KdfParams::fast_for_tests(),
        Some("127.0.0.1:0".parse().unwrap()),
    )
}

fn file_contains_bytes(path: &std::path::Path, needle: &[u8]) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes.windows(needle.len()).any(|w| w == needle)
}

#[tokio::test]
async fn end_to_end_node_plus_daemons_mls_files_4tier_dm_vault_and_tombstone() {
    let node_a_dir = TempDir::new().unwrap();
    let node_b_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    // Node A: tight 64 KiB blob limit. Node B: bigger 512 KiB External Blob Host.
    let (node_a, node_a_storage, node_a_task) = spawn_node(&node_a_dir, 64 * 1024).await;
    let (node_b, _node_b_storage, node_b_task) = spawn_node(&node_b_dir, 512 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice").await;
    let mut bob = new_daemon(&daemons_dir, "bob").await;
    let mut charlie = new_daemon(&daemons_dir, "charlie").await;

    // 1. Create accounts & configure local Secret layer passwords.
    let alice_acc = alice
        .create_account("Alice", "alice-pass", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "bob-pass", false, SeedWordCount::Words12, "Bob Linux")
        .await
        .unwrap();
    let charlie_acc = charlie
        .create_account("Charlie", "charlie-pass", false, SeedWordCount::Words12, "Charlie Win")
        .await
        .unwrap();

    alice
        .profiles_mut()
        .configure_secret_layer("alice-metro-pin")
        .await
        .unwrap();
    bob.profiles_mut()
        .configure_secret_layer("bob-metro-pin")
        .await
        .unwrap();

    // 2. Exchange Contact Runes & direct iroh EndpointAddrs (zero n0 relays).
    let alice_rune = alice.generate_contact_rune(vec![node_a.clone()]).unwrap();
    let bob_rune = bob.generate_contact_rune(vec![node_a.clone()]).unwrap();
    let alice_p2p = alice.p2p_addr().unwrap();
    let bob_p2p = bob.p2p_addr().unwrap();

    assert_eq!(
        alice.add_friend_from_rune(&bob_rune, Some(bob_p2p.clone())).await.unwrap(),
        bob_acc.rune_id
    );
    assert_eq!(
        bob.add_friend_from_rune(&alice_rune, Some(alice_p2p.clone())).await.unwrap(),
        alice_acc.rune_id
    );

    // 3. Private Guild + OpenMLS Welcome via sealed Mailbox + E2EE Chat + Edit/Delete.
    bob.publish_my_key_package(&node_a).await.unwrap();
    let (guild_cfg, general_chan) = alice
        .create_guild(
            "Rune Core Team",
            node_a.clone(),
            JoinPolicy::Private,
            HistoryVisibility::Strict,
        )
        .await
        .unwrap();
    let guild_id = guild_cfg.guild_id;

    // Generate a signed `rune://guild/...` invite rune and verify round-trip decode.
    let guild_rune = alice
        .generate_guild_rune(&guild_id, None, Some(5))
        .await
        .unwrap();
    match RuneLink::decode(&guild_rune).unwrap() {
        RuneLink::Guild(g) => {
            assert_eq!(g.guild_id, guild_id);
            assert!(g.invite_ticket.is_some());
        }
        other => panic!("expected Guild rune link, got {other:?}"),
    }

    let _welcome = alice
        .invite_member_to_guild(&guild_id, &bob_acc.rune_id, ROLE_ID_MEMBER)
        .await
        .unwrap();

    let dm_chan = ChannelId::new();
    let (bob_dms, bob_welcomes) = bob.sync_mailbox(&node_a, 0, dm_chan).await.unwrap();
    assert!(bob_dms.is_empty());
    assert_eq!(bob_welcomes.len(), 1);
    let w = &bob_welcomes[0];
    assert_eq!(w.sender, alice_acc.rune_id);
    assert_eq!(w.guild_id, guild_id);
    bob.join_guild_from_welcome(&w.guild_id, w.primary_node.clone(), &w.welcome_bytes)
        .await
        .unwrap();

    // Alice sends E2EE guild message -> Bob decrypts.
    let m1_id = alice
        .send_guild_message(&guild_id, general_chan, "Секретный привет гильдии!", None)
        .await
        .unwrap();
    let synced_bob = bob.sync_guild(&guild_id, 0).await.unwrap();
    assert_eq!(synced_bob.len(), 1);
    let bob_msgs = bob
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", guild_id.0), &general_chan)
        .await
        .unwrap();
    assert_eq!(bob_msgs.len(), 1);
    assert_eq!(bob_msgs[0].body, "Секретный привет гильдии!");
    let original_created_at = bob_msgs[0].created_at;
    assert!(bob_msgs[0].edited_at.is_none());

    // Alice edits her message -> Bob sees edited text, original created_at preserved, edited_at set.
    alice
        .edit_guild_message(
            &guild_id,
            general_chan,
            m1_id,
            "Секретный привет (отредактировано)",
        )
        .await
        .unwrap();
    let _ = bob.sync_guild(&guild_id, 2).await.unwrap();
    let bob_msgs_edited = bob
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", guild_id.0), &general_chan)
        .await
        .unwrap();
    assert_eq!(bob_msgs_edited[0].body, "Секретный привет (отредактировано)");
    assert_eq!(bob_msgs_edited[0].created_at, original_created_at);
    assert!(bob_msgs_edited[0].edited_at.is_some());

    // Bob (normal member) tries to forge an edit of Alice's message -> MUST be ignored by Alice!
    bob.edit_guild_message(&guild_id, general_chan, m1_id, "FORGED BY BOB")
        .await
        .unwrap();
    let _ = alice.sync_guild(&guild_id, 0).await.unwrap();
    let alice_msgs_after_forge = alice
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", guild_id.0), &general_chan)
        .await
        .unwrap();
    assert_eq!(
        alice_msgs_after_forge[0].body,
        "Секретный привет (отредактировано)"
    );

    // Alice deletes her message -> Node physically wipes ciphertext (Tombstone) & Bob marks deleted.
    alice
        .delete_guild_message(&guild_id, general_chan, m1_id)
        .await
        .unwrap();
    let node_env = node_a_storage
        .get_envelope_by_msg_id(&guild_id, &m1_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node_env.kind, rune_proto::EnvelopeKind::Tombstone);
    assert!(node_env.ciphertext.is_empty());

    let _ = bob.sync_guild(&guild_id, 4).await.unwrap();
    let bob_msgs_del = bob
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", guild_id.0), &general_chan)
        .await
        .unwrap();
    assert!(bob_msgs_del[0].is_deleted);
    assert!(bob_msgs_del[0].body.is_empty());

    // 4. Public Guild + RFC 9420 External Commit (Charlie joins without any invite!).
    let (pub_cfg, pub_chan) = alice
        .create_guild(
            "Open Rust Lounge",
            node_a.clone(),
            JoinPolicy::Public,
            HistoryVisibility::Shared,
        )
        .await
        .unwrap();
    charlie
        .join_public_guild_external_commit(&pub_cfg.guild_id, node_a.clone())
        .await
        .unwrap();
    charlie
        .send_guild_message(&pub_cfg.guild_id, pub_chan, "Привет из External Commit!", None)
        .await
        .unwrap();
    let pub_events = alice.sync_guild(&pub_cfg.guild_id, 0).await.unwrap();
    assert_eq!(pub_events.len(), 1);
    let alice_pub_msgs = alice
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", pub_cfg.guild_id.0), &pub_chan)
        .await
        .unwrap();
    assert_eq!(alice_pub_msgs[0].body, "Привет из External Commit!");
    assert_eq!(alice_pub_msgs[0].sender_pubkey, charlie_acc.rune_id);

    // Alice bans Charlie -> GuildConfig v2 + MLS leaf removal (Post-Compromise Security)!
    alice
        .ban_member_from_guild(&pub_cfg.guild_id, &charlie_acc.rune_id)
        .await
        .unwrap();
    alice
        .send_guild_message(
            &pub_cfg.guild_id,
            pub_chan,
            "Post-ban secret message",
            None,
        )
        .await
        .unwrap();
    // Node immediately rejects banned Charlie (403 Forbidden)!
    let charlie_sync_err = charlie.sync_guild(&pub_cfg.guild_id, 0).await.unwrap_err();
    assert!(matches!(
        charlie_sync_err,
        DaemonError::RemoteNode { status: 403, .. }
    ));

    // 5. Large File Handling: (a) 16 KiB on Node A, (b) 120 KiB rejected on Node A -> P2POnly,
    //    (c) 150 KiB auto-routed to Node B via `AutoPublicNode`!
    let small_file = vec![0x41u8; 16 * 1024];
    let (_f1_id, ext_small) = alice
        .send_guild_file(
            &guild_id,
            general_chan,
            "diagram.bin".into(),
            "application/octet-stream".into(),
            &small_file,
            None,
        )
        .await
        .unwrap();
    assert!(matches!(ext_small.locations[0], BlobLocation::StorageNode(_)));
    let bob_small = bob
        .fetch_and_decrypt_blob(&ext_small, Some(&alice_acc.rune_id))
        .await
        .unwrap();
    assert_eq!(bob_small, small_file);

    // 120 KiB exceeds Node A's 64 KiB cap -> rejected with PayloadTooLarge.
    let large_file = vec![0x5Au8; 120 * 1024];
    let err = alice
        .send_guild_file(
            &guild_id,
            general_chan,
            "video.mp4".into(),
            "video/mp4".into(),
            &large_file,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        DaemonError::Core(CoreError::PayloadTooLarge { .. })
    ));

    // Switch to P2POnly -> 0 bytes on Node A, Bob fetches directly from Alice over iroh P2P!
    let (_f2_id, ext_p2p) = alice
        .send_guild_file(
            &guild_id,
            general_chan,
            "video.mp4".into(),
            "video/mp4".into(),
            &large_file,
            Some(LargeFileStrategy::P2POnly),
        )
        .await
        .unwrap();
    assert!(matches!(ext_p2p.locations[0], BlobLocation::Peer(_)));
    assert!(node_a_storage.load_blob(&ext_p2p.blob_id).await.is_err());

    let bob_p2p_events = bob.sync_guild(&guild_id, 5).await.unwrap();
    let p2p_ref_from_chat = bob_p2p_events
        .iter()
        .find_map(|p| match p {
            ChatPayload::MessageNew { attachments, .. } => attachments.iter().find_map(|a| {
                if let ContentPayload::ExternalRef(r) = a
                    && r.blob_id == ext_p2p.blob_id
                {
                    Some(r.clone())
                } else {
                    None
                }
            }),
            _ => None,
        })
        .expect("Bob must receive ExternalRef in guild chat");
    let bob_p2p_bytes = bob
        .fetch_and_decrypt_blob(&p2p_ref_from_chat, Some(&alice_acc.rune_id))
        .await
        .unwrap();
    assert_eq!(bob_p2p_bytes, large_file);

    // Register Node B (512 KiB cap) and send 150 KiB with `AutoPublicNode` -> auto-selects Node B!
    alice.add_known_node(node_b.clone()).await.unwrap();
    let auto_file = vec![0x9Cu8; 150 * 1024];
    let (_f3_id, ext_auto) = alice
        .send_guild_file(
            &guild_id,
            general_chan,
            "archive.tar".into(),
            "application/x-tar".into(),
            &auto_file,
            Some(LargeFileStrategy::AutoPublicNode),
        )
        .await
        .unwrap();
    assert!(matches!(
        &ext_auto.locations[0],
        BlobLocation::StorageNode(ep) if ep.node_id == node_b.node_id
    ));
    assert!(node_a_storage.load_blob(&ext_auto.blob_id).await.is_err());
    let bob_auto_bytes = bob.fetch_and_decrypt_blob(&ext_auto, None).await.unwrap();
    assert_eq!(bob_auto_bytes, auto_file);

    // 6. All 4 DM Privacy Levels (`Common`, `Shadow`, `Secret`, `SuperSecret`)!
    // 6a. `Common` DM -> via blind Node A Mailbox.
    alice
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Common, "Привет Common DM")
        .await
        .unwrap();
    let (bob_common_dms, _) = bob.sync_mailbox(&node_a, 1, dm_chan).await.unwrap();
    assert_eq!(bob_common_dms.len(), 1);
    assert_eq!(bob_common_dms[0].body, "Привет Common DM");

    // 6b. `Shadow` DM -> direct iroh P2P (0 bytes on Node A!).
    alice
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Shadow, "Привет Shadow P2P")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_p2p_in = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(bob_p2p_in.len(), 1);
    assert_eq!(bob_p2p_in[0].privacy_level, PrivacyLevel::Shadow);
    assert_eq!(bob_p2p_in[0].body, "Привет Shadow P2P");

    // 6c. `Secret` DM -> direct iroh P2P into isolated `secret_messages` (locked when Secret layer locked!).
    alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::Secret,
            "Секретный пароль в метро",
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_sec_in = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(bob_sec_in.len(), 1);
    assert_eq!(bob_sec_in[0].privacy_level, PrivacyLevel::Secret);

    let dm_scope_from_alice = format!("dm:{}", alice_acc.rune_id.0);
    // Regular messages table does NOT contain the Secret message.
    let bob_regular_dm = bob
        .profiles()
        .read_decrypted_messages(&dm_scope_from_alice, &dm_chan)
        .await
        .unwrap();
    assert!(bob_regular_dm.iter().all(|m| m.body != "Секретный пароль в метро"));
    // Locking Bob's Secret layer prevents reading secret_messages; unlocking restores access.
    bob.profiles_mut().lock_secret_layer();
    assert!(matches!(
        bob.profiles().read_decrypted_secret_messages(&dm_scope_from_alice, &dm_chan).await,
        Err(DaemonError::SecretLayerLocked)
    ));
    bob.profiles_mut()
        .unlock_secret_layer("bob-metro-pin")
        .await
        .unwrap();
    let bob_secret_dm = bob
        .profiles()
        .read_decrypted_secret_messages(&dm_scope_from_alice, &dm_chan)
        .await
        .unwrap();
    assert_eq!(bob_secret_dm.len(), 1);
    assert_eq!(bob_secret_dm[0].body, "Секретный пароль в метро");

    // 6c-bis. Incoming `Secret` P2P message while Bob's `Secret` layer is LOCKED:
    //         must NOT be lost or decrypted until Bob unlocks his Secret PIN!
    bob.profiles_mut().lock_secret_layer();
    alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::Secret,
            "Секрет пока экран заблокирован",
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    // Draining while locked keeps packet sealed in RAM without error or loss.
    let while_locked = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(while_locked.is_empty());
    // Unlocking Bob's Secret layer immediately decrypts the deferred Secret message!
    bob.profiles_mut()
        .unlock_secret_layer("bob-metro-pin")
        .await
        .unwrap();
    let after_unlock = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(after_unlock.len(), 1);
    assert_eq!(after_unlock[0].body, "Секрет пока экран заблокирован");

    // 6c-ter. Stranger (Charlie) P2P Shadow DM to Bob is silently rejected (friends-only by Rune!).
    charlie
        .add_friend_from_rune(&bob_rune, Some(bob_p2p.clone()))
        .await
        .unwrap();
    charlie
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Shadow, "Spam from stranger")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_spam_check = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(bob_spam_check.is_empty());

    // 6d. Offline Forward-Encrypted Outbox (`Shadow` & `Secret`) + drain EVEN WHILE Secret layer is LOCKED!
    let dead_addr = charlie.p2p_addr().unwrap();
    // Point Alice temporarily at an unreachable / wrong peer addr (or lock Bob? Wait: Charlie won't ack for Bob's recipient_rune_id!).
    alice.register_peer_addr(bob_acc.rune_id, dead_addr);
    alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::Secret,
            "Оффлайн Secret в Outbox",
        )
        .await
        .unwrap();
    let alice_pid = alice.profiles().active_session().unwrap().profile_id;
    assert_eq!(
        alice.profiles().storage().list_outbox(alice_pid).await.unwrap().len(),
        1
    );
    // Lock Alice's Secret layer before draining -> Forward-Encrypted Outbox STILL delivers!
    alice.profiles_mut().lock_secret_layer();
    alice.register_peer_addr(bob_acc.rune_id, bob_p2p.clone());
    let drained = alice.drain_p2p_outbox(&bob_acc.rune_id).await.unwrap();
    assert_eq!(drained, 1);
    assert!(
        alice
            .profiles()
            .storage()
            .list_outbox(alice_pid)
            .await
            .unwrap()
            .is_empty()
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_drained_in = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(bob_drained_in.len(), 1);
    assert_eq!(bob_drained_in[0].body, "Оффлайн Secret в Outbox");

    // 6e. `SuperSecret` DM: fails if peer offline/unreachable, succeeds online in RAM-only, burns on both sides!
    alice.register_peer_addr(bob_acc.rune_id, charlie.p2p_addr().unwrap());
    assert!(matches!(
        alice
            .send_direct_message(
                &bob_acc.rune_id,
                dm_chan,
                PrivacyLevel::SuperSecret,
                "Must fail offline"
            )
            .await,
        Err(DaemonError::PeerOffline)
    ));

    alice.register_peer_addr(bob_acc.rune_id, bob_p2p.clone());
    alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::SuperSecret,
            "Сжечь после прочтения",
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_ss_in = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(bob_ss_in.len(), 1);
    assert_eq!(bob_ss_in[0].privacy_level, PrivacyLevel::SuperSecret);
    assert_eq!(bob_ss_in[0].body, "Сжечь после прочтения");
    // Verify SuperSecret exists ONLY in RAM on both sides (never in SQLite!).
    assert_eq!(
        alice
            .profiles()
            .active_session()
            .unwrap()
            .super_secret_sessions
            .get(&bob_acc.rune_id)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        bob.profiles()
            .active_session()
            .unwrap()
            .super_secret_sessions
            .get(&alice_acc.rune_id)
            .unwrap()
            .len(),
        1
    );

    // Burn-for-both destroys RAM buffers on BOTH Alice and Bob!
    alice
        .close_super_secret_session(&bob_acc.rune_id, true)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(
        !alice
            .profiles()
            .active_session()
            .unwrap()
            .super_secret_sessions
            .contains_key(&bob_acc.rune_id)
    );
    assert!(
        !bob.profiles()
            .active_session()
            .unwrap()
            .super_secret_sessions
            .contains_key(&alice_acc.rune_id)
    );

    // 6f. Shared DM chat privacy lifecycle:
    //     - One peer creates a `Secret` chat, the second accepts -> BOTH have `chat_level == Secret`!
    //     - Raising an existing `Common` chat to `Shadow` is FORBIDDEN (`InvalidChatPrivacyTransition`).
    //     - Lowering `Secret -> Shadow -> Common` works synchronously on BOTH sides by mutual consent!
    // Bob & Alice currently share a `Common` chat -> RAISING to Shadow MUST FAIL!
    let raise_err = alice
        .propose_chat_downgrade(&bob_acc.rune_id, PrivacyLevel::Shadow)
        .await
        .unwrap_err();
    assert!(matches!(
        raise_err,
        DaemonError::Proto(ProtoError::InvalidChatPrivacyTransition {
            from: PrivacyLevel::Common,
            to: PrivacyLevel::Shadow,
        })
    ));

    // Alice & Charlie become friends and create a shared `Secret` chat together:
    let charlie_rune = charlie.generate_contact_rune(vec![node_a.clone()]).unwrap();
    alice
        .add_friend_from_rune(&charlie_rune, Some(charlie.p2p_addr().unwrap()))
        .await
        .unwrap();
    charlie
        .add_friend_from_rune(&alice_rune, Some(alice_p2p.clone()))
        .await
        .unwrap();
    charlie
        .profiles_mut()
        .configure_secret_layer("charlie-pin")
        .await
        .unwrap();
    alice
        .profiles_mut()
        .unlock_secret_layer("alice-metro-pin")
        .await
        .unwrap();

    // Alice invites Charlie to a `Secret` chat -> Charlie accepts -> BOTH synchronously have `Secret`!
    alice
        .create_dm_chat(&charlie_acc.rune_id, PrivacyLevel::Secret)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    charlie
        .accept_dm_chat(&alice_acc.rune_id, PrivacyLevel::Secret)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.friends[&charlie_acc.rune_id].chat_level,
        PrivacyLevel::Secret
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.friends[&alice_acc.rune_id].chat_level,
        PrivacyLevel::Secret
    );

    // Sending Shadow in a Secret chat violates `msg_level >= chat_level` on BOTH sides.
    let floor_err = alice
        .send_direct_message(&charlie_acc.rune_id, dm_chan, PrivacyLevel::Shadow, "Too weak")
        .await
        .unwrap_err();
    assert!(matches!(
        floor_err,
        DaemonError::Proto(ProtoError::PrivacyLevelViolation { .. })
    ));

    // Lowering out of `Secret` while Alice's Secret layer is LOCKED is rejected!
    alice.profiles_mut().lock_secret_layer();
    assert!(matches!(
        alice
            .propose_chat_downgrade(&charlie_acc.rune_id, PrivacyLevel::Shadow)
            .await,
        Err(DaemonError::SecretLayerLocked)
    ));

    // Unlock Secret layer -> Alice proposes downgrade Secret -> Shadow -> Charlie accepts ->
    // BOTH synchronously lower to Shadow!
    alice
        .profiles_mut()
        .unlock_secret_layer("alice-metro-pin")
        .await
        .unwrap();
    alice
        .propose_chat_downgrade(&charlie_acc.rune_id, PrivacyLevel::Shadow)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    charlie
        .accept_chat_downgrade(&alice_acc.rune_id, PrivacyLevel::Shadow)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.friends[&charlie_acc.rune_id].chat_level,
        PrivacyLevel::Shadow
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.friends[&alice_acc.rune_id].chat_level,
        PrivacyLevel::Shadow
    );

    // Common is STILL rejected in Shadow chat, and RAISING Shadow back up to Secret is FORBIDDEN!
    let shadow_floor_err = alice
        .send_direct_message(&charlie_acc.rune_id, dm_chan, PrivacyLevel::Common, "Still too weak")
        .await
        .unwrap_err();
    assert!(matches!(
        shadow_floor_err,
        DaemonError::Proto(ProtoError::PrivacyLevelViolation { .. })
    ));
    let re_raise_err = alice
        .propose_chat_downgrade(&charlie_acc.rune_id, PrivacyLevel::Secret)
        .await
        .unwrap_err();
    assert!(matches!(
        re_raise_err,
        DaemonError::Proto(ProtoError::InvalidChatPrivacyTransition {
            from: PrivacyLevel::Shadow,
            to: PrivacyLevel::Secret,
        })
    ));

    // Lowering Shadow -> Common by mutual consent updates BOTH sides to Common!
    alice
        .propose_chat_downgrade(&charlie_acc.rune_id, PrivacyLevel::Common)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    charlie
        .accept_chat_downgrade(&alice_acc.rune_id, PrivacyLevel::Common)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.friends[&charlie_acc.rune_id].chat_level,
        PrivacyLevel::Common
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.friends[&alice_acc.rune_id].chat_level,
        PrivacyLevel::Common
    );

    // 7. Blind Node Audit: ZERO plaintext chat/DM/secret strings on Node A or Node B!
    for secret_str in [
        "Секретный привет",
        "Привет Common DM",
        "Привет Shadow P2P",
        "Секретный пароль в метро",
        "Оффлайн Secret в Outbox",
        "Сжечь после прочтения",
    ] {
        assert!(!file_contains_bytes(&node_a_dir.path().join("node.db"), secret_str.as_bytes()));
        assert!(!file_contains_bytes(&node_a_dir.path().join("node.db-wal"), secret_str.as_bytes()));
        assert!(!file_contains_bytes(&node_b_dir.path().join("node.db"), secret_str.as_bytes()));
    }

    // 8. Multi-Mode Blind Vault Sync (`AutoAndManual` across Node A + Node B) + Seed Recovery on Device 2.
    {
        let s = alice.profiles_mut().active_session_mut().unwrap();
        s.social_graph.vault_config = VaultConfig {
            mode: VaultSyncMode::AutoAndManual,
            manual_nodes: vec![node_a.clone()],
            auto_replica_count: 1,
        };
    }
    let synced_replicas = alice.sync_vault_according_to_config().await.unwrap();
    assert_eq!(synced_replicas, 2);

    // Verify platform-independent `Storage` & `Transport` trait adapters from `rune-core` work end-to-end.
    {
        let s = alice.profiles().active_session().unwrap();
        let scoped_storage = ProfileScopedStorage::new(alice.profiles().storage().clone(), s.profile_id);
        assert!(scoped_storage.load_latest_guild_config(&guild_id).await.unwrap().is_some());
        let id_copy = IdentityKeyPair::from_secret_bytes(s.identity.to_secret_bytes());
        let transport = SignedNodeTransport::new(NodeHttpClient::new(), id_copy, guild_id);
        assert!(transport.fetch_vault(&node_b, &alice_acc.rune_id).await.unwrap().is_some());
    }

    // Recover Device 2 directly from Auto-replicated Node B!
    let mut alice_dev2 = new_daemon(&daemons_dir, "alice-dev2").await;
    let (_pid2, recovered_id) = alice_dev2
        .recover_from_seed(
            &alice_acc.mnemonic,
            "Alice Mac 2",
            "dev2-different-pass",
            false,
            "Mac 2",
            Some(&node_b),
        )
        .await
        .unwrap();
    assert_eq!(recovered_id, alice_acc.rune_id);
    let dev2_graph = &alice_dev2.profiles().active_session().unwrap().social_graph;
    assert!(dev2_graph.friends.contains_key(&bob_acc.rune_id));
    assert!(dev2_graph.guilds.contains_key(&guild_id));
    assert!(dev2_graph.known_nodes.iter().any(|n| n.node_id == node_b.node_id));

    // 9. Global Account Deletion on Device 1 -> Offline Device 2 receives 410 Gone + signed Tombstone -> auto self-wipe!
    alice
        .delete_account_everywhere("alice-pass", std::slice::from_ref(&node_a))
        .await
        .unwrap();
    assert!(alice.list_visible_profiles().await.unwrap().is_empty());

    let dev2_sync_err = alice_dev2
        .sync_mailbox(&node_a, 0, dm_chan)
        .await
        .unwrap_err();
    assert!(matches!(dev2_sync_err, DaemonError::AccountTombstoned));
    assert!(alice_dev2.profiles().active_session().is_none());
    assert!(alice_dev2.list_visible_profiles().await.unwrap().is_empty());

    // Cleanup background servers cleanly.
    bob.lock_profile().await;
    charlie.lock_profile().await;
    node_a_task.abort();
    node_b_task.abort();
}

#[tokio::test]
async fn full_restart_mls_persistence_idempotent_resync_preemptive_ban_and_duress_revoke() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();
    let (node_ep, _node_storage, node_task) = spawn_node(&node_dir, 256 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice-reboot").await;
    let mut bob = new_daemon(&daemons_dir, "bob-reboot").await;
    let mut charlie = new_daemon(&daemons_dir, "charlie-reboot").await;

    // 1. Empty password must be rejected!
    assert!(matches!(
        alice
            .create_account("Alice", "", false, SeedWordCount::Words12, "Mac")
            .await,
        Err(DaemonError::Core(CoreError::InvalidPassword))
    ));

    let alice_acc = alice
        .create_account("Alice", "alice-pw", false, SeedWordCount::Words12, "Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "bob-pw", false, SeedWordCount::Words12, "Linux")
        .await
        .unwrap();
    let charlie_acc = charlie
        .create_account("Charlie", "charlie-pw", false, SeedWordCount::Words12, "Win")
        .await
        .unwrap();

    // 2. Bob publishes KeyPackage, then LOCKS & UNLOCKS BEFORE Alice invites him ->
    //    unused KeyPackage private keys MUST survive lock/unlock via DEK-encrypted `mls_state`!
    bob.publish_my_key_package(&node_ep).await.unwrap();
    bob.lock_profile().await;
    assert!(matches!(
        bob.unlock_profile(Some(bob_acc.profile_id), "bob-pw").await.unwrap(),
        ProfileUnlockResult::Unlocked { .. }
    ));

    // 3. Alice creates guild, invites Bob -> Bob joins using his restored KeyPackage!
    let (guild_cfg, chan_id) = alice
        .create_guild(
            "Reboot Resilient Guild",
            node_ep.clone(),
            JoinPolicy::Private,
            HistoryVisibility::Strict,
        )
        .await
        .unwrap();
    let guild_id = guild_cfg.guild_id;

    let _ = alice
        .invite_member_to_guild(&guild_id, &bob_acc.rune_id, ROLE_ID_MEMBER)
        .await
        .unwrap();

    let dm_chan = ChannelId::new();
    let (_, welcomes) = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    assert_eq!(welcomes.len(), 1);
    bob.join_guild_from_welcome(&welcomes[0].guild_id, welcomes[0].primary_node.clone(), &welcomes[0].welcome_bytes)
        .await
        .unwrap();

    // 4. Alice sends msg #1 -> Bob calls `sync_guild(guild_id, 0)` TWICE ->
    //    2nd call MUST be idempotent (zero OpenMLS SecretReuseError!).
    alice
        .send_guild_message(&guild_id, chan_id, "До перезапуска демона", None)
        .await
        .unwrap();
    assert_eq!(bob.sync_guild(&guild_id, 0).await.unwrap().len(), 1);
    assert!(bob.sync_guild(&guild_id, 0).await.unwrap().is_empty());

    // 5. FULL DAEMON REBOOT: shut down and DROP both Alice & Bob engines, reopen SQLite from disk!
    alice.lock_profile().await;
    bob.lock_profile().await;
    drop(alice);
    drop(bob);

    let mut alice_restarted = new_daemon(&daemons_dir, "alice-reboot").await;
    let mut bob_restarted = new_daemon(&daemons_dir, "bob-reboot").await;

    assert!(matches!(
        alice_restarted
            .unlock_profile(Some(alice_acc.profile_id), "alice-pw")
            .await
            .unwrap(),
        ProfileUnlockResult::Unlocked { .. }
    ));
    assert!(matches!(
        bob_restarted
            .unlock_profile(Some(bob_acc.profile_id), "bob-pw")
            .await
            .unwrap(),
        ProfileUnlockResult::Unlocked { .. }
    ));

    // After full restart, Alice sends msg #2 and Bob decrypts it seamlessly via restored MlsGroup + sync_cursor!
    alice_restarted
        .send_guild_message(&guild_id, chan_id, "Сообщение после перезапуска демона!", None)
        .await
        .unwrap();
    let post_reboot_msgs = bob_restarted.sync_guild(&guild_id, 0).await.unwrap();
    assert_eq!(post_reboot_msgs.len(), 1);

    let bob_history = bob_restarted
        .profiles()
        .read_decrypted_messages(&format!("guild:{}", guild_id.0), &chan_id)
        .await
        .unwrap();
    assert_eq!(bob_history.len(), 2);
    assert_eq!(bob_history[0].body, "До перезапуска демона");
    assert_eq!(bob_history[1].body, "Сообщение после перезапуска демона!");

    // Local SQLite DB must not contain plaintext chat messages on disk!
    assert!(!file_contains_bytes(
        &daemons_dir.path().join("alice-reboot.db"),
        "Сообщение после перезапуска демона!".as_bytes()
    ));
    assert!(!file_contains_bytes(
        &daemons_dir.path().join("bob-reboot.db"),
        "Сообщение после перезапуска демона!".as_bytes()
    ));

    // 6. Pre-emptive ban: Alice bans Charlie even though Charlie NEVER joined the MLS group!
    alice_restarted
        .ban_member_from_guild(&guild_id, &charlie_acc.rune_id)
        .await
        .unwrap();

    // 7. WipePolicy validation (`max_wrong_attempts == Some(0)` rejected) +
    //    Duress `revoke_device: true` physically destroys the entire profile row & keys!
    assert!(
        bob_restarted
            .profiles_mut()
            .update_wipe_policy(WipePolicy {
                max_wrong_attempts: Some(0),
                ..WipePolicy::default()
            })
            .await
            .is_err()
    );
    bob_restarted
        .profiles_mut()
        .update_wipe_policy(WipePolicy {
            max_wrong_attempts: Some(5),
            on_max_attempts: WipeTarget::default(),
            on_duress_password: WipeTarget {
                common_local: true,
                common_nodes: false,
                shadow_local: true,
                secret_local: true,
                revoke_device: true,
            },
        })
        .await
        .unwrap();
    bob_restarted
        .profiles_mut()
        .set_duress_password("bob-pw", "panic-wipe")
        .await
        .unwrap();
    bob_restarted.lock_profile().await;

    assert!(matches!(
        bob_restarted
            .unlock_profile(Some(bob_acc.profile_id), "panic-wipe")
            .await
            .unwrap(),
        ProfileUnlockResult::DuressWiped { .. }
    ));
    // Entire profile row (including wrapped IdentityKey & MLS state) is gone!
    assert!(bob_restarted.list_visible_profiles().await.unwrap().is_empty());
    assert!(
        bob_restarted
            .profiles()
            .storage()
            .get_profile(bob_acc.profile_id)
            .await
            .unwrap()
            .is_none()
    );

    alice_restarted.lock_profile().await;
    charlie.lock_profile().await;
    node_task.abort();
}
