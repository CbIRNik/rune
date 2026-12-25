use std::collections::{BTreeMap, BTreeSet};

use rune_core::{
    CoreError,
    blob::{ExternalContentMeta, decrypt_blob, prepare_content_payload},
    group::{
        NewGroupParams, create_genesis_group_config, sign_group_config_update,
        verify_genesis_group_config, verify_group_config_transition,
    },
    guild::{
        NewGuildParams, ROLE_ID_ADMIN, ROLE_ID_MEMBER, ROLE_ID_MODERATOR,
        create_genesis_guild_config, decrypt_private_guild_meta, encrypt_private_guild_meta,
        sign_envelope_delete, sign_guild_config_update, sign_invite_ticket, sign_knock_request,
        verify_envelope_delete, verify_genesis_guild_config, verify_guild_config_transition,
        verify_invite_ticket, verify_knock_request,
    },
    identity::{
        decrypt_vault_blob, encrypt_vault_blob, export_profile_backup, import_profile_backup,
        sign_account_tombstone, sign_device_certificate, sign_device_revocation,
        sign_node_access_ticket, sign_user_profile_card, verify_account_tombstone,
        verify_device_certificate, verify_device_revocation, verify_node_access_ticket,
        verify_user_profile_card,
    },
    keys::{DeviceKeyPair, MasterSeed, SeedWordCount},
    lock::{
        DeviceLockRecord, KdfParams, SecretLayerConfig, SuperSecretSessionBuffer, UnlockOutcome,
    },
    mls::{MlsClient, ProcessedMlsEvent},
    outbox::{
        decrypt_secret_local_copy, encrypt_secret_local_copy, open_from_peer, seal_for_peer,
    },
    voice::{VoiceRoomTracker, VoiceStateOutcome, sign_voice_state, verify_voice_state},
};
use rune_proto::{
    BlobLocation, ChannelDef, ChannelId, ChannelKind, ChatPayload, ContentPayload,
    DEFAULT_INLINE_THRESHOLD_BYTES, FriendRecord, GroupPermissions, HistoryVisibility, JoinPolicy,
    MessageId, NodeEndpoint, NodeId, PrivacyLevel, PrivateGuildMeta, PublicKeyBytes,
    RolePermissions, SocialGraph, VaultConfig, VaultSyncMode, WipePolicy, WipeTarget,
};

fn test_node_endpoint(seed: u8) -> NodeEndpoint {
    NodeEndpoint {
        node_id: NodeId(PublicKeyBytes([seed; 32])),
        relay_url: Some(format!("https://relay-{seed}.rune.test")),
        api_url: Some(format!("https://node-{seed}.rune.test")),
        direct_addrs: vec![],
    }
}

#[test]
fn master_seed_generation_and_deterministic_derivation() {
    for count in [SeedWordCount::Words12, SeedWordCount::Words24] {
        let (seed, phrase) = MasterSeed::generate(count).unwrap();
        assert_eq!(phrase.split_whitespace().count(), count.word_count());

        let restored = MasterSeed::from_mnemonic(&phrase).unwrap();
        let id1 = seed.derive_identity_keypair().unwrap();
        let id2 = restored.derive_identity_keypair().unwrap();
        assert_eq!(id1.rune_id(), id2.rune_id());

        let vk1 = seed.derive_vault_key().unwrap();
        let vk2 = restored.derive_vault_key().unwrap();
        assert_eq!(vk1.as_bytes(), vk2.as_bytes());

        assert!(format!("{seed:?}").contains("REDACTED"));
        assert!(format!("{vk1:?}").contains("REDACTED"));
    }

    assert!(matches!(
        MasterSeed::from_mnemonic("not a valid bip39 mnemonic phrase"),
        Err(CoreError::InvalidMnemonic(_))
    ));
}

#[test]
fn local_device_lock_instant_password_rotation_duress_and_wipe() {
    let kdf = KdfParams::fast_for_tests();
    let policy = WipePolicy {
        max_wrong_attempts: Some(3),
        on_max_attempts: WipeTarget {
            common_local: false,
            common_nodes: false,
            shadow_local: true,
            secret_local: true,
            revoke_device: false,
        },
        on_duress_password: WipeTarget {
            common_local: true,
            common_nodes: true,
            shadow_local: true,
            secret_local: true,
            revoke_device: true,
        },
    };

    let (mut lock, dek) = DeviceLockRecord::create("initial-pass", kdf, policy).unwrap();
    let (nonce, ct) = dek.encrypt(b"sensitive local sqlite key", b"aad").unwrap();

    // Instant password change rotates ONLY the wrapped DEK without re-encrypting DB.
    lock.change_password("initial-pass", "rotated-pass").unwrap();

    // Old password no longer unlocks.
    assert!(matches!(
        lock.unlock("initial-pass").unwrap(),
        UnlockOutcome::InvalidPassword {
            failed_attempts: 1,
            remaining: Some(2)
        }
    ));

    // New password returns the exact same DEK!
    match lock.unlock("rotated-pass").unwrap() {
        UnlockOutcome::Unlocked(unlocked_dek) => {
            let plain = unlocked_dek.decrypt(&nonce, &ct, b"aad").unwrap();
            assert_eq!(plain, b"sensitive local sqlite key");
            assert_eq!(lock.failed_attempts, 0);
        }
        other => panic!("expected Unlocked, got {other:?}"),
    }

    // Duress password cannot match primary.
    assert!(matches!(
        lock.set_duress_password("rotated-pass", "rotated-pass"),
        Err(CoreError::DuressMatchesPrimary)
    ));
    lock.set_duress_password("rotated-pass", "panic-999").unwrap();

    // Duress triggers silent wipe without unlocking DEK.
    match lock.unlock("panic-999").unwrap() {
        UnlockOutcome::DuressTriggered(target) => {
            assert!(target.common_nodes);
            assert!(target.secret_local);
            assert!(target.revoke_device);
        }
        other => panic!("expected DuressTriggered, got {other:?}"),
    }

    // 3 wrong attempts trigger MaxAttemptsWipe.
    assert!(matches!(
        lock.unlock("wrong1").unwrap(),
        UnlockOutcome::InvalidPassword { remaining: Some(2), .. }
    ));
    assert!(matches!(
        lock.unlock("wrong2").unwrap(),
        UnlockOutcome::InvalidPassword { remaining: Some(1), .. }
    ));
    match lock.unlock("wrong3").unwrap() {
        UnlockOutcome::MaxAttemptsWipe(target) => {
            assert!(target.shadow_local);
            assert!(target.secret_local);
            assert!(!target.common_local);
        }
        other => panic!("expected MaxAttemptsWipe, got {other:?}"),
    }
}

#[test]
fn secret_layer_key_and_super_secret_ram_buffer() {
    let kdf = KdfParams::fast_for_tests();
    let (cfg, key) = SecretLayerConfig::create("metro-pin-42", kdf).unwrap();

    let (nonce, ct) = key.encrypt(b"top secret message", b"chat:bob").unwrap();
    assert!(cfg.unlock("wrong-pin").is_err());

    let unlocked = cfg.unlock("metro-pin-42").unwrap();
    assert_eq!(
        unlocked.decrypt(&nonce, &ct, b"chat:bob").unwrap(),
        b"top secret message"
    );

    let mut ram_buf = SuperSecretSessionBuffer::new();
    ram_buf.push(b"burn after reading".to_vec());
    assert_eq!(ram_buf.len(), 1);
    ram_buf.burn();
    assert!(ram_buf.is_empty());
}

#[test]
fn device_certs_revocation_account_tombstone_vault_and_backup() {
    let (seed, phrase) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let identity = seed.derive_identity_keypair().unwrap();
    let vault_key = seed.derive_vault_key().unwrap();
    let device = DeviceKeyPair::generate();

    // Device certificate ("Высечь руну устройства").
    let mut cert = sign_device_certificate(&identity, &device, "MacBook Pro", 1_700_000_000).unwrap();
    verify_device_certificate(&cert).unwrap();
    cert.label = "Tampered".into();
    assert!(matches!(
        verify_device_certificate(&cert),
        Err(CoreError::InvalidSignature)
    ));

    // Device revocation ("Разбить руну").
    let rev = sign_device_revocation(&identity, device.device_id(), 1_700_000_500).unwrap();
    verify_device_revocation(&rev).unwrap();

    // Global AccountTombstone: valid signature passes; forged signature from attacker fails.
    let tombstone = sign_account_tombstone(&identity, 1_700_001_000).unwrap();
    verify_account_tombstone(&tombstone).unwrap();

    let (attacker_seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let attacker = attacker_seed.derive_identity_keypair().unwrap();
    let mut forged = tombstone.clone();
    let bytes = forged.canonical_signing_bytes().unwrap();
    forged.signature = attacker.sign(&bytes);
    assert!(matches!(
        verify_account_tombstone(&forged),
        Err(CoreError::InvalidSignature)
    ));

    // Private node access ticket.
    let node_id = NodeId(PublicKeyBytes([0x55; 32]));
    let ticket = sign_node_access_ticket(
        &identity,
        node_id,
        Some(attacker.rune_id()),
        Some(1_700_010_000),
    )
    .unwrap();
    verify_node_access_ticket(
        &ticket,
        &node_id,
        &[identity.rune_id()],
        &attacker.rune_id(),
        1_700_005_000,
    )
    .unwrap();
    // Expired ticket rejected.
    assert!(verify_node_access_ticket(
        &ticket,
        &node_id,
        &[identity.rune_id()],
        &attacker.rune_id(),
        1_700_020_000,
    )
    .is_err());

    // Blind Vault blob round-trip (Auto + Manual sync config).
    let mut graph = SocialGraph::new("Ivan", 1_700_000_100);
    graph.vault_config = VaultConfig {
        mode: VaultSyncMode::AutoAndManual,
        manual_nodes: vec![test_node_endpoint(1)],
        auto_replica_count: 2,
    };
    graph.friends.insert(
        attacker.rune_id(),
        FriendRecord {
            rune_id: attacker.rune_id(),
            x25519_pubkey: None,
            display_name: "Bob".into(),
            petname: Some("Boby".into()),
            routing_hints: vec![test_node_endpoint(2)],
            chat_level: PrivacyLevel::Shadow,
            pinned: false,
            sort_order: 0,
            added_at: 1_700_000_200,
        },
    );

    let vault_blob = encrypt_vault_blob(&identity, &vault_key, &graph).unwrap();
    let decrypted_graph = decrypt_vault_blob(&vault_key, &vault_blob).unwrap();
    assert_eq!(decrypted_graph, graph);

    let wrong_vault_key = attacker_seed.derive_vault_key().unwrap();
    assert!(matches!(
        decrypt_vault_blob(&wrong_vault_key, &vault_blob),
        Err(CoreError::Decryption)
    ));

    // Portable `.rune-profile` backup export/import.
    let kdf = KdfParams::fast_for_tests();
    let backup = export_profile_backup(&graph, Some(&phrase), "backup-pass", kdf).unwrap();
    assert!(backup.includes_seed);
    let (restored_graph, restored_phrase) =
        import_profile_backup(&backup, "backup-pass", kdf).unwrap();
    assert_eq!(restored_graph, graph);
    assert_eq!(restored_phrase.as_deref(), Some(phrase.as_str()));
    assert!(import_profile_backup(&backup, "wrong-pass", kdf).is_err());
}

#[test]
fn guild_config_chain_rbac_anti_tamper_and_envelope_delete() {
    let (s_owner, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_mod, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_bob, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = s_owner.derive_identity_keypair().unwrap();
    let moderator = s_mod.derive_identity_keypair().unwrap();
    let bob = s_bob.derive_identity_keypair().unwrap();

    let (_guild_kp, v1) = create_genesis_guild_config(
        &owner,
        NewGuildParams {
            name: "Rune Guild".into(),
            description: "Private E2EE guild".into(),
            primary_node: test_node_endpoint(1),
            backup_nodes: vec![test_node_endpoint(2)],
            auto_failover: true,
            failover_timeout_secs: 180,
            join_policy: JoinPolicy::Private,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 25 * 1024 * 1024,
            now: 1_700_000_000,
        },
    )
    .unwrap();
    verify_genesis_guild_config(&v1).unwrap();

    // v2: Owner adds Moderator (MODERATOR), Bob (MEMBER), and a restricted #mod-chat channel.
    let mut v2_draft = v1.clone();
    v2_draft
        .member_roles
        .insert(moderator.rune_id(), BTreeSet::from([ROLE_ID_MODERATOR]));
    v2_draft
        .member_roles
        .insert(bob.rune_id(), BTreeSet::from([ROLE_ID_MEMBER]));
    let mod_channel_id = ChannelId::new();
    v2_draft.channels.insert(
        mod_channel_id,
        ChannelDef {
            id: mod_channel_id,
            name: "mod-chat".into(),
            kind: ChannelKind::Text,
            allowed_roles: Some(BTreeSet::from([ROLE_ID_MODERATOR, ROLE_ID_ADMIN])),
            max_audio_preset: None,
        },
    );
    let v2 = sign_guild_config_update(&v1, v2_draft, &owner).unwrap();
    verify_guild_config_transition(&v1, &v2).unwrap();

    // Channel access control.
    assert!(v2.can_access_channel(&owner.rune_id(), &mod_channel_id));
    assert!(v2.can_access_channel(&moderator.rune_id(), &mod_channel_id));
    assert!(!v2.can_access_channel(&bob.rune_id(), &mod_channel_id));

    // Bob (regular member) cannot forge a config escalating himself to Admin!
    let mut forged = v2.clone();
    forged.version = 3;
    forged.prev_hash = v2.config_hash().unwrap();
    forged.signed_by = bob.rune_id();
    forged
        .member_roles
        .insert(bob.rune_id(), BTreeSet::from([ROLE_ID_ADMIN]));
    let bytes = forged.canonical_signing_bytes().unwrap();
    forged.signature = bob.sign(&bytes);
    assert!(matches!(
        verify_guild_config_transition(&v2, &forged),
        Err(CoreError::PermissionDenied(_))
    ));

    // Envelope deletion verification: author OK, moderator (DELETE_ANY) OK, unrelated member DENIED.
    let msg_id = MessageId::new();
    let del_by_bob = sign_envelope_delete(&bob, v2.guild_id, msg_id, 1_700_000_100).unwrap();
    verify_envelope_delete(&del_by_bob, &bob.rune_id(), &v2).unwrap();

    let del_by_mod = sign_envelope_delete(&moderator, v2.guild_id, msg_id, 1_700_000_101).unwrap();
    verify_envelope_delete(&del_by_mod, &bob.rune_id(), &v2).unwrap();

    let del_owner_msg_by_bob =
        sign_envelope_delete(&bob, v2.guild_id, msg_id, 1_700_000_102).unwrap();
    assert!(matches!(
        verify_envelope_delete(&del_owner_msg_by_bob, &owner.rune_id(), &v2),
        Err(CoreError::PermissionDenied(_))
    ));

    // Invite ticket verification.
    let ticket = sign_invite_ticket(&moderator, &v2, Some(1_700_010_000), Some(5)).unwrap();
    verify_invite_ticket(&ticket, &v2, 1_700_000_500).unwrap();
    assert!(verify_invite_ticket(&ticket, &v2, 1_700_020_000).is_err());

    // v3: Owner promotes Moderator to Admin and bans Bob.
    let mut v3_draft = v2.clone();
    v3_draft
        .member_roles
        .insert(moderator.rune_id(), BTreeSet::from([ROLE_ID_ADMIN]));
    v3_draft.banned.insert(bob.rune_id());
    let v3 = sign_guild_config_update(&v2, v3_draft, &owner).unwrap();
    verify_guild_config_transition(&v2, &v3).unwrap();
    assert_eq!(v3.effective_permissions(&bob.rune_id()), RolePermissions::empty());

    // Admin cannot hijack owner_pubkey!
    let mut hijack_draft = v3.clone();
    hijack_draft.owner_pubkey = moderator.rune_id();
    assert!(matches!(
        sign_guild_config_update(&v3, hijack_draft, &moderator),
        Err(CoreError::PermissionDenied(_))
    ));

    // Encrypted private guild metadata round-trip.
    let meta_key = [0x99; 32];
    let meta = PrivateGuildMeta {
        name: "Secret Hideout".into(),
        description: "Hidden from node".into(),
        channel_names: BTreeMap::from([(mod_channel_id, "ops".into())]),
        role_names: BTreeMap::from([(ROLE_ID_ADMIN, "Elder".into())]),
    };
    let enc_meta = encrypt_private_guild_meta(&meta_key, &meta).unwrap();
    assert_eq!(decrypt_private_guild_meta(&meta_key, &enc_meta).unwrap(), meta);
}

#[test]
fn two_layer_content_inlining_blob_e2ee_and_size_thresholds() {
    let node_ep = test_node_endpoint(1);
    let device = DeviceKeyPair::generate();

    // Small text -> Inline (no blob).
    let (inline_payload, blob_opt) = prepare_content_payload(
        b"short chat message",
        DEFAULT_INLINE_THRESHOLD_BYTES,
        1024 * 1024,
        ExternalContentMeta {
            mime_type: "text/plain".into(),
            filename: None,
            blurhash: None,
            thumbnail: None,
            locations: vec![BlobLocation::StorageNode(node_ep.clone())],
        },
    )
    .unwrap();
    assert!(blob_opt.is_none());
    assert_eq!(inline_payload.as_inline_str(), Some("short chat message"));

    // Large file within node threshold -> ExternalRef + encrypted blob.
    let big_data = vec![0x7Au8; 64 * 1024];
    let (ext_payload, blob_opt) = prepare_content_payload(
        &big_data,
        DEFAULT_INLINE_THRESHOLD_BYTES,
        128 * 1024,
        ExternalContentMeta {
            mime_type: "image/png".into(),
            filename: Some("screenshot.png".into()),
            blurhash: Some("LKO2?U%2Tw=w]~RBVZRi};RPxuwH".into()),
            thumbnail: None,
            locations: vec![BlobLocation::StorageNode(node_ep.clone())],
        },
    )
    .unwrap();
    let blob = blob_opt.unwrap();
    let ContentPayload::ExternalRef(ext_ref) = ext_payload else {
        panic!("expected ExternalRef");
    };
    let decrypted = decrypt_blob(&ext_ref.blob_id, &ext_ref.file_key, &ext_ref.nonce, &blob.ciphertext).unwrap();
    assert_eq!(decrypted, big_data);

    // Tampered ciphertext rejected via BLAKE3 mismatch before decryption.
    let mut corrupted = blob.ciphertext.clone();
    corrupted[0] ^= 0xff;
    assert!(matches!(
        decrypt_blob(&ext_ref.blob_id, &ext_ref.file_key, &ext_ref.nonce, &corrupted),
        Err(CoreError::BlobHashMismatch)
    ));

    // File exceeding node limit is REJECTED for StorageNode...
    let huge_data = vec![0x33u8; 200 * 1024];
    assert!(matches!(
        prepare_content_payload(
            &huge_data,
            DEFAULT_INLINE_THRESHOLD_BYTES,
            100 * 1024,
            ExternalContentMeta {
                mime_type: "video/mp4".into(),
                filename: Some("clip.mp4".into()),
                blurhash: None,
                thumbnail: None,
                locations: vec![BlobLocation::StorageNode(node_ep)],
            },
        ),
        Err(CoreError::PayloadTooLarge { .. })
    ));

    // ...but SUCCEEDS when routed as direct P2P without node storage!
    let (p2p_payload, p2p_blob) = prepare_content_payload(
        &huge_data,
        DEFAULT_INLINE_THRESHOLD_BYTES,
        100 * 1024,
        ExternalContentMeta {
            mime_type: "video/mp4".into(),
            filename: Some("clip.mp4".into()),
            blurhash: None,
            thumbnail: None,
            locations: vec![BlobLocation::Peer(device.device_id())],
        },
    )
    .unwrap();
    assert!(matches!(p2p_payload, ContentPayload::ExternalRef(_)));
    assert!(p2p_blob.is_some());
}

#[test]
fn forward_encrypted_outbox_and_secret_local_copy() {
    let alice_dev = DeviceKeyPair::generate();
    let bob_dev = DeviceKeyPair::generate();
    let charlie_dev = DeviceKeyPair::generate();

    let packet = seal_for_peer(&bob_dev.x25519_public(), b"offline shadow msg", b"dm:v1").unwrap();

    // Only Bob can open the sealed outbox packet (not even Alice herself!).
    assert_eq!(
        open_from_peer(&bob_dev, &packet, b"dm:v1").unwrap(),
        b"offline shadow msg"
    );
    assert!(open_from_peer(&alice_dev, &packet, b"dm:v1").is_err());
    assert!(open_from_peer(&charlie_dev, &packet, b"dm:v1").is_err());

    // Local display copy for `Secret` requires the RAM-only SecretLayerKey.
    let (secret_cfg, secret_key) =
        SecretLayerConfig::create("secret-pass", KdfParams::fast_for_tests()).unwrap();
    let local_copy = encrypt_secret_local_copy(&secret_key, b"offline secret msg").unwrap();
    let unlocked = secret_cfg.unlock("secret-pass").unwrap();
    assert_eq!(
        decrypt_secret_local_copy(&unlocked, &local_copy).unwrap(),
        b"offline secret msg"
    );
}

#[test]
fn openmls_e2ee_group_welcome_external_commit_sframe_and_kick_pcs() {
    let (s_a, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_b, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_c, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice_id = s_a.derive_identity_keypair().unwrap().rune_id();
    let bob_id = s_b.derive_identity_keypair().unwrap().rune_id();
    let charlie_id = s_c.derive_identity_keypair().unwrap().rune_id();

    let alice_dev = DeviceKeyPair::generate().device_id();
    let bob_dev = DeviceKeyPair::generate().device_id();
    let charlie_dev = DeviceKeyPair::generate().device_id();

    let alice = MlsClient::new(alice_id, alice_dev).unwrap();
    let bob = MlsClient::new(bob_id, bob_dev).unwrap();
    let charlie = MlsClient::new(charlie_id, charlie_dev).unwrap();

    // 1. Alice creates a group and invites Bob via KeyPackage + Welcome.
    let mut alice_group = alice.create_group(b"rune-guild-001").unwrap();
    let bob_kp = bob.generate_key_package().unwrap();
    let bundle = alice.add_members(&mut alice_group, &[bob_kp]).unwrap();
    let mut bob_group = bob.join_from_welcome(&bundle.welcome_bytes).unwrap();

    // 2. Alice sends an encrypted message + edit; Bob decrypts and verifies identity.
    let chan = ChannelId::new();
    let msg_id = MessageId::new();
    let msg1 = ChatPayload::MessageNew {
        msg_id,
        channel_id: chan,
        privacy_level: PrivacyLevel::Common,
        reply_to: None,
        body: ContentPayload::inline_text("Привет из E2EE MLS!"),
        attachments: vec![],
        voice_meta: None,
        mentions: vec![],
        forwarded_from: None,
        link_preview: None,
        expires_at: None,
        created_at: 1_700_000_000,
    };
    let ct1 = alice.encrypt_payload(&mut alice_group, &msg1).unwrap();
    match bob.process_incoming(&mut bob_group, &ct1).unwrap() {
        ProcessedMlsEvent::Application { sender, payload } => {
            assert_eq!(sender.rune_id, alice_id);
            assert_eq!(sender.device_id, alice_dev);
            assert_eq!(*payload, msg1);
        }
        other => panic!("expected Application, got {other:?}"),
    }

    let edit1 = ChatPayload::MessageEdit {
        target_msg_id: msg_id,
        channel_id: chan,
        new_body: ContentPayload::inline_text("Привет из E2EE MLS (edited)!"),
        edited_at: 1_700_000_010,
    };
    let ct_edit = alice.encrypt_payload(&mut alice_group, &edit1).unwrap();
    match bob.process_incoming(&mut bob_group, &ct_edit).unwrap() {
        ProcessedMlsEvent::Application { payload, .. } => assert_eq!(*payload, edit1),
        other => panic!("expected Application edit, got {other:?}"),
    }

    // 3. Charlie joins the Public guild via RFC 9420 External Commit!
    let group_info = alice.export_group_info(&alice_group).unwrap();
    let (mut charlie_group, ext_commit) = charlie.join_by_external_commit(&group_info).unwrap();

    assert!(matches!(
        alice.process_incoming(&mut alice_group, &ext_commit).unwrap(),
        ProcessedMlsEvent::CommitMerged { .. }
    ));
    assert!(matches!(
        bob.process_incoming(&mut bob_group, &ext_commit).unwrap(),
        ProcessedMlsEvent::CommitMerged { .. }
    ));

    // All three derive the exact same SFrame media key for this epoch.
    let sframe_a = alice.export_sframe_secret(&alice_group, b"voice-1", 32).unwrap();
    let sframe_b = bob.export_sframe_secret(&bob_group, b"voice-1", 32).unwrap();
    let sframe_c = charlie.export_sframe_secret(&charlie_group, b"voice-1", 32).unwrap();
    assert_eq!(sframe_a, sframe_b);
    assert_eq!(sframe_b, sframe_c);

    // Charlie sends a message to Alice and Bob.
    let msg_c = ChatPayload::MessageNew {
        msg_id: MessageId::new(),
        channel_id: chan,
        privacy_level: PrivacyLevel::Common,
        reply_to: None,
        body: ContentPayload::inline_text("Joined via External Commit!"),
        attachments: vec![],
        voice_meta: None,
        mentions: vec![],
        forwarded_from: None,
        link_preview: None,
        expires_at: None,
        created_at: 1_700_000_020,
    };
    let ct_c = charlie.encrypt_payload(&mut charlie_group, &msg_c).unwrap();
    assert!(matches!(
        alice.process_incoming(&mut alice_group, &ct_c).unwrap(),
        ProcessedMlsEvent::Application { sender, payload } if sender.rune_id == charlie_id && *payload == msg_c
    ));
    assert!(matches!(
        bob.process_incoming(&mut bob_group, &ct_c).unwrap(),
        ProcessedMlsEvent::Application { sender, payload } if sender.rune_id == charlie_id && *payload == msg_c
    ));

    // 4. Alice bans/removes Charlie -> Post-Compromise Security rotates keys!
    let remove_commit = alice
        .remove_member_by_rune_id(&mut alice_group, &charlie_id)
        .unwrap();
    assert!(matches!(
        bob.process_incoming(&mut bob_group, &remove_commit).unwrap(),
        ProcessedMlsEvent::CommitMerged { .. }
    ));

    let post_kick_msg = ChatPayload::MessageNew {
        msg_id: MessageId::new(),
        channel_id: chan,
        privacy_level: PrivacyLevel::Common,
        reply_to: None,
        body: ContentPayload::inline_text("Charlie must not read this"),
        attachments: vec![],
        voice_meta: None,
        mentions: vec![],
        forwarded_from: None,
        link_preview: None,
        expires_at: None,
        created_at: 1_700_000_030,
    };
    let ct_post_kick = alice
        .encrypt_payload(&mut alice_group, &post_kick_msg)
        .unwrap();

    // Bob decrypts the post-kick message...
    assert!(matches!(
        bob.process_incoming(&mut bob_group, &ct_post_kick).unwrap(),
        ProcessedMlsEvent::Application { payload, .. } if *payload == post_kick_msg
    ));
    // ...while Charlie CANNOT decrypt it!
    assert!(charlie.process_incoming(&mut charlie_group, &ct_post_kick).is_err());

    // And the SFrame voice key has rotated away from Charlie's epoch!
    let sframe_a_new = alice.export_sframe_secret(&alice_group, b"voice-1", 32).unwrap();
    let sframe_b_new = bob.export_sframe_secret(&bob_group, b"voice-1", 32).unwrap();
    assert_eq!(sframe_a_new, sframe_b_new);
    assert_ne!(sframe_a_new, sframe_c);
}

#[test]
fn group_config_rbac_profile_card_knock_and_single_device_voice_transfer() {
    let (s_owner, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_bob, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_charlie, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = s_owner.derive_identity_keypair().unwrap();
    let bob = s_bob.derive_identity_keypair().unwrap();
    let charlie = s_charlie.derive_identity_keypair().unwrap();

    // 1. GroupConfig: Owner creates Secret group with Bob (EDIT_META | DOWNGRADE_PRIVACY).
    let (_gkp, g1) = create_genesis_group_config(
        &owner,
        NewGroupParams {
            name: "Squad".into(),
            avatar_ref: None,
            chat_level: PrivacyLevel::Secret,
            primary_node: None,
            initial_members: BTreeMap::from([(
                bob.rune_id(),
                GroupPermissions::EDIT_META | GroupPermissions::DOWNGRADE_PRIVACY,
            )]),
            now: 1_700_000_000,
        },
    )
    .unwrap();
    verify_genesis_group_config(&g1).unwrap();

    // Bob (has EDIT_META + DOWNGRADE_PRIVACY) can rename & lower Secret -> Shadow unilaterally!
    let mut g2_draft = g1.clone();
    g2_draft.name = "Squad Renamed".into();
    g2_draft.chat_level = PrivacyLevel::Shadow;
    let g2 = sign_group_config_update(&g1, g2_draft, &bob).unwrap();
    verify_group_config_transition(&g1, &g2).unwrap();

    // Even OWNER cannot raise Shadow back up to Secret!
    let mut raise_draft = g2.clone();
    raise_draft.chat_level = PrivacyLevel::Secret;
    assert!(sign_group_config_update(&g2, raise_draft, &owner).is_err());

    // Bob lacks INVITE -> cannot add Charlie!
    let mut unauth_invite = g2.clone();
    unauth_invite
        .members
        .insert(charlie.rune_id(), GroupPermissions::empty());
    assert!(matches!(
        sign_group_config_update(&g2, unauth_invite, &bob),
        Err(CoreError::PermissionDenied(_))
    ));

    // Owner grants Bob INVITE -> Bob can add Charlie with empty perms, NOT with KICK perms!
    let mut g3_draft = g2.clone();
    g3_draft.members.insert(
        bob.rune_id(),
        GroupPermissions::EDIT_META | GroupPermissions::INVITE,
    );
    let g3 = sign_group_config_update(&g2, g3_draft, &owner).unwrap();

    let mut escalated_add = g3.clone();
    escalated_add
        .members
        .insert(charlie.rune_id(), GroupPermissions::KICK);
    assert!(matches!(
        sign_group_config_update(&g3, escalated_add, &bob),
        Err(CoreError::PermissionDenied(_))
    ));

    let mut clean_add = g3.clone();
    clean_add
        .members
        .insert(charlie.rune_id(), GroupPermissions::empty());
    let g4 = sign_group_config_update(&g3, clean_add, &bob).unwrap();
    verify_group_config_transition(&g3, &g4).unwrap();

    // Charlie can ALWAYS leave voluntarily (self-leave), but cannot kick Owner!
    let mut kick_owner = g4.clone();
    kick_owner.members.remove(&owner.rune_id());
    assert!(sign_group_config_update(&g4, kick_owner, &charlie).is_err());

    let mut self_leave = g4.clone();
    self_leave.members.remove(&charlie.rune_id());
    let g5 = sign_group_config_update(&g4, self_leave, &charlie).unwrap();
    verify_group_config_transition(&g4, &g5).unwrap();
    assert!(!g5.is_member(&charlie.rune_id()));

    // 2. UserProfileCard verification + cross-identity cert rejection.
    let dev1 = DeviceKeyPair::generate();
    let dev2 = DeviceKeyPair::generate();
    let cert1 = sign_device_certificate(&owner, &dev1, "MacBook", 1_700_000_000).unwrap();
    let cert2 = sign_device_certificate(&owner, &dev2, "Phone", 1_700_000_005).unwrap();
    let card = sign_user_profile_card(
        &owner,
        1,
        "Ivan",
        "Rust & E2EE",
        None,
        vec![cert1.clone(), cert2.clone()],
        vec![],
        1_700_000_010,
    )
    .unwrap();
    verify_user_profile_card(&card).unwrap();

    // Tampered bio fails signature check.
    let mut bad_card = card.clone();
    bad_card.bio = "Tampered".into();
    assert!(verify_user_profile_card(&bad_card).is_err());

    // 3. KnockRequest verification.
    let (_guild_kp, guild_v1) = create_genesis_guild_config(
        &owner,
        NewGuildParams {
            name: "Private Club".into(),
            description: "Knock to enter".into(),
            primary_node: test_node_endpoint(1),
            backup_nodes: vec![],
            auto_failover: false,
            failover_timeout_secs: 0,
            join_policy: JoinPolicy::Knock,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 1024 * 1024,
            now: 1_700_000_000,
        },
    )
    .unwrap();
    let knock = sign_knock_request(&bob, guild_v1.guild_id, "Hey let me in!", 1_700_000_100).unwrap();
    verify_knock_request(&knock).unwrap();

    // 4. VoiceRoomTracker: single active device per RuneId + seamless Transfer!
    let mut tracker = VoiceRoomTracker::new();
    let vs1 = sign_voice_state(
        &dev1,
        cert1,
        "voice:general",
        1,
        true,
        false,
        false,
        false,
        1_700_000_200,
    )
    .unwrap();
    verify_voice_state(&vs1).unwrap();
    assert_eq!(tracker.apply(vs1.clone()).unwrap(), VoiceStateOutcome::Updated);
    assert_eq!(tracker.active_in_room("voice:general").len(), 1);
    assert_eq!(tracker.active_in_room("voice:general")[0].device_id, dev1.device_id());

    // Device 2 of the SAME user joins with session_seq = 2 -> transfers call cleanly from dev1!
    let vs2 = sign_voice_state(
        &dev2,
        cert2,
        "voice:general",
        2,
        true,
        false,
        false,
        true,
        1_700_000_210,
    )
    .unwrap();
    assert_eq!(
        tracker.apply(vs2).unwrap(),
        VoiceStateOutcome::TransferredFromOtherDevice
    );
    let active = tracker.active_in_room("voice:general");
    assert_eq!(active.len(), 1, "at most 1 active device per RuneId!");
    assert_eq!(active[0].device_id, dev2.device_id());

    // Stale replay of vs1 (seq 1 <= 2) is ignored!
    assert_eq!(tracker.apply(vs1).unwrap(), VoiceStateOutcome::StaleIgnored);

    // Forged VoiceState from Bob's device claiming Owner's cert is REJECTED!
    let bob_dev = DeviceKeyPair::generate();
    let forged_cert = sign_device_certificate(&owner, &dev1, "MacBook", 1_700_000_000).unwrap();
    let forged_vs = sign_voice_state(
        &bob_dev,
        forged_cert,
        "voice:general",
        99,
        true,
        false,
        false,
        false,
        1_700_000_220,
    )
    .unwrap();
    assert!(tracker.apply(forged_vs).is_err());
}
