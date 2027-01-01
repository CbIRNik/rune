use std::net::SocketAddr;
use std::time::Duration;

use rune_core::{
    CoreError,
    guild::ROLE_ID_MEMBER,
    identity::sign_device_certificate,
    keys::{DeviceKeyPair, IdentityKeyPair, MasterSeed, SeedWordCount},
    lock::KdfParams,
    traits::{Storage, Transport},
    voice::{VoiceStateOutcome, sign_voice_state},
};
use rune_daemon::{
    DaemonError,
    engine::DaemonEngine,
    node_client::{NodeHttpClient, SignedNodeTransport},
    profile::{AutoLockOutcome, ProfileUnlockResult},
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
    BlobLocation, ChannelId, ChatPayload, ContentPayload, GroupPermissions, HistoryVisibility,
    JoinPolicy, LargeFileStrategy, NodeEndpoint, PrivacyLevel, ProtoError, ReceiptStatus,
    RuneLink, SidebarItemRef, UserPrivacySettings, VaultConfig, VaultSyncMode, WipePolicy,
    WipeTarget,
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

    // Bob (normal member) tries to forge an edit of Alice's message -> MUST be rejected immediately & never alter Alice's copy!
    assert!(
        bob.edit_guild_message(&guild_id, general_chan, m1_id, "FORGED BY BOB")
            .await
            .is_err()
    );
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

    let _ = bob.sync_guild(&guild_id, 0).await.unwrap();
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
    // By default (`hide_ip_relay_only == true`), Bob refuses to dial Alice's direct iroh IP!
    assert!(
        bob.fetch_and_decrypt_blob(&p2p_ref_from_chat, Some(&alice_acc.rune_id))
            .await
            .is_err()
    );
    // Explicitly disabling IP-hiding relay mode enables direct iroh P2P blob fetching & direct DMs:
    alice.set_hide_ip_relay_only(false);
    alice.register_peer_addr(bob_acc.rune_id, bob.p2p_addr().unwrap());
    bob.set_hide_ip_relay_only(false);
    bob.register_peer_addr(alice_acc.rune_id, alice.p2p_addr().unwrap());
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

    // 6c-ter. Blocked/unfriended stranger (Charlie) cannot force-add via FriendHello or send Shadow DM!
    bob.block_user(charlie_acc.rune_id).await.unwrap();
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
    assert!(
        !bob.profiles()
            .active_session()
            .unwrap()
            .social_graph
            .friends
            .contains_key(&charlie_acc.rune_id),
        "Blocked user's FriendHello must be silently rejected"
    );
    // Even after unblocking (while still not a friend), raw unsolicited Shadow DM is dropped.
    bob.unblock_user(&charlie_acc.rune_id).await.unwrap();
    charlie
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Shadow, "Unsolicited stranger DM")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_spam_check2 = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(bob_spam_check2.is_empty());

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

    // 6f. v1.1 1-Click Multi-Chat DM Sub-list & Unilateral 1-Click Privacy Downgrade:
    //     - One peer creates a `Secret` sub-chat AND a `Common` sub-chat under the SAME friend in 1 click!
    //     - Both sides immediately get the exact same `chat_id` & `chat_level` with NO confirmation!
    //     - Raising privacy (`Common -> Shadow`, `Shadow -> Secret`) is FORBIDDEN (`InvalidChatPrivacyTransition`).
    //     - Unilateral 1-click downgrade `Secret -> Shadow -> Common` works immediately on BOTH sides!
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

    // Create 2 independent sub-chats under Charlie simultaneously (1-click, no peer confirmation!):
    let common_chat = alice
        .create_dm_chat(&charlie_acc.rune_id, PrivacyLevel::Common, Some("Casual".into()))
        .await
        .unwrap();
    let secret_chat = alice
        .create_dm_chat(&charlie_acc.rune_id, PrivacyLevel::Secret, Some("Vault Talk".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();

    // Both Alice & Charlie hold BOTH independent sub-chats with identical chat_id and chat_level!
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.dm_chats[&common_chat.chat_id].chat_level,
        PrivacyLevel::Common
    );
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
        PrivacyLevel::Secret
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
        PrivacyLevel::Secret
    );

    // Raising Common sub-chat -> Shadow is FORBIDDEN!
    let raise_err = alice
        .downgrade_dm_chat(common_chat.chat_id, &charlie_acc.rune_id, PrivacyLevel::Shadow)
        .await
        .unwrap_err();
    assert!(matches!(
        raise_err,
        DaemonError::Proto(ProtoError::InvalidChatPrivacyTransition {
            from: PrivacyLevel::Common,
            to: PrivacyLevel::Shadow,
        })
    ));

    // Sending Shadow in the Secret sub-chat violates `msg_level >= chat_level`!
    let floor_err = alice
        .send_direct_message_full(
            &charlie_acc.rune_id,
            Some(secret_chat.chat_id),
            dm_chan,
            PrivacyLevel::Shadow,
            "Too weak",
            None,
            None,
            None,
            None,
            None,
        )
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
            .downgrade_dm_chat(secret_chat.chat_id, &charlie_acc.rune_id, PrivacyLevel::Shadow)
            .await,
        Err(DaemonError::SecretLayerLocked)
    ));

    // Unlock Secret -> unilateral 1-click downgrade Secret -> Shadow immediately lowers BOTH sides!
    alice
        .profiles_mut()
        .unlock_secret_layer("alice-metro-pin")
        .await
        .unwrap();
    alice
        .downgrade_dm_chat(secret_chat.chat_id, &charlie_acc.rune_id, PrivacyLevel::Shadow)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
        PrivacyLevel::Shadow
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
        PrivacyLevel::Shadow
    );

    // Raising Shadow back to Secret is STILL FORBIDDEN!
    let re_raise_err = alice
        .downgrade_dm_chat(secret_chat.chat_id, &charlie_acc.rune_id, PrivacyLevel::Secret)
        .await
        .unwrap_err();
    assert!(matches!(
        re_raise_err,
        DaemonError::Proto(ProtoError::InvalidChatPrivacyTransition {
            from: PrivacyLevel::Shadow,
            to: PrivacyLevel::Secret,
        })
    ));

    // Unilateral 1-click downgrade Shadow -> Common lowers BOTH sides immediately!
    alice
        .downgrade_dm_chat(secret_chat.chat_id, &charlie_acc.rune_id, PrivacyLevel::Common)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(
        alice.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
        PrivacyLevel::Common
    );
    assert_eq!(
        charlie.profiles().active_session().unwrap().social_graph.dm_chats[&secret_chat.chat_id].chat_level,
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

#[tokio::test]
async fn v11_groups_ttl_search_forward_receipts_blocking_profiles_knocks_explore_failover_and_voice() {
    let node_a_dir = TempDir::new().unwrap();
    let node_b_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let (node_a, _node_a_storage, node_a_task) = spawn_node(&node_a_dir, 256 * 1024).await;
    let (node_b, _node_b_storage, node_b_task) = spawn_node(&node_b_dir, 256 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "v11-alice").await;
    let mut bob = new_daemon(&daemons_dir, "v11-bob").await;
    let mut charlie = new_daemon(&daemons_dir, "v11-charlie").await;

    let alice_acc = alice
        .create_account("Alice", "alice-pw", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "bob-pw", false, SeedWordCount::Words12, "Bob Linux")
        .await
        .unwrap();
    let charlie_acc = charlie
        .create_account("Charlie", "charlie-pw", false, SeedWordCount::Words12, "Charlie Win")
        .await
        .unwrap();

    alice.profiles_mut().configure_secret_layer("a-pin").await.unwrap();
    bob.profiles_mut().configure_secret_layer("b-pin").await.unwrap();
    charlie.profiles_mut().configure_secret_layer("c-pin").await.unwrap();

    // Friend links + direct P2P endpoints.
    let a_rune = alice.generate_contact_rune(vec![node_a.clone()]).unwrap();
    let b_rune = bob.generate_contact_rune(vec![node_a.clone()]).unwrap();
    let c_rune = charlie.generate_contact_rune(vec![node_a.clone()]).unwrap();
    let a_p2p = alice.p2p_addr().unwrap();
    let b_p2p = bob.p2p_addr().unwrap();
    let c_p2p = charlie.p2p_addr().unwrap();

    // Explicit direct-P2P opt-in for this direct-iroh test scenario.
    alice.set_hide_ip_relay_only(false);
    bob.set_hide_ip_relay_only(false);
    charlie.set_hide_ip_relay_only(false);

    alice.add_friend_from_rune(&b_rune, Some(b_p2p.clone())).await.unwrap();
    alice.add_friend_from_rune(&c_rune, Some(c_p2p.clone())).await.unwrap();
    bob.add_friend_from_rune(&a_rune, Some(a_p2p.clone())).await.unwrap();
    bob.add_friend_from_rune(&c_rune, Some(c_p2p.clone())).await.unwrap();
    charlie.add_friend_from_rune(&a_rune, Some(a_p2p.clone())).await.unwrap();
    charlie.add_friend_from_rune(&b_rune, Some(b_p2p.clone())).await.unwrap();

    // 1. Group DM: 1-click creation (`Secret`), delegated permissions, unauthorized block, kick + MLS epoch rotation, leave!
    bob.publish_my_key_package(&node_a).await.unwrap();
    charlie.publish_my_key_package(&node_a).await.unwrap();
    let grp_cfg = alice
        .create_group(
            "Core Trio".into(),
            vec![bob_acc.rune_id, charlie_acc.rune_id],
            PrivacyLevel::Secret,
            Some(node_a.clone()),
        )
        .await
        .unwrap();
    let group_id = grp_cfg.group_id;
    let dm_chan = ChannelId::new();

    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();

    // Alice sends E2EE Secret group message -> Bob & Charlie both decrypt!
    alice
        .send_group_message(&group_id, "Секретное сообщение группы", None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let bob_grp_in = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    let charlie_grp_in = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert_eq!(bob_grp_in.len(), 1);
    assert_eq!(bob_grp_in[0].body, "Секретное сообщение группы");
    assert_eq!(charlie_grp_in.len(), 1);

    // Bob WITHOUT permissions cannot rename group or kick Charlie!
    assert!(bob.update_group_meta(&group_id, "Hijacked".into()).await.is_err());
    assert!(bob.kick_group_member(&group_id, &charlie_acc.rune_id).await.is_err());

    // Alice grants Bob `EDIT_META | DOWNGRADE_PRIVACY` -> Bob executes both in 1 click without confirmation!
    alice
        .set_group_member_perms(
            &group_id,
            &bob_acc.rune_id,
            GroupPermissions::EDIT_META | GroupPermissions::DOWNGRADE_PRIVACY,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();

    let renamed = bob.update_group_meta(&group_id, "Renamed Trio".into()).await.unwrap();
    assert_eq!(renamed.name, "Renamed Trio");
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();

    let downgraded = bob
        .downgrade_group_privacy(&group_id, PrivacyLevel::Shadow)
        .await
        .unwrap();
    assert_eq!(downgraded.chat_level, PrivacyLevel::Shadow);
    // Raising Shadow back to Secret is FORBIDDEN even for owner!
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(alice.downgrade_group_privacy(&group_id, PrivacyLevel::Secret).await.is_err());

    // Alice kicks Charlie (rotates MLS epoch!) -> Charlie removed & cannot read subsequent messages!
    alice.kick_group_member(&group_id, &charlie_acc.rune_id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    let _ = charlie.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(
        !charlie
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id)
    );
    // Bob self-leaves cleanly.
    bob.leave_group(&group_id).await.unwrap();
    assert!(
        !bob.profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id)
    );

    // 2. Local Search (ZERO plaintext on disk!), Secret isolation, Forwarding restrictions, TTL wipe, & Receipts!
    let common_msg_id = alice
        .send_direct_message_full(
            &bob_acc.rune_id,
            None,
            dm_chan,
            PrivacyLevel::Shadow,
            "Поиск по локальной фразе КВАНТ",
            None,
            None,
            None,
            None,
            Some(30),
        )
        .await
        .unwrap();
    let secret_msg_id = alice
        .send_direct_message_full(
            &bob_acc.rune_id,
            None,
            dm_chan,
            PrivacyLevel::Secret,
            "СЕКРЕТНАЯ_ФРАЗА_КВАНТ",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    // Alice receives automatic Delivered receipt from Bob!
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    let alice_pid = alice.profiles().active_session().unwrap().profile_id;
    let receipts = alice
        .profiles()
        .storage()
        .list_receipts_for_message(alice_pid, &format!("dm:{}", bob_acc.rune_id.0), &common_msg_id)
        .await
        .unwrap();
    // Note: Bob's scope_id when sending Delivered receipt uses Alice's RuneId (`dm:{alice}`),
    // verify Delivered receipt was recorded under Bob's receipt scope.
    let receipts_alt = alice
        .profiles()
        .storage()
        .list_receipts_for_message(alice_pid, &format!("dm:{}", alice_acc.rune_id.0), &common_msg_id)
        .await
        .unwrap();
    assert!(!receipts.is_empty() || !receipts_alt.is_empty());

    // Bob sends Read receipt (enabled by default), then disables `send_read_receipts`!
    let scope_from_bob = format!("dm:{}", alice_acc.rune_id.0);
    let alice_local_scope = format!("dm:{}", bob_acc.rune_id.0);
    bob.mark_message_read(scope_from_bob, Some(alice_acc.rune_id), common_msg_id)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = alice.process_incoming_p2p_events(dm_chan).await.unwrap();
    let read_rec = alice
        .profiles()
        .storage()
        .list_receipts_for_message(alice_pid, &alice_local_scope, &common_msg_id)
        .await
        .unwrap();
    assert!(read_rec.iter().any(|r| r.status == ReceiptStatus::Read));

    // Forwarding: Shadow message succeeds (including hide_original_sender); Secret message FORBIDDEN!
    let (_fwd_id, fwd_meta) = alice
        .forward_message(
            &format!("dm:{}", bob_acc.rune_id.0),
            common_msg_id,
            Some(charlie_acc.rune_id),
            None,
            None,
            Some(dm_chan),
            true,
        )
        .await
        .unwrap();
    assert!(fwd_meta.original_sender.is_none());

    let sec_fwd_err = alice
        .forward_message(
            &format!("dm:{}", bob_acc.rune_id.0),
            secret_msg_id,
            Some(charlie_acc.rune_id),
            None,
            None,
            Some(dm_chan),
            false,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        sec_fwd_err,
        DaemonError::Proto(ProtoError::ForwardNotAllowed(PrivacyLevel::Secret))
    ));

    // Search (Unicode/Cyrillic case-insensitive!): Common/Shadow found, Secret NOT included unless `include_secret == true` AND unlocked!
    let hits_no_sec = alice.search_messages("квант", false, 20).await.unwrap();
    assert_eq!(hits_no_sec.len(), 2); // original DM to Bob + forwarded DM to Charlie
    assert!(hits_no_sec.iter().any(|h| h.msg_id == common_msg_id));
    assert!(hits_no_sec.iter().all(|h| h.privacy_level != PrivacyLevel::Secret));

    alice.profiles_mut().lock_secret_layer();
    assert!(matches!(
        alice.search_messages("квант", true, 20).await,
        Err(DaemonError::SecretLayerLocked)
    ));
    alice.profiles_mut().unlock_secret_layer("a-pin").await.unwrap();
    let hits_with_sec = alice.search_messages("квант", true, 20).await.unwrap();
    assert_eq!(hits_with_sec.len(), 3);
    assert!(hits_with_sec.iter().any(|h| h.msg_id == secret_msg_id));

    // Zero plaintext in `v11-alice.db` on disk!
    assert!(!file_contains_bytes(
        &daemons_dir.path().join("v11-alice.db"),
        "КВАНТ".as_bytes()
    ));

    // TTL self-destruct physically deletes expired local message!
    let future_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 120;
    assert!(alice.purge_expired_local_messages(future_now).await.unwrap() >= 1);
    assert!(
        alice
            .profiles()
            .storage()
            .get_message(alice_pid, &common_msg_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        alice
            .search_messages("локальной фразе", false, 20)
            .await
            .unwrap()
            .iter()
            .all(|h| h.msg_id != common_msg_id)
    );

    // 3. Blocking, Sidebar Customization (Pin / Reorder / Rename), Volume Clamp, & Auto-Lock!
    bob.block_user(charlie_acc.rune_id).await.unwrap();
    charlie
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Shadow, "Blocked spam")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(bob.process_incoming_p2p_events(dm_chan).await.unwrap().is_empty());
    bob.unblock_user(&charlie_acc.rune_id).await.unwrap();

    alice
        .pin_item(SidebarItemRef::Friend { rune_id: bob_acc.rune_id }, true)
        .await
        .unwrap();
    alice
        .reorder_item(SidebarItemRef::Friend { rune_id: bob_acc.rune_id }, 3)
        .await
        .unwrap();
    alice
        .rename_local(
            SidebarItemRef::Friend { rune_id: bob_acc.rune_id },
            Some("Bestie".into()),
        )
        .await
        .unwrap();
    alice.set_peer_volume(bob_acc.rune_id, 250).await.unwrap(); // clamped to 200!
    {
        let g = &alice.profiles().active_session().unwrap().social_graph;
        let bf = &g.friends[&bob_acc.rune_id];
        assert!(bf.pinned);
        assert_eq!(bf.sort_order, 3);
        assert_eq!(bf.petname.as_deref(), Some("Bestie"));
        assert_eq!(g.privacy_settings.peer_volumes[&bob_acc.rune_id], 200);
    }

    // 4. Signed UserProfileCard, Explore Directory (hides Private!), & Knock Join Workflow!
    let card = alice
        .update_profile(
            "Alice Prime".into(),
            "Decentralized builder".into(),
            vec![node_a.clone()],
        )
        .await
        .unwrap();
    let fetched_card = bob
        .fetch_user_profile(&node_a, &alice_acc.rune_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched_card, card);

    let (knock_cfg, _kchan) = alice
        .create_guild(
            "Knock Citadel",
            node_a.clone(),
            JoinPolicy::Knock,
            HistoryVisibility::Strict,
        )
        .await
        .unwrap();
    let (priv_cfg, _pchan) = alice
        .create_guild(
            "Secret Keep",
            node_a.clone(),
            JoinPolicy::Private,
            HistoryVisibility::Strict,
        )
        .await
        .unwrap();

    charlie.add_known_node(node_a.clone()).await.unwrap();
    let explored = charlie.explore_guilds(Some("citadel"), None).await.unwrap();
    assert_eq!(explored.len(), 1);
    assert_eq!(explored[0].guild_id, knock_cfg.guild_id);
    assert!(explored.iter().all(|e| e.guild_id != priv_cfg.guild_id));

    charlie.publish_my_key_package(&node_a).await.unwrap();
    charlie
        .submit_knock(knock_cfg.guild_id, node_a.clone(), "Let me join!".into())
        .await
        .unwrap();
    let pending_knocks = alice.list_knocks(&knock_cfg.guild_id).await.unwrap();
    assert_eq!(pending_knocks.len(), 1);
    assert_eq!(pending_knocks[0].applicant, charlie_acc.rune_id);

    let _ = alice
        .approve_knock(&knock_cfg.guild_id, &charlie_acc.rune_id, ROLE_ID_MEMBER)
        .await
        .unwrap();
    assert!(alice.list_knocks(&knock_cfg.guild_id).await.unwrap().is_empty());
    let (_, c_welcomes) = charlie.sync_mailbox(&node_a, 0, dm_chan).await.unwrap();
    assert_eq!(c_welcomes.len(), 1);
    charlie
        .join_guild_from_welcome(
            &c_welcomes[0].guild_id,
            c_welcomes[0].primary_node.clone(),
            &c_welcomes[0].welcome_bytes,
        )
        .await
        .unwrap();

    // 5. Seamless Guild Auto-Failover & Reseed (Node A crashes -> auto-migrates to Backup Node B!).
    bob.publish_my_key_package(&node_a).await.unwrap();
    let (failover_cfg, fo_chan) = alice
        .create_guild_with_options(
            "Resilient Guild",
            node_a.clone(),
            vec![node_b.clone()],
            true,
            JoinPolicy::Private,
            HistoryVisibility::Strict,
        )
        .await
        .unwrap();
    let fo_gid = failover_cfg.guild_id;
    let fo_welcome = alice
        .invite_member_to_guild(&fo_gid, &bob_acc.rune_id, ROLE_ID_MEMBER)
        .await
        .unwrap();
    bob.join_guild_from_welcome(&fo_gid, node_a.clone(), &fo_welcome)
        .await
        .unwrap();

    alice
        .send_guild_message(&fo_gid, fo_chan, "Message before Node A outage", None)
        .await
        .unwrap();
    let _ = bob.sync_guild(&fo_gid, 0).await.unwrap();

    // Simulate Node A going offline completely!
    node_a_task.abort();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Auto-failover seamlessly migrates GuildConfig chain + Reseeds envelopes + GroupInfo onto Node B!
    let new_primary = alice
        .try_auto_failover_guild(&fo_gid)
        .await
        .unwrap()
        .expect("auto-failover must migrate to healthy backup Node B");
    assert_eq!(new_primary.node_id, node_b.node_id);

    // Alice sends a new message on Node B -> Bob syncs and seamlessly discovers Node B via backup!
    alice
        .send_guild_message(&fo_gid, fo_chan, "Seamless message on Node B!", None)
        .await
        .unwrap();
    let bob_after_failover = bob.sync_guild(&fo_gid, 0).await.unwrap();
    assert!(bob_after_failover.iter().any(|p| matches!(
        p,
        ChatPayload::MessageNew { body, .. } if body.as_inline_str() == Some("Seamless message on Node B!")
    )));

    // 6. Multi-Device Voice (`VoiceState`): strictly 1 active DeviceId per RuneId!
    let room = "voice:room-1".to_string();
    let (v1, transferred1) = alice.join_voice(room.clone(), false, false).await.unwrap();
    assert!(!transferred1);
    assert_eq!(alice.voice_tracker().active_in_room(&room).len(), 1);

    // Simulate Alice's 2nd Device (same RuneId, different DeviceId) joining the same voice room!
    let alice_master = MasterSeed::from_mnemonic(&alice_acc.mnemonic)
        .unwrap()
        .derive_identity_keypair()
        .unwrap();
    let dev2 = DeviceKeyPair::generate();
    let dev2_cert = sign_device_certificate(&alice_master, &dev2, "Alice iPhone", 2000).unwrap();
    let v2 = sign_voice_state(
        &dev2,
        dev2_cert,
        room.clone(),
        v1.session_seq + 1,
        true,
        false,
        false,
        false,
        2001,
    )
    .unwrap();
    assert_eq!(
        alice.apply_remote_voice_state(v2.clone()).unwrap(),
        VoiceStateOutcome::TransferredFromOtherDevice
    );
    let active_room = alice.voice_tracker().active_in_room(&room);
    assert_eq!(active_room.len(), 1);
    assert_eq!(active_room[0].device_id, dev2.device_id());

    // 7. Auto-Lock Timers: Secret layer locks first, full profile locks second!
    alice
        .update_privacy_settings(UserPrivacySettings {
            auto_lock_secs: Some(600),
            secret_auto_lock_secs: Some(60),
            send_read_receipts: false,
            auto_link_previews: false,
            peer_volumes: Default::default(),
        })
        .await
        .unwrap();
    let base_ts = alice.profiles().active_session().unwrap().last_activity_at;
    assert_eq!(
        alice.check_auto_lock(base_ts + 65).await,
        AutoLockOutcome::SecretLayerLocked
    );
    assert!(alice.profiles().active_session().unwrap().secret_key.is_none());
    assert_eq!(
        alice.check_auto_lock(base_ts + 605).await,
        AutoLockOutcome::ProfileLocked
    );
    assert!(alice.profiles().active_session().is_none());

    bob.lock_profile().await;
    charlie.lock_profile().await;
    node_b_task.abort();
}

#[tokio::test]
async fn mutual_friend_handshake_multi_node_replication_dedup_and_crdt_vault_merge() {
    let node_a_dir = TempDir::new().unwrap();
    let node_b_dir = TempDir::new().unwrap();
    let node_c_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let (node_a, _st_a, node_a_task) = spawn_node(&node_a_dir, 512 * 1024).await;
    let (node_b, _st_b, node_b_task) = spawn_node(&node_b_dir, 512 * 1024).await;
    let (node_c, _st_c, node_c_task) = spawn_node(&node_c_dir, 512 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice").await;
    let mut bob = new_daemon(&daemons_dir, "bob").await;
    let mut charlie = new_daemon(&daemons_dir, "charlie").await;
    let mut dave = new_daemon(&daemons_dir, "dave").await;

    let alice_acc = alice
        .create_account("Alice", "alice-pass", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "bob-pass", false, SeedWordCount::Words12, "Bob Phone")
        .await
        .unwrap();
    let charlie_acc = charlie
        .create_account("Charlie", "charlie-pass", false, SeedWordCount::Words12, "Charlie")
        .await
        .unwrap();
    let dave_acc = dave
        .create_account("Dave", "dave-pass", false, SeedWordCount::Words12, "Dave")
        .await
        .unwrap();

    // Configure known nodes: Alice knows [A, B, C], Bob knows [A, B, C].
    for n in [&node_a, &node_b, &node_c] {
        alice.add_known_node(n.clone()).await.unwrap();
        bob.add_known_node(n.clone()).await.unwrap();
    }

    // 1. Alice publishes her profile card with privacy-modes capability marker in bio.
    let alice_bio = "Building Rune\u{2063}\u{2060}\u{2062}\u{2063}";
    alice
        .update_profile(
            "Alice".into(),
            alice_bio.into(),
            vec![node_a.clone(), node_b.clone(), node_c.clone()],
        )
        .await
        .unwrap();

    // Bob generates Contact Rune advertising Node A first, then Node B and Node C.
    let bob_rune = bob
        .generate_contact_rune(vec![node_a.clone(), node_b.clone(), node_c.clone()])
        .unwrap();

    // Simulate Node A (Bob's primary hint!) going offline BEFORE Alice even adds Bob.
    node_a_task.abort();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 2. Mutual Friend Handshake: ONLY Alice adds Bob (Bob never adds Alice manually).
    let dm_chan = ChannelId(uuid::Uuid::nil());
    let added = alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    assert_eq!(added, bob_acc.rune_id);

    // Bob polls Node B (since Node A is dead) -> MUST auto-add Alice + receive Alice's profile card!
    let _ = bob.sync_mailbox(&node_b, 0, dm_chan).await.unwrap();
    assert!(
        bob.profiles()
            .active_session()
            .unwrap()
            .social_graph
            .friends
            .contains_key(&alice_acc.rune_id),
        "Bob must automatically have Alice in friends after receiving FriendHello"
    );
    let bob_pid = bob.profiles().active_session().unwrap().profile_id;
    let alice_card_on_bob = bob
        .profiles()
        .storage()
        .load_user_profile(bob_pid, &alice_acc.rune_id)
        .await
        .unwrap()
        .expect("Bob must have Alice's signed UserProfileCard");
    assert_eq!(alice_card_on_bob.display_name, "Alice");
    assert_eq!(alice_card_on_bob.bio, alice_bio);

    // 3. Multi-Node Mailbox Replication & Idempotent Deduplication:
    // Alice creates a Common DM & sends a message while Node A is offline -> replicates to Node B & Node C.
    let dm_chat = alice
        .create_dm_chat(&bob_acc.rune_id, PrivacyLevel::Common, Some("Main".into()))
        .await
        .unwrap();
    alice
        .send_direct_message_full(
            &bob_acc.rune_id,
            Some(dm_chat.chat_id),
            dm_chan,
            PrivacyLevel::Common,
            "Multi-node replicated message",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

    // Bob syncs BOTH Node B and Node C -> message MUST arrive and NEVER duplicate!
    let (from_b, _) = bob.sync_mailbox(&node_b, 0, dm_chan).await.unwrap();
    let (from_c, _) = bob.sync_mailbox(&node_c, 0, dm_chan).await.unwrap();
    let total_decoded = from_b.len() + from_c.len();
    assert_eq!(
        total_decoded, 1,
        "replicated message across Node B and Node C must be deduplicated cleanly (got {total_decoded})"
    );
    let bob_scope = DaemonEngine::dm_scope_id(&alice_acc.rune_id, Some(dm_chat.chat_id));
    let bob_msgs = bob
        .profiles()
        .storage()
        .list_messages(bob_pid, &bob_scope, &dm_chan)
        .await
        .unwrap();
    assert_eq!(bob_msgs.len(), 1);
    assert_eq!(from_b[0].body, "Multi-node replicated message");

    // Alice polls Node B & Node C for Bob's reciprocal FriendHello without error or loop.
    let _ = alice.sync_mailbox(&node_b, 0, dm_chan).await.unwrap();
    let _ = alice.sync_mailbox(&node_c, 0, dm_chan).await.unwrap();

    // 4. Multi-Node CRDT Vault Merge at Equal Version (no lost updates across devices!):
    let vault_cfg = VaultConfig {
        mode: VaultSyncMode::AutoAndManual,
        manual_nodes: vec![node_b.clone(), node_c.clone()],
        auto_replica_count: 2,
    };
    {
        let s = alice.profiles_mut().active_session_mut().unwrap();
        s.social_graph.vault_config = vault_cfg.clone();
    }
    alice.sync_vault_according_to_config().await.unwrap();

    // Recover Alice's 2nd device from her seed phrase using Node B.
    let mut alice_dev2 = new_daemon(&daemons_dir, "alice_dev2").await;
    alice_dev2
        .recover_from_seed(
            &alice_acc.mnemonic,
            "Alice",
            "dev2-pass",
            false,
            "Alice Android",
            Some(&node_b),
        )
        .await
        .unwrap();
    {
        let s = alice_dev2.profiles_mut().active_session_mut().unwrap();
        s.social_graph.vault_config = vault_cfg;
    }
    alice_dev2.sync_vault_according_to_config().await.unwrap();

    // Both devices start at the exact same SocialGraph version.
    let charlie_rune = charlie.generate_contact_rune(vec![node_b.clone()]).unwrap();
    let dave_rune = dave.generate_contact_rune(vec![node_c.clone()]).unwrap();

    // Device 1 adds Charlie and pushes Vault (v -> v+1).
    alice.add_friend_from_rune(&charlie_rune, None).await.unwrap();
    alice.sync_vault_according_to_config().await.unwrap();

    // Device 2 concurrently adds Dave WITHOUT pulling first (also bumps local v -> v+1!).
    alice_dev2.add_friend_from_rune(&dave_rune, None).await.unwrap();
    // CRDT merge MUST detect equal-version divergent content, merge Charlie + Dave into v+2, and push!
    alice_dev2.sync_vault_according_to_config().await.unwrap();

    let dev2_friends = &alice_dev2
        .profiles()
        .active_session()
        .unwrap()
        .social_graph
        .friends;
    assert!(
        dev2_friends.contains_key(&charlie_acc.rune_id)
            && dev2_friends.contains_key(&dave_acc.rune_id),
        "Device 2 must contain BOTH Charlie and Dave after equal-version CRDT vault merge"
    );

    // Device 1 now syncs and receives the merged v+2 vault containing Dave as well!
    alice.sync_vault_according_to_config().await.unwrap();
    let dev1_friends = &alice
        .profiles()
        .active_session()
        .unwrap()
        .social_graph
        .friends;
    assert!(
        dev1_friends.contains_key(&charlie_acc.rune_id)
            && dev1_friends.contains_key(&dave_acc.rune_id),
        "Device 1 must also contain BOTH Charlie and Dave after pulling merged vault"
    );

    alice.lock_profile().await;
    alice_dev2.lock_profile().await;
    bob.lock_profile().await;
    charlie.lock_profile().await;
    dave.lock_profile().await;
    node_b_task.abort();
    node_c_task.abort();
}

#[tokio::test]
async fn lww_tombstones_prevent_vault_resurrection_and_multidevice_dm_decrypts() {
    let node_a_dir = TempDir::new().unwrap();
    let node_b_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let (node_a, _st_a, node_a_task) = spawn_node(&node_a_dir, 512 * 1024).await;
    let (node_b, _st_b, node_b_task) = spawn_node(&node_b_dir, 512 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice-lww").await;
    let mut bob_dev1 = new_daemon(&daemons_dir, "bob-dev1").await;

    let alice_acc = alice
        .create_account("Alice", "alice-pw", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob_dev1
        .create_account("Bob", "bob-pw", false, SeedWordCount::Words12, "Bob Mac")
        .await
        .unwrap();

    alice.add_known_node(node_a.clone()).await.unwrap();
    alice.add_known_node(node_b.clone()).await.unwrap();
    bob_dev1.add_known_node(node_a.clone()).await.unwrap();

    let vault_cfg = VaultConfig {
        mode: VaultSyncMode::Manual,
        manual_nodes: vec![node_a.clone()],
        auto_replica_count: 1,
    };
    {
        let s = alice.profiles_mut().active_session_mut().unwrap();
        s.social_graph.vault_config = vault_cfg.clone();
    }

    let bob_rune = bob_dev1.generate_contact_rune(vec![node_a.clone()]).unwrap();
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    let dm_chan = ChannelId(uuid::Uuid::nil());
    let chat = alice
        .create_dm_chat(&bob_acc.rune_id, PrivacyLevel::Common, Some("Secretless".into()))
        .await
        .unwrap();

    // Sync initial vault containing Bob + DM chat + Node B.
    assert!(alice.sync_vault_according_to_config().await.unwrap() >= 1);

    // 1. Delete DM chat locally, then run sync_vault -> MUST NOT resurrect from remote vault!
    alice
        .delete_dm_chat(&bob_acc.rune_id, Some(chat.chat_id))
        .await
        .unwrap();
    alice.sync_vault_according_to_config().await.unwrap();
    assert!(
        !alice
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .dm_chats
            .contains_key(&chat.chat_id),
        "deleted DM chat must NEVER resurrect after sync_vault"
    );

    // 2. Remove friend Bob & remove Node B, then sync_vault -> NEITHER may resurrect!
    alice.remove_friend(&bob_acc.rune_id).await.unwrap();
    alice.remove_known_node(node_b.node_id).await.unwrap();
    alice.sync_vault_according_to_config().await.unwrap();
    {
        let sg = &alice.profiles().active_session().unwrap().social_graph;
        assert!(
            !sg.friends.contains_key(&bob_acc.rune_id),
            "removed friend must NEVER resurrect after sync_vault"
        );
        assert!(
            !sg.known_nodes.iter().any(|n| n.node_id == node_b.node_id),
            "removed node must NEVER resurrect after sync_vault"
        );
    }

    // 3. Verify Alice's Device 2 restoring from the synced vault ALSO sees Bob & chat deleted!
    let mut alice_dev2 = new_daemon(&daemons_dir, "alice-lww-dev2").await;
    alice_dev2
        .recover_from_seed(
            &alice_acc.mnemonic,
            "Alice",
            "alice-pw2",
            false,
            "Alice Phone",
            Some(&node_a),
        )
        .await
        .unwrap();
    {
        let sg2 = &alice_dev2.profiles().active_session().unwrap().social_graph;
        assert!(!sg2.friends.contains_key(&bob_acc.rune_id));
        assert!(!sg2.dm_chats.contains_key(&chat.chat_id));
    }

    // 4. Explicitly re-adding Bob later MUST cleanly beat the older tombstone!
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    alice.sync_vault_according_to_config().await.unwrap();
    assert!(
        alice
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .friends
            .contains_key(&bob_acc.rune_id),
        "explicitly re-adding a previously removed friend must beat older tombstone"
    );

    // 5. Multi-device DM sealing: Bob signs in on Device 2 (different X25519 key!) and publishes profile.
    bob_dev1
        .update_profile("Bob".into(), "dev1".into(), vec![node_a.clone()])
        .await
        .unwrap();
    let mut bob_dev2 = new_daemon(&daemons_dir, "bob-dev2").await;
    bob_dev2
        .recover_from_seed(
            &bob_acc.mnemonic,
            "Bob",
            "bob-pw2",
            false,
            "Bob Android",
            Some(&node_a),
        )
        .await
        .unwrap();
    bob_dev2.add_known_node(node_a.clone()).await.unwrap();
    bob_dev2
        .update_profile("Bob".into(), "dev2".into(), vec![node_a.clone()])
        .await
        .unwrap();
    let _ = bob_dev2.sync_mailbox(&node_a, 0, dm_chan).await.unwrap();
    // Ensure Bob Dev2 has Alice as friend (via FriendHello or explicit add)
    let alice_rune = alice.generate_contact_rune(vec![node_a.clone()]).unwrap();
    bob_dev2
        .add_friend_from_rune(&alice_rune, None)
        .await
        .unwrap();

    // Alice refreshes Bob's UserProfileCard (contains Device 2's fresh X25519 key!) and sends Common + Shadow DMs.
    let _ = alice.fetch_user_profile(&node_a, &bob_acc.rune_id).await.unwrap();
    let chat2 = alice
        .create_dm_chat(&bob_acc.rune_id, PrivacyLevel::Common, Some("MultiDev".into()))
        .await
        .unwrap();
    alice
        .send_direct_message_full(
            &bob_acc.rune_id,
            Some(chat2.chat_id),
            dm_chan,
            PrivacyLevel::Common,
            "Hello Bob Device 2 (Common)!",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

    let (dev2_common, _) = bob_dev2.sync_mailbox(&node_a, 0, dm_chan).await.unwrap();
    assert!(
        dev2_common
            .iter()
            .any(|m| m.body == "Hello Bob Device 2 (Common)!"),
        "Bob's 2nd device (with fresh X25519 key) MUST decrypt Alice's Common DM!"
    );

    // Shadow DM over RAM-only ephemeral relay MUST also decrypt on Bob Device 2!
    let _ = bob_dev2.poll_ephemeral_relay(&node_a, dm_chan).await.unwrap();
    alice
        .send_direct_message_full(
            &bob_acc.rune_id,
            Some(chat2.chat_id),
            dm_chan,
            PrivacyLevel::Shadow,
            "Hello Bob Device 2 (Shadow)!",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let dev2_shadow = bob_dev2.poll_ephemeral_relay(&node_a, dm_chan).await.unwrap();
    assert!(
        dev2_shadow
            .iter()
            .any(|m| m.body == "Hello Bob Device 2 (Shadow)!"),
        "Bob's 2nd device MUST decrypt Alice's Shadow DM!"
    );

    alice.lock_profile().await;
    alice_dev2.lock_profile().await;
    bob_dev1.lock_profile().await;
    bob_dev2.lock_profile().await;
    node_a_task.abort();
    node_b_task.abort();
}

#[tokio::test]
async fn readding_deleted_friend_preserves_new_dm_and_delete_account_ignores_dead_node() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();
    let (node_a, _st_a, node_a_task) = spawn_node(&node_dir, 512 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice-readd").await;
    let mut bob = new_daemon(&daemons_dir, "bob-readd").await;

    let _alice_acc = alice
        .create_account("Alice", "alice-pw", false, SeedWordCount::Words12, "Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "bob-pw", false, SeedWordCount::Words12, "Linux")
        .await
        .unwrap();

    alice.add_known_node(node_a.clone()).await.unwrap();
    bob.add_known_node(node_a.clone()).await.unwrap();
    {
        let s = alice.profiles_mut().active_session_mut().unwrap();
        s.social_graph.vault_config = VaultConfig {
            mode: VaultSyncMode::Manual,
            manual_nodes: vec![node_a.clone()],
            auto_replica_count: 1,
        };
    }

    let bob_rune = bob.generate_contact_rune(vec![node_a.clone()]).unwrap();
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    alice.remove_friend(&bob_acc.rune_id).await.unwrap();
    // Immediately re-add Bob in the same second and create a DM chat.
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    let new_chat = alice
        .create_dm_chat(&bob_acc.rune_id, PrivacyLevel::Common, Some("Fresh".into()))
        .await
        .unwrap();
    alice.sync_vault_according_to_config().await.unwrap();
    assert!(
        alice
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .dm_chats
            .contains_key(&new_chat.chat_id),
        "new DM chat created right after re-adding a removed friend must survive vault sync"
    );

    // Delete account everywhere with a blackhole/unreachable node alongside healthy node_a.
    // Must complete promptly in parallel (< 4s) and remove the local profile.
    let mut dead_node = node_a.clone();
    dead_node.node_id = rune_proto::NodeId(rune_proto::PublicKeyBytes([0xee; 32]));
    dead_node.api_url = Some("http://192.0.2.1:8445".into());
    dead_node.relay_url = None;
    dead_node.direct_addrs.clear();
    let started = std::time::Instant::now();
    alice
        .delete_account_everywhere("alice-pw", &[dead_node, node_a.clone()])
        .await
        .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "delete_account_everywhere must not hang on dead nodes (took {:?})",
        started.elapsed()
    );
    assert!(alice.profiles().active_session().is_none());
    assert!(alice.list_visible_profiles().await.unwrap().is_empty());

    bob.lock_profile().await;
    node_a_task.abort();
}

#[tokio::test]
async fn daemon_fetches_embedded_turn_ice_credentials_from_node() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let cfg = NodeConfig::public_preset(node_dir.path().to_path_buf(), None);
    let kp = NodeKeyPair::load_or_generate(&cfg.key_path()).unwrap();
    let node_id = kp.node_id();
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let turn_srv = rune_node::turn::EmbeddedTurnServer::start_custom(
        "127.0.0.1:0",
        "127.0.0.1".into(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        "rune".into(),
        52000,
        52100,
        8,
        3600,
        false,
        false,
    )
    .await
    .unwrap();
    let turn_port = turn_srv.bound_addr().port();
    let svc = NodeService::new(cfg, kp, storage).with_turn_runtime(turn_srv.runtime_info());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let node_task = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(svc)).await;
    });

    let node_ep = NodeEndpoint {
        node_id,
        relay_url: None,
        api_url: Some(format!("http://{addr}")),
        direct_addrs: vec![],
    };

    let mut alice = new_daemon(&daemons_dir, "alice-turn").await;
    alice
        .create_account("Alice", "pw", false, SeedWordCount::Words12, "Mac")
        .await
        .unwrap();
    alice.add_known_node(node_ep.clone()).await.unwrap();

    let servers = alice
        .get_voice_ice_servers(None, Some(node_ep))
        .await
        .unwrap();
    assert!(
        servers
            .iter()
            .any(|s| s.urls.contains(&format!("stun:127.0.0.1:{turn_port}"))),
        "expected STUN server from embedded TURN node, got {servers:?}"
    );
    assert!(
        servers.iter().any(|s| {
            s.urls
                .contains(&format!("turn:127.0.0.1:{turn_port}?transport=udp"))
                && s.urls
                    .contains(&format!("turn:127.0.0.1:{turn_port}?transport=tcp"))
                && s.username.is_some()
                && s.credential.is_some()
        }),
        "expected authenticated UDP+TCP TURN server from embedded TURN node, got {servers:?}"
    );

    alice.lock_profile().await;
    turn_srv.close().await.unwrap();
    node_task.abort();
}

#[tokio::test]
async fn audit_p0_p1_p2_daemon_hardening_multidevice_secret_inbox_edit_delete_ssrf_and_epochs() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();

    let (node_ep, _node_storage, node_task) = spawn_node(&node_dir, 10 * 1024 * 1024).await;
    let dm_chan = ChannelId(uuid::Uuid::nil());

    // 1. Create Alice (Device 1) & Bob and connect via contact rune + publish profile cards.
    let mut alice1 = new_daemon(&daemons_dir, "audit-alice-1").await;
    let alice_acc = alice1
        .create_account("Alice", "a-pass", false, SeedWordCount::Words12, "Mac 1")
        .await
        .unwrap();
    alice1.add_known_node(node_ep.clone()).await.unwrap();
    alice1
        .update_profile("Alice".into(), String::new(), vec![node_ep.clone()])
        .await
        .unwrap();

    // SSRF guard: cloud metadata address MUST be rejected by add_known_node!
    let ssrf_node = NodeEndpoint {
        node_id: rune_proto::NodeId(rune_proto::PublicKeyBytes([0x99; 32])),
        relay_url: None,
        api_url: Some("http://169.254.169.254/latest/meta-data".into()),
        direct_addrs: vec![],
    };
    assert!(
        alice1.add_known_node(ssrf_node).await.is_err(),
        "cloud metadata SSRF endpoint must be rejected"
    );

    // Non-displacement guard: adding a second external node must NOT hijack primary index 0!
    let ext_primary = NodeEndpoint {
        node_id: rune_proto::NodeId(rune_proto::PublicKeyBytes([0xA1; 32])),
        relay_url: None,
        api_url: Some("https://primary.example.test:8445".into()),
        direct_addrs: vec![],
    };
    let ext_secondary = NodeEndpoint {
        node_id: rune_proto::NodeId(rune_proto::PublicKeyBytes([0xA2; 32])),
        relay_url: None,
        api_url: Some("https://secondary.example.test:8445".into()),
        direct_addrs: vec![],
    };
    alice1.add_known_node(ext_primary.clone()).await.unwrap();
    alice1.add_known_node(ext_secondary.clone()).await.unwrap();
    assert_eq!(
        alice1
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .known_nodes[0]
            .node_id,
        ext_primary.node_id,
        "adding a secondary external node must NOT hijack existing primary node at index 0"
    );
    // Clean up dummy external nodes so local test node stays active for mailbox/relay tests.
    alice1.remove_known_node(ext_primary.node_id).await.unwrap();
    alice1.remove_known_node(ext_secondary.node_id).await.unwrap();

    // Recover Alice Device 2 from seed so Alice has 2 linked devices in her signed UserProfileCard!
    let mut alice2 = new_daemon(&daemons_dir, "audit-alice-2").await;
    alice2
        .recover_from_seed(
            &alice_acc.mnemonic,
            "Alice",
            "a2-pass",
            false,
            "Mac 2",
            Some(&node_ep),
        )
        .await
        .unwrap();
    alice2.add_known_node(node_ep.clone()).await.unwrap();
    // Refresh Alice Device 1's cached copy of her own multi-device UserProfileCard.
    alice1
        .fetch_user_profile(&node_ep, &alice_acc.rune_id)
        .await
        .unwrap();

    let mut bob = new_daemon(&daemons_dir, "audit-bob").await;
    let bob_acc = bob
        .create_account("Bob", "b-pass", false, SeedWordCount::Words12, "Bob Mac")
        .await
        .unwrap();
    bob.add_known_node(node_ep.clone()).await.unwrap();
    bob.update_profile("Bob".into(), String::new(), vec![node_ep.clone()])
        .await
        .unwrap();
    bob.profiles_mut()
        .configure_secret_layer("bob-secret-pw")
        .await
        .unwrap();

    let bob_rune = bob.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    alice1.add_friend_from_rune(&bob_rune, None).await.unwrap();
    alice2.add_friend_from_rune(&bob_rune, None).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice1.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    // 2. Multi-device Common DM self-copy: Alice Device 1 sends DM to Bob -> Alice Device 2 syncs it too!
    let dm_id = alice1
        .send_direct_message(&bob_acc.rune_id, dm_chan, PrivacyLevel::Common, "hello from dev1")
        .await
        .unwrap();
    let (bob_dms, _) = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    assert_eq!(bob_dms.len(), 1);
    assert_eq!(bob_dms[0].body, "hello from dev1");

    let (alice2_self_dms, _) = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    assert_eq!(
        alice2_self_dms.len(),
        1,
        "Alice Device 2 must receive self-copy of Common DM sent by Device 1"
    );
    assert_eq!(alice2_self_dms[0].body, "hello from dev1");
    assert_eq!(alice2_self_dms[0].sender_pubkey, alice_acc.rune_id);
    assert_eq!(
        alice2_self_dms[0].scope_id,
        DaemonEngine::dm_scope_id(&bob_acc.rune_id, None)
    );

    // 3. DM Edit & Delete propagation across peers!
    let alice_scope = DaemonEngine::dm_scope_id(&bob_acc.rune_id, None);
    let bob_scope = DaemonEngine::dm_scope_id(&alice_acc.rune_id, None);
    alice1
        .edit_direct_or_group_message(&alice_scope, dm_chan, dm_id, "edited by alice".into())
        .await
        .unwrap();
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let bob_msgs = bob
        .profiles()
        .read_decrypted_messages(&bob_scope, &dm_chan)
        .await
        .unwrap();
    assert_eq!(bob_msgs.len(), 1);
    assert_eq!(bob_msgs[0].body, "edited by alice");
    assert!(bob_msgs[0].edited_at.is_some());

    alice1
        .delete_direct_or_group_message(&alice_scope, dm_chan, dm_id)
        .await
        .unwrap();
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let bob_after_del = bob
        .profiles()
        .read_decrypted_messages(&bob_scope, &dm_chan)
        .await
        .unwrap();
    assert!(
        bob_after_del[0].is_deleted,
        "DM deletion must propagate to recipient"
    );

    // 4. Persisted `pending_secret_inbox` survives full profile lock & restart!
    alice1
        .profiles_mut()
        .configure_secret_layer("alice-secret-pw")
        .await
        .unwrap();
    let secret_chat = alice1
        .create_dm_chat(&bob_acc.rune_id, PrivacyLevel::Secret, Some("Vault".into()))
        .await
        .unwrap();
    // Lock Bob's Secret layer BEFORE Alice sends a Secret message!
    bob.profiles_mut().lock_secret_layer();
    // Ensure Bob is online on relay so Alice delivers live encrypted Secret DM via relay.
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = alice1
        .send_direct_message_full(
            &bob_acc.rune_id,
            Some(secret_chat.chat_id),
            dm_chan,
            PrivacyLevel::Secret,
            "sealed while bob secret locked",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    // Bob receives it while Secret layer is locked -> persisted to SQLite `pending_secret_inbox`!
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    // Simulate full app lock/restart of Bob!
    bob.lock_profile().await;
    bob.unlock_profile(Some(bob_acc.profile_id), "b-pass")
        .await
        .unwrap();
    bob.profiles_mut()
        .unlock_secret_layer("bob-secret-pw")
        .await
        .unwrap();
    let drained = bob.process_incoming_p2p_events(dm_chan).await.unwrap();
    assert!(
        drained.iter().any(|m| m.body == "sealed while bob secret locked"),
        "persisted pending_secret_inbox must deliver sealed Secret DM after restart & Secret unlock"
    );

    // 5. SuperSecret zero-SQLite-receipts invariant!
    let ss_chat = alice1
        .create_dm_chat(
            &bob_acc.rune_id,
            PrivacyLevel::SuperSecret,
            Some("Ephemeral".into()),
        )
        .await
        .unwrap();
    let ss_scope = DaemonEngine::dm_scope_id(&bob_acc.rune_id, Some(ss_chat.chat_id));
    let fake_ss_msg = rune_proto::MessageId::new();
    alice1
        .mark_message_read(ss_scope.clone(), Some(bob_acc.rune_id), fake_ss_msg)
        .await
        .unwrap();
    let ss_receipts = alice1
        .profiles()
        .storage()
        .list_receipts_for_scope(alice_acc.profile_id, &ss_scope)
        .await
        .unwrap();
    assert!(
        ss_receipts.is_empty(),
        "SuperSecret chats must NEVER persist receipts in SQLite!"
    );

    // 6. E2EE CallSignal roundtrip: Alice encrypts & sends to Bob -> Bob decrypts transparently!
    alice1
        .send_call_signal(
            "voice:dm:test-e2ee".into(),
            bob_acc.rune_id,
            r#"{"kind":"offer","sdp":"v=0"}"#.into(),
            Some(node_ep.clone()),
        )
        .await
        .unwrap();
    let polled_sigs = bob
        .poll_call_signals(Some("voice:dm:test-e2ee"), Some(node_ep.clone()))
        .await
        .unwrap();
    assert_eq!(polled_sigs.len(), 1);
    assert_eq!(polled_sigs[0].signal_json, r#"{"kind":"offer","sdp":"v=0"}"#);

    // 7. LocalMessageReader `session_epoch` guard: cloned reader MUST fail after lock_profile()!
    let reader = alice1.profiles().local_message_reader().unwrap();
    alice1.lock_profile().await;
    let err = reader
        .read_hydrated_history(&alice_scope, &dm_chan, false, 2_000_000_000, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, rune_daemon::error::DaemonError::ProfileLocked),
        "LocalMessageReader cloned before lock must refuse decryption after lock, got {err:?}"
    );

    alice2.lock_profile().await;
    bob.lock_profile().await;
    node_task.abort();
}

#[tokio::test]
async fn review_fixes_strict_e2ee_call_signal_no_mailbox_downgrade_live_double_ratchet_and_per_msg_super_secret() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();
    let (node_ep, _node_storage, node_task) = spawn_node(&node_dir, 10 * 1024 * 1024).await;
    let dm_chan = ChannelId(uuid::Uuid::nil());

    let mut alice = new_daemon(&daemons_dir, "review-alice").await;
    let mut bob = new_daemon(&daemons_dir, "review-bob").await;

    let alice_acc = alice
        .create_account("Alice", "a-pass", false, SeedWordCount::Words12, "AliceMac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "b-pass", false, SeedWordCount::Words12, "BobMac")
        .await
        .unwrap();
    alice.add_known_node(node_ep.clone()).await.unwrap();
    bob.add_known_node(node_ep.clone()).await.unwrap();

    // Mutual friend handshake
    let bob_rune = bob.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = alice.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();

    // 1. Strict E2EE CallSignal (ZERO plaintext downgrade!):
    //    Inject a raw PLAINTEXT `CallSignalPacket` directly onto `rune-node` -> Bob MUST drop it!
    {
        let node_client = rune_daemon::node_client::NodeHttpClient::new();
        let alice_id_kp = rune_core::keys::IdentityKeyPair::from_secret_bytes(
            alice
                .profiles()
                .active_session()
                .unwrap()
                .identity
                .to_secret_bytes(),
        );
        node_client
            .post_call_signal(
                &node_ep,
                &alice_id_kp,
                "voice:dm:forged-plaintext",
                &bob_acc.rune_id,
                r#"{"kind":"offer","sdp":"v=0\r\na=fingerprint:sha-256 EVIL"}"#,
            )
            .await
            .unwrap();
    }
    let dropped = bob
        .poll_call_signals(Some("voice:dm:forged-plaintext"), Some(node_ep.clone()))
        .await
        .unwrap();
    assert!(
        dropped.is_empty(),
        "plaintext unencrypted CallSignalPacket MUST be strictly rejected (no MITM downgrade!)"
    );

    // 2. Zero unauthenticated legacy Mailbox downgrade:
    //    Push an unsigned raw `SealedPeerPacket` claiming to be from Alice into Bob's mailbox ->
    //    Bob's `sync_mailbox` MUST reject it!
    {
        let bob_x25519 = bob
            .profiles()
            .active_session()
            .unwrap()
            .device
            .x25519_public();
        let forged_sealed = rune_core::outbox::seal_for_peer(
            &bob_x25519,
            b"forged-unauthenticated-mailbox-payload",
            b"rune:v1:common-mailbox-dm",
        )
        .unwrap();
        let raw_forged = postcard::to_allocvec(&forged_sealed).unwrap();
        let node_client = rune_daemon::node_client::NodeHttpClient::new();
        let alice_id_kp = rune_core::keys::IdentityKeyPair::from_secret_bytes(
            alice
                .profiles()
                .active_session()
                .unwrap()
                .identity
                .to_secret_bytes(),
        );
        node_client
            .push_mailbox(
                &node_ep,
                &alice_id_kp,
                &bob_acc.rune_id,
                rune_proto::MessageId::new(),
                raw_forged,
                None,
            )
            .await
            .unwrap();
    }
    let (forged_dms, forged_welcomes) = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    assert!(
        forged_dms.is_empty() && forged_welcomes.is_empty(),
        "unauthenticated legacy SealedPeerPacket MUST be rejected by sync_mailbox"
    );

    // 3. Live Double Ratchet (`RDR3`) FS + PCS across Shadow AND RAM-only SuperSecret DMs!
    //    Multi-turn bidirectional Shadow DM exchange exercises DH ratchet steps & SQLite persistence!
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = alice.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let m1 = alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::Shadow,
            "ratchet shadow turn 1",
        )
        .await
        .unwrap();
    let bob_r1 = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    assert!(bob_r1.iter().any(|m| m.msg_id == m1 && m.body == "ratchet shadow turn 1"));

    let m2 = bob
        .send_direct_message(
            &alice_acc.rune_id,
            dm_chan,
            PrivacyLevel::Shadow,
            "ratchet shadow reply (PCS step!)",
        )
        .await
        .unwrap();
    let alice_r2 = alice.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    assert!(
        alice_r2
            .iter()
            .any(|m| m.msg_id == m2 && m.body == "ratchet shadow reply (PCS step!)")
    );

    let m3 = alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::Shadow,
            "ratchet shadow turn 3 (post-PCS)",
        )
        .await
        .unwrap();
    let bob_r3 = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    assert!(
        bob_r3
            .iter()
            .any(|m| m.msg_id == m3 && m.body == "ratchet shadow turn 3 (post-PCS)")
    );

    // 4. Per-message `SuperSecret` DM inside a Common DM scope:
    //    - Uses RAM-only Double Ratchet (zero disk persistence)
    //    - `mark_message_read` on that per-message SuperSecret msg writes ZERO rows to SQLite `receipts`!
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let ss_msg_id = alice
        .send_direct_message(
            &bob_acc.rune_id,
            dm_chan,
            PrivacyLevel::SuperSecret,
            "ephemeral per-message supersecret",
        )
        .await
        .unwrap();
    let bob_ss = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    assert!(
        bob_ss
            .iter()
            .any(|m| m.msg_id == ss_msg_id && m.body == "ephemeral per-message supersecret")
    );
    let bob_dm_scope = DaemonEngine::dm_scope_id(&alice_acc.rune_id, None);
    bob.mark_message_read(bob_dm_scope.clone(), Some(alice_acc.rune_id), ss_msg_id)
        .await
        .unwrap();
    let bob_receipts = bob
        .profiles()
        .storage()
        .list_receipts_for_scope(bob_acc.profile_id, &bob_dm_scope)
        .await
        .unwrap();
    assert!(
        !bob_receipts.iter().any(|r| r.msg_id == ss_msg_id),
        "per-message SuperSecret inside a Common DM must NEVER leak into SQLite receipts!"
    );

    // Burning SuperSecret wipes RAM messages & RAM ratchets cleanly.
    alice
        .close_super_secret_session(&bob_acc.rune_id, true)
        .await
        .unwrap();
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();

    alice.lock_profile().await;
    bob.lock_profile().await;
    node_task.abort();
}

#[tokio::test]
async fn send_guild_file_persists_sender_local_message_across_sync_and_restart() {
    let node_dir = tempfile::tempdir().unwrap();
    let daemons_dir = tempfile::tempdir().unwrap();
    let (node_ep, _node_storage, node_task) = spawn_node(&node_dir, 4 * 1024 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice-guild-file").await;
    let alice_acc = alice
        .create_account("Alice", "alice-pw", false, SeedWordCount::Words12, "Mac")
        .await
        .unwrap();
    alice.add_known_node(node_ep.clone()).await.unwrap();
    let (guild, ch_id) = alice
        .create_guild(
            "Files Guild",
            node_ep.clone(),
            JoinPolicy::Public,
            HistoryVisibility::Shared,
        )
        .await
        .unwrap();

    let payload_bytes = b"hello encrypted guild attachment payload!";
    let (msg_id, ext_ref) = alice
        .send_guild_file(
            &guild.guild_id,
            ch_id,
            "design.pdf".into(),
            "application/pdf".into(),
            payload_bytes,
            None,
        )
        .await
        .unwrap();

    // Syncing guild immediately skips our own cached envelope via `already_processed`,
    // so the sender MUST already have the file message in local SQLite!
    let _ = alice.sync_guild(&guild.guild_id, 0).await.unwrap();
    let scope_id = format!("guild:{}", guild.guild_id.0);
    let msgs_before_restart = alice
        .profiles()
        .read_decrypted_messages(&scope_id, &ch_id)
        .await
        .unwrap();
    let own_msg = msgs_before_restart
        .iter()
        .find(|m| m.msg_id == msg_id)
        .expect("sender's own guild file message must be persisted in local SQLite");
    assert!(
        own_msg.body.contains("RUNE_RICH") && own_msg.body.contains("design.pdf"),
        "expected rendered RUNE_RICH attachment body, got: {}",
        own_msg.body
    );

    // Simulate full restart: lock & unlock profile and ensure message survives!
    alice.lock_profile().await;
    alice
        .unlock_profile(Some(alice_acc.profile_id), "alice-pw")
        .await
        .unwrap();
    let _ = alice.sync_guild(&guild.guild_id, 0).await.unwrap();
    let msgs_after_restart = alice
        .profiles()
        .read_decrypted_messages(&scope_id, &ch_id)
        .await
        .unwrap();
    assert!(
        msgs_after_restart.iter().any(|m| m.msg_id == msg_id),
        "sender's guild file message must survive lock/unlock restart"
    );
    let downloaded = alice.fetch_and_decrypt_blob(&ext_ref, None).await.unwrap();
    assert_eq!(downloaded, payload_bytes);

    alice.lock_profile().await;
    node_task.abort();
}

#[tokio::test]
async fn group_parallel_creation_and_group_read_by_receipts_between_non_friends() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();
    let (node_ep, _st, node_task) = spawn_node(&node_dir, 1024 * 1024).await;

    let mut alice = new_daemon(&daemons_dir, "alice-grp-read").await;
    let mut bob = new_daemon(&daemons_dir, "bob-grp-read").await;
    let mut charlie = new_daemon(&daemons_dir, "charlie-grp-read").await;

    let alice_acc = alice
        .create_account("Alice", "pw-a", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "pw-b", false, SeedWordCount::Words12, "Bob Mac")
        .await
        .unwrap();
    let charlie_acc = charlie
        .create_account("Charlie", "pw-c", false, SeedWordCount::Words12, "Charlie Mac")
        .await
        .unwrap();

    for d in [&mut alice, &mut bob, &mut charlie] {
        d.add_known_node(node_ep.clone()).await.unwrap();
    }

    // Alice is friends with Bob and Charlie; Bob and Charlie are NOT direct friends with each other.
    let bob_rune = bob.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    let charlie_rune = charlie.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    let alice_rune = alice.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    alice.add_friend_from_rune(&bob_rune, None).await.unwrap();
    alice.add_friend_from_rune(&charlie_rune, None).await.unwrap();
    bob.add_friend_from_rune(&alice_rune, None).await.unwrap();
    charlie.add_friend_from_rune(&alice_rune, None).await.unwrap();

    // Ensure Bob & Charlie publish fresh KeyPackages & profile cards on the shared node.
    alice
        .update_profile("Alice".into(), "".into(), vec![node_ep.clone()])
        .await
        .unwrap();
    bob.update_profile("Bob".into(), "".into(), vec![node_ep.clone()])
        .await
        .unwrap();
    charlie
        .update_profile("Charlie".into(), "".into(), vec![node_ep.clone()])
        .await
        .unwrap();
    bob.publish_my_key_package(&node_ep).await.unwrap();
    charlie.publish_my_key_package(&node_ep).await.unwrap();

    // Parallel multi-member group creation (Common tier)
    let grp = alice
        .create_group(
            "Fast Group".into(),
            vec![bob_acc.rune_id, charlie_acc.rune_id],
            PrivacyLevel::Common,
            Some(node_ep.clone()),
        )
        .await
        .unwrap();
    let group_id = grp.group_id;
    let dm_chan = ChannelId(uuid::Uuid::nil());

    // Bob and Charlie sync their mailboxes to join the group via Welcome + GroupConfigUpdate.
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = charlie.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    // Alice sends a group message.
    let msg_id = alice
        .send_group_message(&group_id, "Who read this?", None)
        .await
        .unwrap();
    let bob_msgs = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    let charlie_msgs = charlie.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    assert!(bob_msgs.iter().any(|m| m.msg_id == msg_id));
    assert!(charlie_msgs.iter().any(|m| m.msg_id == msg_id));

    // Both Bob and Charlie mark the group message as read -> receipts fan out to all group members.
    let group_scope = format!("group:{}", group_id.0);
    bob.mark_message_read(group_scope.clone(), None, msg_id)
        .await
        .unwrap();
    charlie
        .mark_message_read(group_scope.clone(), None, msg_id)
        .await
        .unwrap();

    // Alice polls relay & mailbox -> receives read receipts from BOTH Bob and Charlie.
    let _ = alice.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = alice.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    // Bob polls relay & mailbox -> ALSO accepts Charlie's read receipt despite NOT being direct friends!
    let _ = bob.poll_ephemeral_relay(&node_ep, dm_chan).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    let alice_reader = alice.profiles().local_message_reader().unwrap();
    let alice_history = alice_reader
        .read_hydrated_history(&group_scope, &dm_chan, false, 0, None, None)
        .await
        .unwrap();
    let hydrated_msg = alice_history
        .iter()
        .find(|m| m.msg_id == msg_id)
        .expect("group message must exist in hydrated history");
    assert_eq!(hydrated_msg.receipt_status, Some(ReceiptStatus::Read));
    assert!(
        hydrated_msg.read_by.iter().any(|r| r.by == bob_acc.rune_id && r.status == ReceiptStatus::Read),
        "Alice must see Bob in read_by: {:?}",
        hydrated_msg.read_by
    );
    assert!(
        hydrated_msg.read_by.iter().any(|r| r.by == charlie_acc.rune_id && r.status == ReceiptStatus::Read),
        "Alice must see Charlie in read_by: {:?}",
        hydrated_msg.read_by
    );
    assert!(
        !hydrated_msg.read_by.iter().any(|r| r.by == alice_acc.rune_id),
        "read_by must not include self"
    );

    let bob_reader = bob.profiles().local_message_reader().unwrap();
    let bob_history = bob_reader
        .read_hydrated_history(&group_scope, &dm_chan, false, 0, None, None)
        .await
        .unwrap();
    let bob_hydrated_msg = bob_history
        .iter()
        .find(|m| m.msg_id == msg_id)
        .expect("group message must exist in Bob hydrated history");
    assert!(
        bob_hydrated_msg
            .read_by
            .iter()
            .any(|r| r.by == charlie_acc.rune_id && r.status == ReceiptStatus::Read),
        "Bob must accept non-friend group member Charlie's read receipt: {:?}",
        bob_hydrated_msg.read_by
    );

    alice.lock_profile().await;
    bob.lock_profile().await;
    charlie.lock_profile().await;
    node_task.abort();
}

#[tokio::test]
async fn group_owner_leave_handover_and_two_device_group_sync() {
    let node_dir = TempDir::new().unwrap();
    let daemons_dir = TempDir::new().unwrap();
    let (node_ep, _st, node_task) = spawn_node(&node_dir, 1024 * 1024).await;
    let dm_chan = ChannelId(uuid::Uuid::nil());

    // 1. Create Alice Dev1 and Bob, publish profiles to shared node.
    let mut alice1 = new_daemon(&daemons_dir, "alice-dev1-grp-sync").await;
    let mut bob = new_daemon(&daemons_dir, "bob-grp-sync").await;

    let alice_acc = alice1
        .create_account("Alice", "pw-a1", false, SeedWordCount::Words12, "Alice Mac")
        .await
        .unwrap();
    let bob_acc = bob
        .create_account("Bob", "pw-b", false, SeedWordCount::Words12, "Bob Mac")
        .await
        .unwrap();

    alice1.add_known_node(node_ep.clone()).await.unwrap();
    bob.add_known_node(node_ep.clone()).await.unwrap();
    alice1
        .update_profile("Alice".into(), "".into(), vec![node_ep.clone()])
        .await
        .unwrap();
    bob.update_profile("Bob".into(), "".into(), vec![node_ep.clone()])
        .await
        .unwrap();
    alice1.sync_vault_according_to_config().await.unwrap();

    // 2. Link Alice Dev2 from seed (registers Dev2 into Alice's signed UserProfileCard on node).
    // Intentionally do NOT manually call `fetch_user_profile` on Alice Dev1 — `create_group` must
    // auto-discover Dev2 from the node!
    let mut alice2 = new_daemon(&daemons_dir, "alice-dev2-grp-sync").await;
    alice2
        .recover_from_seed(
            &alice_acc.mnemonic,
            "Alice",
            "pw-a2",
            false,
            "Alice Android",
            Some(&node_ep),
        )
        .await
        .unwrap();
    alice2.add_known_node(node_ep.clone()).await.unwrap();

    // Friendship between Alice and Bob.
    let bob_rune = bob.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    let alice_rune = alice1.generate_contact_rune(vec![node_ep.clone()]).unwrap();
    alice1.add_friend_from_rune(&bob_rune, None).await.unwrap();
    alice2.add_friend_from_rune(&bob_rune, None).await.unwrap();
    bob.add_friend_from_rune(&alice_rune, None).await.unwrap();

    // Publish KeyPackages for Bob and Alice Dev2 (for Scenario A immediate sibling onboarding).
    bob.publish_my_key_package(&node_ep).await.unwrap();
    alice2.publish_my_key_package(&node_ep).await.unwrap();

    // --- Scenario A: Alice Dev1 creates group; Alice Dev2 joins automatically & syncs all messages ---
    let grp = alice1
        .create_group(
            "Two-Device Squad".into(),
            vec![bob_acc.rune_id],
            PrivacyLevel::Common,
            Some(node_ep.clone()),
        )
        .await
        .unwrap();
    let group_id = grp.group_id;
    let group_scope = format!("group:{}", group_id.0);

    // Sync Bob & Alice Dev2 mailboxes -> both receive GroupConfig + MLS Welcome!
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    // Verify Alice Dev2 has the group in social_graph AND latest GroupConfig!
    let pid_a2 = alice2.profiles().active_session().unwrap().profile_id;
    assert!(
        alice2
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id),
        "Alice Dev2 must have group in social_graph immediately after mailbox sync"
    );
    let cfg_a2 = alice2
        .profiles()
        .storage()
        .load_latest_group_config(pid_a2, &group_id)
        .await
        .unwrap()
        .expect("Alice Dev2 must persist GroupConfig");
    assert_eq!(cfg_a2.name, "Two-Device Squad");

    // Alice Dev1 sends a message -> Bob AND Alice Dev2 both receive it!
    let m1 = alice1
        .send_group_message(&group_id, "hello from dev1", None)
        .await
        .unwrap();
    let bob_m1 = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    let a2_m1 = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    assert!(bob_m1.iter().any(|m| m.msg_id == m1 && m.body == "hello from dev1"));
    assert!(
        a2_m1.iter().any(|m| m.msg_id == m1 && m.body == "hello from dev1"),
        "Alice Dev2 must receive Alice Dev1's outbound group message via GroupSelfMessageCopy"
    );

    // Bob replies -> BOTH Alice Dev1 and Alice Dev2 decrypt Bob's MLS message!
    let m2 = bob
        .send_group_message(&group_id, "hello from bob", None)
        .await
        .unwrap();
    let a1_m2 = alice1.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    let a2_m2 = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    assert!(a1_m2.iter().any(|m| m.msg_id == m2 && m.body == "hello from bob"));
    assert!(
        a2_m2.iter().any(|m| m.msg_id == m2 && m.body == "hello from bob"),
        "Alice Dev2 must decrypt Bob's MLS GroupEnvelope"
    );

    // Alice Dev2 sends a message -> BOTH Bob and Alice Dev1 receive it!
    let m3 = alice2
        .send_group_message(&group_id, "hello from dev2", None)
        .await
        .unwrap();
    let bob_m3 = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    let a1_m3 = alice1.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    assert!(bob_m3.iter().any(|m| m.msg_id == m3 && m.body == "hello from dev2"));
    assert!(a1_m3.iter().any(|m| m.msg_id == m3 && m.body == "hello from dev2"));

    // --- Scenario B: Bob creates a group inviting Alice (only 1 Alice KP exists -> sibling self-heals via GroupDeviceJoinRequest!) ---
    alice1.publish_my_key_package(&node_ep).await.unwrap();
    let grp2 = bob
        .create_group(
            "Bob Invited Group".into(),
            vec![alice_acc.rune_id],
            PrivacyLevel::Common,
            Some(node_ep.clone()),
        )
        .await
        .unwrap();
    let gid2 = grp2.group_id;

    // Alice Dev1 gets the Welcome matching her KP; Alice Dev2 persists GroupConfig and sends GroupDeviceJoinRequest!
    let _ = alice1.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    // Alice Dev1 processes GroupDeviceJoinRequest -> sends Welcome to Dev2 + Commit to Bob!
    let _ = alice1.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();

    // Now Alice Dev2 can send an MLS-encrypted group message in Bob's group and Bob decrypts it!
    let m4 = alice2
        .send_group_message(&gid2, "dev2 self-healed into Bob's group!", None)
        .await
        .unwrap();
    let bob_m4 = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap().0;
    assert!(
        bob_m4
            .iter()
            .any(|m| m.msg_id == m4 && m.body == "dev2 self-healed into Bob's group!"),
        "Bob must decrypt message from Alice Dev2 after automatic GroupDeviceJoinRequest onboarding"
    );

    // --- Scenario C: Group owner (Alice Dev1) leaves -> ownership hands over to Bob, Dev2 syncs leave, last member Bob dissolves cleanly ---
    alice1
        .leave_group(&group_id)
        .await
        .expect("group owner leaving with remaining member must succeed without crypto error");
    assert!(
        !alice1
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id)
    );
    assert!(
        alice1
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .deleted_groups
            .contains_key(&group_id)
    );

    // Bob syncs -> becomes new group owner with OWNER_ALL and Alice is removed!
    let _ = bob.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    let pid_bob = bob.profiles().active_session().unwrap().profile_id;
    let bob_cfg = bob
        .profiles()
        .storage()
        .load_latest_group_config(pid_bob, &group_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bob_cfg.owner_pubkey, bob_acc.rune_id);
    assert!(!bob_cfg.is_member(&alice_acc.rune_id));
    assert!(bob_cfg.is_member(&bob_acc.rune_id));

    // Alice Dev2 syncs -> removes group cleanly from her social_graph as well!
    let _ = alice2.sync_mailbox(&node_ep, 0, dm_chan).await.unwrap();
    assert!(
        !alice2
            .profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id),
        "Alice Dev2 must remove group once Alice Dev1 leaves"
    );

    // Confirm Bob (now the LAST remaining member & owner) can ALSO leave/dissolve without error!
    bob.leave_group(&group_id)
        .await
        .expect("last member leaving group must dissolve cleanly without crypto error");
    assert!(
        !bob.profiles()
            .active_session()
            .unwrap()
            .social_graph
            .groups
            .contains_key(&group_id)
    );
    assert!(!group_scope.is_empty());

    alice1.lock_profile().await;
    alice2.lock_profile().await;
    bob.lock_profile().await;
    node_task.abort();
}
