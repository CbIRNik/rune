use rune_core::{
    identity::{export_profile_backup, sign_account_tombstone, verify_device_certificate},
    keys::{DeviceKeyPair, MasterSeed, SeedWordCount},
    lock::KdfParams,
    outbox::{SealedPeerPacket, open_from_peer},
};
use rune_daemon::{
    DaemonError,
    profile::{ProfileManager, ProfileUnlockResult},
    storage::DaemonStorage,
};
use rune_proto::{ChannelId, MessageId, PrivacyLevel, WipePolicy, WipeTarget};
use tempfile::TempDir;

#[tokio::test]
async fn daemon_pragmas_multi_account_hidden_profile_and_instant_password_change() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("daemon.db");
    let storage = DaemonStorage::open(&db_path).await.unwrap();

    // Verify SQLite durability & privacy pragmas (`wal`, `synchronous = 2`, `fk = 1`, `secure_delete = 1`).
    let (jm, sync, fk, sd) = storage.verify_pragmas().await.unwrap();
    assert_eq!(jm, "wal");
    assert_eq!(sync, 2);
    assert_eq!(fk, 1);
    assert_eq!(sd, 1);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let mut mgr = ProfileManager::new(storage, KdfParams::fast_for_tests());

    // 1. Create visible main account + hidden stealth account on the same device.
    let main_acc = mgr
        .create_account("Ivan", "main-pass", false, SeedWordCount::Words12, "MacBook", 1000)
        .await
        .unwrap();
    verify_device_certificate(&main_acc.device_cert).unwrap();

    let chan = ChannelId::new();
    mgr.record_local_message(
        "dm:bob",
        chan,
        MessageId::new(),
        PrivacyLevel::Common,
        PrivacyLevel::Common,
        main_acc.rune_id,
        "Hello before password rotation",
        None,
        1001,
    )
    .await
    .unwrap();

    // Instant local password rotation preserves DEK and decrypts existing messages!
    mgr.change_local_password("main-pass", "new-main-pass")
        .await
        .unwrap();
    mgr.lock_profile();

    // Old password rejected, new password unlocks and decrypts prior messages!
    assert!(matches!(
        mgr.unlock_profile(Some(main_acc.profile_id), "main-pass")
            .await
            .unwrap(),
        ProfileUnlockResult::InvalidPassword { failed_attempts: 1, .. }
    ));
    assert!(matches!(
        mgr.unlock_profile(Some(main_acc.profile_id), "new-main-pass")
            .await
            .unwrap(),
        ProfileUnlockResult::Unlocked { .. }
    ));
    let msgs = mgr.read_decrypted_messages("dm:bob", &chan).await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].body, "Hello before password rotation");

    // 2. Create a hidden profile -> must NOT appear in `list_visible_profiles()`.
    let hidden_acc = mgr
        .create_account("Ghost", "ghost-secret", true, SeedWordCount::Words12, "MacBook", 1002)
        .await
        .unwrap();
    let visible = mgr.list_visible_profiles().await.unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].profile_id, main_acc.profile_id);

    // Unlock hidden profile without knowing its profile_id (pass `None` + password).
    mgr.lock_profile();
    match mgr.unlock_profile(None, "ghost-secret").await.unwrap() {
        ProfileUnlockResult::Unlocked {
            profile_id,
            display_name,
            ..
        } => {
            assert_eq!(profile_id, hidden_acc.profile_id);
            assert_eq!(display_name, "Ghost");
        }
        other => panic!("expected hidden profile Unlocked, got {other:?}"),
    }
}

#[tokio::test]
async fn four_tier_privacy_storage_forward_encrypted_outbox_and_selective_duress_wipe() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("daemon.db");
    let storage = DaemonStorage::open(&db_path).await.unwrap();
    let mut mgr = ProfileManager::new(storage, KdfParams::fast_for_tests());

    let alice = mgr
        .create_account("Alice", "alice-pass", false, SeedWordCount::Words12, "Laptop", 1000)
        .await
        .unwrap();
    mgr.configure_secret_layer("metro-pin").await.unwrap();

    let (bob_seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let bob_id = bob_seed.derive_identity_keypair().unwrap().rune_id();
    let bob_dev = DeviceKeyPair::generate();
    let chan = ChannelId::new();

    // Privacy invariant: cannot send Common inside a Shadow chat!
    assert!(mgr
        .record_local_message(
            "dm:bob",
            chan,
            MessageId::new(),
            PrivacyLevel::Shadow,
            PrivacyLevel::Common,
            alice.rune_id,
            "forbidden downgrade",
            None,
            1001,
        )
        .await
        .is_err());

    // Store Common, Shadow, Secret, and SuperSecret messages.
    mgr.record_local_message(
        "dm:bob",
        chan,
        MessageId::new(),
        PrivacyLevel::Common,
        PrivacyLevel::Common,
        alice.rune_id,
        "PLAIN_COMMON_TEXT",
        None,
        1002,
    )
    .await
    .unwrap();
    mgr.record_local_message(
        "dm:bob",
        chan,
        MessageId::new(),
        PrivacyLevel::Common,
        PrivacyLevel::Shadow,
        alice.rune_id,
        "PLAIN_SHADOW_TEXT",
        None,
        1003,
    )
    .await
    .unwrap();
    mgr.record_local_message(
        "dm:bob",
        chan,
        MessageId::new(),
        PrivacyLevel::Common,
        PrivacyLevel::Secret,
        alice.rune_id,
        "PLAIN_SECRET_TEXT",
        None,
        1004,
    )
    .await
    .unwrap();
    mgr.record_local_message(
        "dm:bob",
        chan,
        MessageId::new(),
        PrivacyLevel::Common,
        PrivacyLevel::SuperSecret,
        alice.rune_id,
        "PLAIN_SUPER_SECRET_RAM_ONLY",
        Some(bob_id),
        1005,
    )
    .await
    .unwrap();

    // SuperSecret MUST NEVER be queued in Outbox!
    assert!(matches!(
        mgr.enqueue_offline_message(
            MessageId::new(),
            "dm:bob",
            PrivacyLevel::Common,
            PrivacyLevel::SuperSecret,
            Some((bob_id, bob_dev.x25519_public())),
            b"nope",
            None,
            1006,
        )
        .await,
        Err(DaemonError::SuperSecretNotPersistable)
    ));

    // Enqueue a Forward-Encrypted `Secret` offline message to Bob!
    let secret_out_id = MessageId::new();
    mgr.enqueue_offline_message(
        secret_out_id,
        "dm:bob",
        PrivacyLevel::Common,
        PrivacyLevel::Secret,
        Some((bob_id, bob_dev.x25519_public())),
        b"OFFLINE_SECRET_FOR_BOB",
        None,
        1007,
    )
    .await
    .unwrap();

    // Verify Forward-Encrypted Outbox: ONLY Bob can open wire_payload; Alice's local copy requires SecretLayerKey!
    let outbox_items = mgr.storage().list_outbox(alice.profile_id).await.unwrap();
    assert_eq!(outbox_items.len(), 1);
    let sealed: SealedPeerPacket = postcard::from_bytes(&outbox_items[0].wire_payload).unwrap();
    assert_eq!(
        open_from_peer(&bob_dev, &sealed, b"rune:v1:daemon:sealed-p2p-dm").unwrap(),
        b"OFFLINE_SECRET_FOR_BOB"
    );
    assert!(
        open_from_peer(&mgr.active_session().unwrap().device, &sealed, b"rune:v1:daemon:sealed-p2p-dm")
            .is_err()
    );
    assert_eq!(
        mgr.decrypt_secret_outbox_local_copy(&outbox_items[0]).unwrap(),
        b"OFFLINE_SECRET_FOR_BOB"
    );

    // Locking SecretLayerKey blocks reading Secret messages & Secret outbox copy even while main profile is unlocked!
    mgr.lock_secret_layer();
    assert!(matches!(
        mgr.read_decrypted_secret_messages("dm:bob", &chan).await,
        Err(DaemonError::SecretLayerLocked)
    ));
    assert!(matches!(
        mgr.decrypt_secret_outbox_local_copy(&outbox_items[0]),
        Err(DaemonError::SecretLayerLocked)
    ));
    // Unlocking SecretLayerKey restores access.
    mgr.unlock_secret_layer("metro-pin").await.unwrap();
    assert_eq!(
        mgr.read_decrypted_secret_messages("dm:bob", &chan).await.unwrap()[0].body,
        "PLAIN_SECRET_TEXT"
    );

    // Check raw SQLite file on disk: ZERO plaintext strings (Common, Shadow, Secret, SuperSecret)!
    let raw_db = std::fs::read(&db_path).unwrap();
    for forbidden in [
        b"PLAIN_COMMON_TEXT".as_slice(),
        b"PLAIN_SHADOW_TEXT".as_slice(),
        b"PLAIN_SECRET_TEXT".as_slice(),
        b"PLAIN_SUPER_SECRET_RAM_ONLY".as_slice(),
        b"OFFLINE_SECRET_FOR_BOB".as_slice(),
    ] {
        assert!(
            !raw_db.windows(forbidden.len()).any(|w| w == forbidden),
            "plaintext leaked to raw SQLite bytes!"
        );
    }

    // SuperSecret burns cleanly from RAM.
    assert_eq!(
        mgr.active_session().unwrap().super_secret_sessions[&bob_id].len(),
        1
    );
    mgr.burn_super_secret_session(&bob_id);
    assert!(!mgr.active_session().unwrap().super_secret_sessions.contains_key(&bob_id));

    // Configure Duress password to wipe Shadow + Secret ONLY (keeping Common intact)!
    mgr.update_wipe_policy(WipePolicy {
        max_wrong_attempts: Some(5),
        on_max_attempts: WipeTarget::default(),
        on_duress_password: WipeTarget {
            common_local: false,
            common_nodes: false,
            shadow_local: true,
            secret_local: true,
            revoke_device: false,
        },
    })
    .await
    .unwrap();
    mgr.set_duress_password("alice-pass", "panic-000")
        .await
        .unwrap();
    mgr.lock_profile();

    // Entering duress password silently wipes Shadow + Secret + Secret Outbox!
    match mgr.unlock_profile(Some(alice.profile_id), "panic-000").await.unwrap() {
        ProfileUnlockResult::DuressWiped { target, .. } => {
            assert!(target.shadow_local);
            assert!(target.secret_local);
            assert!(!target.common_local);
        }
        other => panic!("expected DuressWiped, got {other:?}"),
    }

    // Re-unlock with real password: Common survived, Shadow & Secret & Secret Outbox are GONE!
    assert!(matches!(
        mgr.unlock_profile(Some(alice.profile_id), "alice-pass").await.unwrap(),
        ProfileUnlockResult::Unlocked { .. }
    ));
    let remaining_msgs = mgr.read_decrypted_messages("dm:bob", &chan).await.unwrap();
    assert_eq!(remaining_msgs.len(), 1);
    assert_eq!(remaining_msgs[0].privacy_level, PrivacyLevel::Common);
    assert!(mgr.storage().list_outbox(alice.profile_id).await.unwrap().is_empty());
    assert!(mgr.unlock_secret_layer("metro-pin").await.is_err());
}

#[tokio::test]
async fn offline_device_self_wipe_on_verified_account_tombstone_and_backup_restore() {
    let tmp = TempDir::new().unwrap();
    let storage = DaemonStorage::open(&tmp.path().join("dev_b.db")).await.unwrap();
    let mut dev_b = ProfileManager::new(storage, KdfParams::fast_for_tests());

    // Device B creates Alice's account, exports a `.rune-profile` backup, then locks (goes offline).
    let created = dev_b
        .create_account("Alice", "dev-b-pass", false, SeedWordCount::Words12, "Offline Laptop", 1000)
        .await
        .unwrap();
    let graph = dev_b.active_session().unwrap().social_graph.clone();
    let backup = export_profile_backup(&graph, Some(&created.mnemonic), "bk-pass", KdfParams::fast_for_tests()).unwrap();

    // Create a pre-migration backup snapshot too.
    let snap = tmp.path().join("pre-migration.db");
    dev_b.storage().create_backup_snapshot(&snap).await.unwrap();
    assert!(snap.is_file());

    dev_b.lock_profile();

    // 1. Malicious node sends a FORGED AccountTombstone signed by an attacker -> REJECTED!
    let (attacker_seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let attacker = attacker_seed.derive_identity_keypair().unwrap();
    let mut forged = sign_account_tombstone(&attacker, 2000).unwrap();
    forged.identity_pubkey = created.rune_id;
    assert!(dev_b.apply_incoming_account_tombstone(&forged).await.is_err());
    assert_eq!(dev_b.list_visible_profiles().await.unwrap().len(), 1);

    // 2. Real owner deletes account on Device A -> generates genuine AccountTombstone -> Device B wakes up!
    let alice_master = MasterSeed::from_mnemonic(&created.mnemonic)
        .unwrap()
        .derive_identity_keypair()
        .unwrap();
    let real_tombstone = sign_account_tombstone(&alice_master, 2001).unwrap();

    // Even while Device B's profile is LOCKED, applying the verified AccountTombstone immediately purges it!
    assert!(dev_b.apply_incoming_account_tombstone(&real_tombstone).await.unwrap());
    assert!(dev_b.list_visible_profiles().await.unwrap().is_empty());

    // Attempting to re-import the deleted account from backup/seed on Device B is blocked!
    assert!(matches!(
        dev_b
            .import_backup_file(&backup, "bk-pass", "new-pass", false, "Retry", 2002)
            .await,
        Err(DaemonError::AccountTombstoned)
    ));
}
