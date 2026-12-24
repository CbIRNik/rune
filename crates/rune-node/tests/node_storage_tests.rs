use rune_core::{
    blob::encrypt_blob,
    guild::{NewGuildParams, create_genesis_guild_config},
    identity::{encrypt_vault_blob, sign_account_tombstone},
    keys::{DeviceKeyPair, MasterSeed, SeedWordCount},
};
use rune_node::{
    NodeError,
    cli::{InitMode, InitOptions, init_node},
    config::{ByteSize, NodeConfig, RelayMode, StorageMode},
    keys::NodeKeyPair,
    storage::NodeStorage,
};
use rune_proto::{
    BlobId, Envelope, EnvelopeKind, GuildId, Hash32, HistorySegmentMeta, HistoryVisibility,
    JoinPolicy, MessageId, NodeEndpoint, NodeId, PublicKeyBytes, RuneLink, SocialGraph,
};
use tempfile::TempDir;

#[tokio::test]
async fn cli_init_creates_valid_toml_strict_0600_key_and_decodable_node_link() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("node.toml");
    let data_dir = tmp.path().join("data");

    let (seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = seed.derive_identity_keypair().unwrap().rune_id();

    let res = init_node(InitOptions {
        config_path: cfg_path.clone(),
        data_dir: data_dir.clone(),
        mode: InitMode::Public,
        owner: Some(owner),
        max_disk: Some(ByteSize::parse_str("2GB").unwrap()),
        max_blob: Some(ByteSize::parse_str("10MB").unwrap()),
        api_url: Some("https://node.rune.test".into()),
        relay_url: Some("https://relay.rune.test".into()),
        force: false,
    })
    .await
    .unwrap();

    // Re-running without --force must fail safely.
    assert!(matches!(
        init_node(InitOptions {
            config_path: cfg_path.clone(),
            data_dir: data_dir.clone(),
            mode: InitMode::Public,
            owner: None,
            max_disk: None,
            max_blob: None,
            api_url: None,
            relay_url: None,
            force: false,
        })
        .await,
        Err(NodeError::Conflict(_))
    ));

    // Config round-trips cleanly.
    let loaded = NodeConfig::load_toml(&cfg_path).unwrap();
    assert_eq!(loaded.relay.mode, RelayMode::Public);
    assert_eq!(loaded.storage.mode, StorageMode::Public);
    assert_eq!(loaded.limits.max_disk_bytes.as_bytes(), 2 * 1024 * 1024 * 1024);
    assert_eq!(loaded.storage.max_stored_blob_bytes.as_bytes(), 10 * 1024 * 1024);
    assert!(loaded.is_owner(&owner));

    // Node link decodes back to matching NodeId and endpoints.
    let decoded = RuneLink::decode(&res.node_link).unwrap();
    match decoded {
        RuneLink::Node(n) => {
            assert_eq!(n.endpoint.node_id.0.to_hex(), res.node_id_hex);
            assert!(n.is_public);
            assert_eq!(n.endpoint.api_url.as_deref(), Some("https://node.rune.test"));
        }
        other => panic!("expected RuneLink::Node, got {other:?}"),
    }

    // Verify Unix 0600 permissions on node.key.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(loaded.key_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "node.key must have 0600 permissions");
    }

    // Verify SQLite durability pragmas (`WAL`, `synchronous = FULL (2)`, `foreign_keys = ON (1)`).
    let storage = NodeStorage::open(&loaded.db_path(), &loaded.blobs_dir())
        .await
        .unwrap();
    let (jm, sync, fk) = storage.verify_pragmas().await.unwrap();
    assert_eq!(jm, "wal");
    assert_eq!(sync, 2);
    assert_eq!(fk, 1);

    // Reloading key produces identical NodeId.
    let kp2 = NodeKeyPair::load(&loaded.key_path()).unwrap();
    assert_eq!(kp2.node_id().0.to_hex(), res.node_id_hex);
}

#[tokio::test]
async fn envelopes_hash_chain_survives_tombstone_and_concurrent_appends() {
    let tmp = TempDir::new().unwrap();
    let storage = NodeStorage::open(&tmp.path().join("node.db"), &tmp.path().join("blobs"))
        .await
        .unwrap();

    let (s_owner, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = s_owner.derive_identity_keypair().unwrap();
    let guild_id = GuildId(PublicKeyBytes([0x11; 32]));

    // Append envelope #1 and #2.
    let e1 = storage
        .append_envelope(Envelope {
            guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: owner.rune_id(),
            mls_epoch: 1,
            kind: EnvelopeKind::MlsApplication,
            ciphertext: b"ciphertext-1".to_vec(),
            created_at: 100,
        })
        .await
        .unwrap();
    assert_eq!(e1.seq, 1);
    assert_eq!(e1.prev_hash, Hash32::ZERO);
    let e1_orig_hash = e1.envelope_hash().unwrap();

    // Tombstone envelope #1 (physically wipes ciphertext!).
    assert!(
        storage
            .tombstone_envelope(&guild_id, &e1.msg_id, &owner.rune_id(), 105)
            .await
            .unwrap()
    );
    let wiped = storage
        .get_envelope_by_msg_id(&guild_id, &e1.msg_id)
        .await
        .unwrap()
        .unwrap();
    assert!(wiped.ciphertext.is_empty());
    assert_eq!(wiped.kind, EnvelopeKind::Tombstone);

    // Append envelope #2 AFTER #1 was tombstoned -> prev_hash MUST still equal e1's ORIGINAL hash!
    let e2 = storage
        .append_envelope(Envelope {
            guild_id,
            seq: 0,
            msg_id: MessageId::new(),
            prev_hash: Hash32::ZERO,
            sender_pubkey: owner.rune_id(),
            mls_epoch: 1,
            kind: EnvelopeKind::MlsApplication,
            ciphertext: b"ciphertext-2".to_vec(),
            created_at: 110,
        })
        .await
        .unwrap();
    assert_eq!(e2.seq, 2);
    assert_eq!(e2.prev_hash, e1_orig_hash);

    // Concurrent appends must serialize cleanly via BEGIN IMMEDIATE with unique monotonic seqs.
    let mut handles = Vec::new();
    for i in 0..8u8 {
        let st = storage.clone();
        let sender = owner.rune_id();
        handles.push(tokio::spawn(async move {
            st.append_envelope(Envelope {
                guild_id,
                seq: 0,
                msg_id: MessageId::new(),
                prev_hash: Hash32::ZERO,
                sender_pubkey: sender,
                mls_epoch: 1,
                kind: EnvelopeKind::MlsApplication,
                ciphertext: vec![i; 16],
                created_at: 200 + i64::from(i),
            })
            .await
            .unwrap()
        }));
    }
    let mut seqs = Vec::new();
    for h in handles {
        seqs.push(h.await.unwrap().seq);
    }
    seqs.sort();
    assert_eq!(seqs, vec![3, 4, 5, 6, 7, 8, 9, 10]);

    // Delta fetch after seq 5 returns 5 envelopes (6..=10); overflow `u64::MAX` returns empty safely.
    let delta = storage.fetch_envelopes(&guild_id, 5, 100).await.unwrap();
    assert_eq!(delta.len(), 5);
    assert_eq!(delta[0].seq, 6);
    assert!(
        storage
            .fetch_envelopes(&guild_id, u64::MAX, 100)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn blobs_enforce_limits_blake3_and_fifo_eviction_preserving_pinned_owner_blobs() {
    let tmp = TempDir::new().unwrap();
    let (s_owner, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let (s_user, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let owner = s_owner.derive_identity_keypair().unwrap().rune_id();
    let user = s_user.derive_identity_keypair().unwrap().rune_id();

    let mut cfg = NodeConfig::public_preset(tmp.path().to_path_buf(), Some(owner));
    cfg.limits.max_disk_bytes = ByteSize(1024 * 1024); // 1 MB global disk cap
    cfg.storage.max_stored_blob_bytes = ByteSize(400 * 1024); // 400 KB per-blob cap for public users
    cfg.storage.max_guild_blobs_mb = 1; // 1 MB guild cap
    cfg.storage.blob_ttl_days = 1;

    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();
    let guild_id = GuildId(PublicKeyBytes([0x22; 32]));

    // 1. Public user cannot upload > max_stored_blob_bytes (400 KB).
    let too_big = encrypt_blob(&vec![1u8; 450 * 1024]).unwrap();
    assert!(matches!(
        storage
            .store_blob(&cfg, &guild_id, &user, &too_big.blob_id, &too_big.ciphertext, 1000)
            .await,
        Err(NodeError::BlobTooLarge { .. })
    ));

    // 2. Tampered BLAKE3 hash is rejected before disk write.
    let valid_blob = encrypt_blob(b"hello encrypted world").unwrap();
    let wrong_id = BlobId(Hash32([0xee; 32]));
    assert!(matches!(
        storage
            .store_blob(&cfg, &guild_id, &user, &wrong_id, &valid_blob.ciphertext, 1000)
            .await,
        Err(NodeError::BlobHashMismatch)
    ));

    // 3. Owner uploads a pinned 500 KB blob (exempt from public per-blob cap & never evicted).
    let owner_blob = encrypt_blob(&vec![0xaa; 500 * 1024]).unwrap();
    storage
        .store_blob(&cfg, &guild_id, &owner, &owner_blob.blob_id, &owner_blob.ciphertext, 1000)
        .await
        .unwrap();

    // 4. User uploads two 250 KB blobs (500 + 250 + 250 = 1000 KB <= 1024 KB).
    let u1 = encrypt_blob(&vec![0x11; 250 * 1024]).unwrap();
    let u2 = encrypt_blob(&vec![0x22; 250 * 1024]).unwrap();
    storage
        .store_blob(&cfg, &guild_id, &user, &u1.blob_id, &u1.ciphertext, 1001)
        .await
        .unwrap();
    storage
        .store_blob(&cfg, &guild_id, &user, &u2.blob_id, &u2.ciphertext, 1002)
        .await
        .unwrap();

    // 5. User uploads a 3rd 250 KB blob -> FIFO evicts oldest unpinned `u1`, keeps `u2` and pinned `owner_blob`!
    let u3 = encrypt_blob(&vec![0x33; 250 * 1024]).unwrap();
    storage
        .store_blob(&cfg, &guild_id, &user, &u3.blob_id, &u3.ciphertext, 1003)
        .await
        .unwrap();

    assert!(!storage.blobs().exists(&u1.blob_id), "oldest unpinned blob u1 must be FIFO-evicted");
    assert!(storage.blobs().exists(&owner_blob.blob_id), "pinned owner blob must NOT be evicted");
    assert!(storage.blobs().exists(&u2.blob_id));
    assert!(storage.blobs().exists(&u3.blob_id));
    assert_eq!(storage.load_blob(&owner_blob.blob_id).await.unwrap(), owner_blob.ciphertext);

    // 6. On-disk corruption is detected by BLAKE3 verification on read...
    let u3_path = storage.blobs().blob_path(&u3.blob_id);
    let mut disk_bytes = std::fs::read(&u3_path).unwrap();
    disk_bytes[0] ^= 0xff;
    std::fs::write(&u3_path, &disk_bytes).unwrap();
    assert!(matches!(
        storage.load_blob(&u3.blob_id).await,
        Err(NodeError::BlobHashMismatch)
    ));

    // ...and idempotent re-upload self-heals the corrupted file WITHOUT evicting u2!
    storage
        .store_blob(&cfg, &guild_id, &user, &u3.blob_id, &u3.ciphertext, 1004)
        .await
        .unwrap();
    assert_eq!(storage.load_blob(&u3.blob_id).await.unwrap(), u3.ciphertext);
    assert!(storage.blobs().exists(&u2.blob_id), "idempotent re-upload must not evict u2");
}

#[tokio::test]
async fn vault_tombstone_mailbox_keypackages_and_vacuum_snapshot() {
    let tmp = TempDir::new().unwrap();
    let cfg = NodeConfig::public_preset(tmp.path().to_path_buf(), None);
    let storage = NodeStorage::open(&cfg.db_path(), &cfg.blobs_dir())
        .await
        .unwrap();

    let (seed, _) = MasterSeed::generate(SeedWordCount::Words12).unwrap();
    let alice = seed.derive_identity_keypair().unwrap();
    let vault_key = seed.derive_vault_key().unwrap();
    let alice_dev = DeviceKeyPair::generate();

    // Guild config + history segment + MLS GroupInfo + single-use KeyPackage.
    let (_gkp, gcfg) = create_genesis_guild_config(
        &alice,
        NewGuildParams {
            name: "Snapshot Guild".into(),
            description: "Test".into(),
            primary_node: NodeEndpoint {
                node_id: NodeId(PublicKeyBytes([1; 32])),
                relay_url: None,
                api_url: None,
                direct_addrs: vec![],
            },
            backup_nodes: vec![],
            join_policy: JoinPolicy::Public,
            history_visibility: HistoryVisibility::Strict,
            max_file_size_bytes: 1024 * 1024,
            now: 1000,
        },
    )
    .unwrap();
    storage.put_guild_config(&gcfg).await.unwrap();
    assert_eq!(
        storage.get_latest_guild_config(&gcfg.guild_id).await.unwrap().unwrap(),
        gcfg
    );

    storage
        .put_history_segment(&HistorySegmentMeta {
            guild_id: gcfg.guild_id,
            segment_idx: 0,
            seq_from: 1,
            seq_to: 100,
            segment_hash: Hash32::blake3(b"seg0"),
            locations: vec![],
        })
        .await
        .unwrap();
    assert_eq!(storage.list_history_segments(&gcfg.guild_id).await.unwrap().len(), 1);

    storage
        .put_mls_group_info(&gcfg.guild_id, 1, b"gi-epoch-1", 1000)
        .await
        .unwrap();
    assert_eq!(
        storage.get_mls_group_info(&gcfg.guild_id).await.unwrap(),
        Some((1, b"gi-epoch-1".to_vec()))
    );

    storage
        .add_key_package(&alice.rune_id(), alice_dev.device_id().0.as_bytes(), b"kp-1", 1000)
        .await
        .unwrap();
    assert_eq!(storage.claim_key_package(&alice.rune_id()).await.unwrap(), Some(b"kp-1".to_vec()));
    assert_eq!(storage.claim_key_package(&alice.rune_id()).await.unwrap(), None);

    // Vault monotonic version + downgrade rejection.
    let mut g = SocialGraph::new("Alice", 1000);
    g.version = 2;
    let v2 = encrypt_vault_blob(&alice, &vault_key, &g).unwrap();
    storage.put_vault(&cfg, &v2, 1000).await.unwrap();

    g.version = 1;
    let v1 = encrypt_vault_blob(&alice, &vault_key, &g).unwrap();
    assert!(matches!(
        storage.put_vault(&cfg, &v1, 1001).await,
        Err(NodeError::Conflict(_))
    ));

    // Mailbox message.
    storage
        .append_mailbox_message(&alice.rune_id(), &MessageId::new(), &alice.rune_id(), b"dm-ct", 1000)
        .await
        .unwrap();
    assert_eq!(
        storage.fetch_mailbox_messages(&alice.rune_id(), 0, 10).await.unwrap().len(),
        1
    );

    // Online consistent snapshot (`VACUUM INTO`) preserves all encrypted records!
    let snap_path = tmp.path().join("backups/snap-1.db");
    storage.create_snapshot(&snap_path).await.unwrap();
    let restored = NodeStorage::open(&snap_path, &tmp.path().join("blobs")).await.unwrap();
    assert!(restored.get_vault(&alice.rune_id()).await.unwrap().is_some());
    assert_eq!(restored.count_guilds().await.unwrap(), 1);

    // AccountTombstone atomically purges vault, mailbox, and blocks future uploads!
    let ts = sign_account_tombstone(&alice, 2000).unwrap();
    storage.record_account_tombstone(&ts).await.unwrap();
    assert!(storage.get_vault(&alice.rune_id()).await.unwrap().is_none());
    assert!(
        storage
            .fetch_mailbox_messages(&alice.rune_id(), 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(storage.get_account_tombstone(&alice.rune_id()).await.unwrap(), Some(ts));

    // Subsequent vault upload for tombstoned account MUST be rejected with AccountDeleted!
    g.version = 3;
    let v3 = encrypt_vault_blob(&alice, &vault_key, &g).unwrap();
    assert!(matches!(
        storage.put_vault(&cfg, &v3, 2001).await,
        Err(NodeError::AccountDeleted)
    ));
}
