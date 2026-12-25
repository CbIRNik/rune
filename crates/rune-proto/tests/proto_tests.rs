use rune_proto::{
    ChannelId, ClientCommand, DaemonEvent, DeviceRuneLink, FileKeyBytes, GuildId, GuildRuneLink,
    Hash32, IPC_PROTOCOL_VERSION, MessageId, NodeEndpoint, NodeId, NodeRuneLink, PrivacyLevel,
    ProtoError, PublicKeyBytes, RuneId, RuneLink, SignatureBytes, UserRuneLink,
    X25519PublicKeyBytes, validate_chat_level_transition, validate_forward_allowed,
    validate_message_level,
};

fn dummy_pubkey(seed: u8) -> PublicKeyBytes {
    PublicKeyBytes([seed; 32])
}

#[test]
fn fixed_byte_types_roundtrip_json_and_postcard() {
    let pk = dummy_pubkey(0xab);
    let sig = SignatureBytes([0xcd; 64]);
    let hash = Hash32::blake3(b"rune-test");
    let fk = FileKeyBytes([0x42; 32]);

    // Human-readable JSON serializes as clean lowercase hex strings.
    let pk_json = serde_json::to_string(&pk).unwrap();
    assert_eq!(pk_json, format!("\"{}\"", hex::encode([0xab; 32])));
    assert_eq!(serde_json::from_str::<PublicKeyBytes>(&pk_json).unwrap(), pk);

    let sig_json = serde_json::to_string(&sig).unwrap();
    assert_eq!(serde_json::from_str::<SignatureBytes>(&sig_json).unwrap(), sig);

    let hash_json = serde_json::to_string(&hash).unwrap();
    assert_eq!(serde_json::from_str::<Hash32>(&hash_json).unwrap(), hash);

    // Compact binary postcard round-trip.
    let sig_bin = postcard::to_allocvec(&sig).unwrap();
    assert_eq!(postcard::from_bytes::<SignatureBytes>(&sig_bin).unwrap(), sig);

    let fk_bin = postcard::to_allocvec(&fk).unwrap();
    assert_eq!(postcard::from_bytes::<FileKeyBytes>(&fk_bin).unwrap(), fk);

    // Debug output must never leak FileKeyBytes secret material.
    let fk_dbg = format!("{fk:?}");
    assert!(fk_dbg.contains("REDACTED"));
    assert!(!fk_dbg.contains("4242"));
}

#[test]
fn rune_id_short_display_is_deterministic() {
    let id = RuneId(dummy_pubkey(7));
    let formatted = id.short_display("ivan");
    assert!(formatted.starts_with("ivan#"));
    assert_eq!(formatted.len(), "ivan#".len() + 4);
    assert_eq!(formatted, id.short_display("ivan"));
}

#[test]
fn privacy_level_monotonic_invariant() {
    let levels = [
        PrivacyLevel::Common,
        PrivacyLevel::Shadow,
        PrivacyLevel::Secret,
        PrivacyLevel::SuperSecret,
    ];

    for chat in levels {
        for msg in levels {
            let res = validate_message_level(chat, msg);
            if msg >= chat {
                assert!(res.is_ok(), "expected {msg:?} allowed in {chat:?}");
            } else {
                assert_eq!(
                    res,
                    Err(ProtoError::PrivacyLevelViolation {
                        chat_level: chat,
                        msg_level: msg,
                    })
                );
            }
        }
    }

    assert!(PrivacyLevel::Common.allows_node_storage());
    assert!(!PrivacyLevel::Shadow.allows_node_storage());
    assert!(PrivacyLevel::Secret.allows_disk_storage());
    assert!(!PrivacyLevel::SuperSecret.allows_disk_storage());
    assert!(PrivacyLevel::SuperSecret.requires_online_peer());
    assert!(PrivacyLevel::Secret.requires_secret_password());
    assert!(!PrivacyLevel::SuperSecret.requires_secret_password());
    assert!(PrivacyLevel::Secret.uses_anti_spy_protection());
    assert!(PrivacyLevel::SuperSecret.uses_anti_spy_protection());

    // Chat privacy transition matrix: lowering persistent tiers (Secret -> Shadow -> Common) is
    // allowed; raising (Common -> Shadow/Secret, Shadow -> Secret) is forbidden; SuperSecret is immutable.
    for from in levels {
        for to in levels {
            let res = validate_chat_level_transition(from, to);
            let expected_ok = from == to
                || (from != PrivacyLevel::SuperSecret
                    && to != PrivacyLevel::SuperSecret
                    && to < from);
            if expected_ok {
                assert!(res.is_ok(), "expected transition {from:?} -> {to:?} allowed");
            } else {
                assert_eq!(
                    res,
                    Err(ProtoError::InvalidChatPrivacyTransition { from, to }),
                    "expected transition {from:?} -> {to:?} rejected"
                );
            }
        }
    }

    // Forwarding is strictly forbidden out of Secret and SuperSecret!
    assert!(validate_forward_allowed(PrivacyLevel::Common).is_ok());
    assert!(validate_forward_allowed(PrivacyLevel::Shadow).is_ok());
    assert_eq!(
        validate_forward_allowed(PrivacyLevel::Secret),
        Err(ProtoError::ForwardNotAllowed(PrivacyLevel::Secret))
    );
    assert_eq!(
        validate_forward_allowed(PrivacyLevel::SuperSecret),
        Err(ProtoError::ForwardNotAllowed(PrivacyLevel::SuperSecret))
    );
}

#[test]
fn rune_links_encode_decode_all_variants() {
    let node_ep = NodeEndpoint {
        node_id: NodeId(dummy_pubkey(1)),
        relay_url: Some("https://relay.rune.local".into()),
        api_url: Some("https://node.rune.local".into()),
        direct_addrs: vec!["203.0.113.10:3340".into()],
    };

    let links = vec![
        RuneLink::User(UserRuneLink {
            identity_pubkey: RuneId(dummy_pubkey(2)),
            x25519_pubkey: X25519PublicKeyBytes([3; 32]),
            display_name: Some("Alice".into()),
            routing_hints: vec![node_ep.clone()],
            friend_token: [9; 16],
            node_access_ticket: None,
        }),
        RuneLink::Guild(GuildRuneLink {
            guild_id: GuildId(dummy_pubkey(4)),
            guild_name_hint: Some("Rustaceans".into()),
            primary_node: node_ep.clone(),
            backup_nodes: vec![],
            relays: vec![node_ep.clone()],
            invite_ticket: None,
        }),
        RuneLink::Node(NodeRuneLink {
            endpoint: node_ep.clone(),
            is_public: true,
            access_ticket: None,
        }),
        RuneLink::Device(DeviceRuneLink {
            identity_pubkey: RuneId(dummy_pubkey(5)),
            handshake_pubkey: X25519PublicKeyBytes([6; 32]),
            pairing_secret: [7; 16],
            relays: vec![node_ep],
            expires_at: 1_800_000_000,
        }),
    ];

    for link in links {
        let encoded = link.encode().unwrap();
        assert!(encoded.starts_with(&format!("rune://{}/", link.kind_str())));
        let decoded = RuneLink::decode(&encoded).unwrap();
        assert_eq!(decoded, link);

        let web_url = link.to_web_join_url("https://my-node.example/").unwrap();
        assert!(web_url.starts_with(&format!("https://my-node.example/join/{}/", link.kind_str())));
    }

    assert!(matches!(
        RuneLink::decode("https://not-a-rune"),
        Err(ProtoError::InvalidLink(_))
    ));
    assert!(matches!(
        RuneLink::decode("rune://unknown/AQ"),
        Err(ProtoError::InvalidLink(_))
    ));
    // Version 99 (0x63 -> "Yw") should be rejected cleanly.
    assert!(matches!(
        RuneLink::decode("rune://user/Yw"),
        Err(ProtoError::UnsupportedLinkVersion(99))
    ));
}

#[test]
fn ipc_commands_and_events_serialize_for_web_ui() {
    let cmd = ClientCommand::SendDirectMessage {
        peer: RuneId(dummy_pubkey(0x11)),
        chat_id: None,
        privacy_level: PrivacyLevel::Secret,
        body: "hello".into(),
        reply_to: None,
        large_file_strategy: None,
        voice_meta: None,
        link_preview: None,
        ttl_secs: Some(60),
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"send_direct_message\""));
    let parsed: ClientCommand = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, cmd);

    let ev = DaemonEvent::MessageReceived {
        scope_id: "dm:1".into(),
        channel_id: ChannelId::new(),
        msg_id: MessageId::new(),
        sender: RuneId(dummy_pubkey(0x22)),
        privacy_level: PrivacyLevel::SuperSecret,
        body: "ephemeral".into(),
        created_at: 123456,
        expires_at: None,
        receipt_status: None,
    };
    let ev_json = serde_json::to_string(&ev).unwrap();
    assert!(ev_json.contains("\"type\":\"message_received\""));
    assert_eq!(serde_json::from_str::<DaemonEvent>(&ev_json).unwrap(), ev);
    assert_eq!(IPC_PROTOCOL_VERSION, 1);
}
