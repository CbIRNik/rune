use std::collections::{BTreeMap, BTreeSet};

use rand::{RngCore, rngs::OsRng};
use rune_proto::{
    ChannelDef, ChannelId, ChannelKind, EnvelopeDelete, GuildConfig, GuildId, Hash32,
    HistoryVisibility, InviteTicket, JoinPolicy, KnockRequest, MessageId, NodeEndpoint,
    PrivateGuildMeta, PublicListingMeta, RoleDef, RoleId, RolePermissions, RuneId, SignatureBytes,
};

use crate::{
    error::CoreError,
    keys::{GuildKeyPair, IdentityKeyPair, verify_ed25519},
    lock::{aead_decrypt, aead_encrypt},
};

pub const ROLE_ID_MEMBER: RoleId = RoleId(1);
pub const ROLE_ID_MODERATOR: RoleId = RoleId(2);
pub const ROLE_ID_ADMIN: RoleId = RoleId(3);

const AAD_GUILD_META: &[u8] = b"rune:v1:guild-private-meta";

/// Parameters for creating a brand new genesis `GuildConfig` (version 1).
pub struct NewGuildParams {
    pub name: String,
    pub description: String,
    pub primary_node: NodeEndpoint,
    pub backup_nodes: Vec<NodeEndpoint>,
    pub auto_failover: bool,
    pub failover_timeout_secs: u32,
    pub join_policy: JoinPolicy,
    pub history_visibility: HistoryVisibility,
    pub max_file_size_bytes: u64,
    pub now: i64,
}

/// Creates a new guild key pair and a signed genesis `GuildConfig` (version 1) with default roles and `#general`.
pub fn create_genesis_guild_config(
    owner: &IdentityKeyPair,
    params: NewGuildParams,
) -> Result<(GuildKeyPair, GuildConfig), CoreError> {
    let guild_kp = GuildKeyPair::generate();
    let guild_id = guild_kp.guild_id();
    let owner_id = owner.rune_id();

    let mut roles = BTreeMap::new();
    roles.insert(
        ROLE_ID_MEMBER,
        RoleDef {
            id: ROLE_ID_MEMBER,
            name: "Member".into(),
            permissions: RolePermissions::DEFAULT_MEMBER,
            color: None,
        },
    );
    roles.insert(
        ROLE_ID_MODERATOR,
        RoleDef {
            id: ROLE_ID_MODERATOR,
            name: "Moderator".into(),
            permissions: RolePermissions::MODERATOR,
            color: Some(0x3498db),
        },
    );
    roles.insert(
        ROLE_ID_ADMIN,
        RoleDef {
            id: ROLE_ID_ADMIN,
            name: "Admin".into(),
            permissions: RolePermissions::ADMIN,
            color: Some(0xe74c3c),
        },
    );

    let mut member_roles = BTreeMap::new();
    let mut owner_roles = BTreeSet::new();
    owner_roles.insert(ROLE_ID_ADMIN);
    member_roles.insert(owner_id, owner_roles);

    let mut channels = BTreeMap::new();
    let general_id = ChannelId::new();
    channels.insert(
        general_id,
        ChannelDef {
            id: general_id,
            name: "general".into(),
            kind: ChannelKind::Text,
            allowed_roles: None,
            max_audio_preset: None,
        },
    );

    let public_meta = if matches!(params.join_policy, JoinPolicy::Public | JoinPolicy::Knock) {
        Some(PublicListingMeta {
            name: params.name,
            description: params.description,
            tags: Vec::new(),
        })
    } else {
        None
    };

    let mut cfg = GuildConfig {
        guild_id,
        version: 1,
        prev_hash: Hash32::ZERO,
        owner_pubkey: owner_id,
        default_role_id: ROLE_ID_MEMBER,
        roles,
        member_roles,
        banned: BTreeSet::new(),
        channels,
        join_policy: params.join_policy,
        history_visibility: params.history_visibility,
        max_file_size_bytes: params.max_file_size_bytes,
        primary_node: params.primary_node,
        backup_nodes: params.backup_nodes,
        auto_failover: params.auto_failover,
        failover_timeout_secs: params.failover_timeout_secs,
        encrypted_meta: None,
        public_meta,
        updated_at: params.now,
        signed_by: owner_id,
        signature: SignatureBytes([0u8; 64]),
    };

    let signing_bytes = cfg.canonical_signing_bytes()?;
    // Genesis v1 is signed by the ephemeral `GuildKeyPair` whose public key IS `cfg.guild_id`,
    // cryptographically binding `guild_id` to `owner_pubkey` so nobody can forge a genesis for another `GuildId`.
    cfg.signature = guild_kp.sign(&signing_bytes);
    Ok((guild_kp, cfg))
}

/// Validates a genesis `GuildConfig` (version 1).
pub fn verify_genesis_guild_config(cfg: &GuildConfig) -> Result<(), CoreError> {
    if cfg.version != 1 {
        return Err(CoreError::GuildConfigInvalid(format!(
            "genesis version must be 1, got {}",
            cfg.version
        )));
    }
    if cfg.prev_hash != Hash32::ZERO {
        return Err(CoreError::GuildConfigInvalid(
            "genesis prev_hash must be zero".into(),
        ));
    }
    if cfg.signed_by != cfg.owner_pubkey {
        return Err(CoreError::GuildConfigInvalid(
            "genesis config must declare owner_pubkey as signed_by".into(),
        ));
    }
    if cfg.banned.contains(&cfg.owner_pubkey) {
        return Err(CoreError::GuildConfigInvalid(
            "genesis owner cannot be banned".into(),
        ));
    }
    let signing_bytes = cfg.canonical_signing_bytes()?;
    verify_ed25519(&cfg.guild_id.0, &signing_bytes, &cfg.signature)
}

/// Verifies a complete `GuildConfig` hash-chain starting from genesis version 1 through `chain.last()`.
pub fn verify_guild_config_chain(chain: &[GuildConfig]) -> Result<&GuildConfig, CoreError> {
    let first = chain.first().ok_or_else(|| {
        CoreError::GuildConfigInvalid("empty GuildConfig chain".into())
    })?;
    verify_genesis_guild_config(first)?;
    let mut prev = first;
    for next in &chain[1..] {
        verify_guild_config_transition(prev, next)?;
        prev = next;
    }
    Ok(prev)
}

/// Signs the next version of a `GuildConfig`, automatically bumping `version` and chaining `prev_hash`.
pub fn sign_guild_config_update(
    prev: &GuildConfig,
    mut next: GuildConfig,
    signer: &IdentityKeyPair,
) -> Result<GuildConfig, CoreError> {
    let signer_id = signer.rune_id();
    if !prev.has_permission(&signer_id, RolePermissions::MANAGE_CONFIG) {
        return Err(CoreError::PermissionDenied(
            "signer lacks MANAGE_CONFIG permission".into(),
        ));
    }
    if next.owner_pubkey != prev.owner_pubkey && signer_id != prev.owner_pubkey {
        return Err(CoreError::PermissionDenied(
            "only current owner may transfer guild ownership".into(),
        ));
    }

    next.guild_id = prev.guild_id;
    next.version = prev.version + 1;
    next.prev_hash = prev.config_hash()?;
    next.signed_by = signer_id;
    let signing_bytes = next.canonical_signing_bytes()?;
    next.signature = signer.sign(&signing_bytes);
    Ok(next)
}

/// Verifies a state transition `prev -> next` (used by BOTH `rune-node` and clients).
///
/// Guarantees a compromised node or unauthorized member cannot forge admin privileges.
pub fn verify_guild_config_transition(
    prev: &GuildConfig,
    next: &GuildConfig,
) -> Result<(), CoreError> {
    if next.guild_id != prev.guild_id {
        return Err(CoreError::GuildConfigInvalid("guild_id mismatch".into()));
    }
    if next.version != prev.version + 1 {
        return Err(CoreError::GuildConfigInvalid(format!(
            "expected version {}, got {}",
            prev.version + 1,
            next.version
        )));
    }
    let expected_prev_hash = prev.config_hash()?;
    if next.prev_hash != expected_prev_hash {
        return Err(CoreError::GuildConfigInvalid("prev_hash mismatch".into()));
    }
    if !prev.has_permission(&next.signed_by, RolePermissions::MANAGE_CONFIG) {
        return Err(CoreError::PermissionDenied(
            "signer does not hold MANAGE_CONFIG in previous config".into(),
        ));
    }
    if next.owner_pubkey != prev.owner_pubkey && next.signed_by != prev.owner_pubkey {
        return Err(CoreError::PermissionDenied(
            "ownership transfer must be signed by previous owner".into(),
        ));
    }
    if next.banned.contains(&next.owner_pubkey) {
        return Err(CoreError::GuildConfigInvalid(
            "guild owner cannot be in banned list".into(),
        ));
    }
    let signing_bytes = next.canonical_signing_bytes()?;
    verify_ed25519(&next.signed_by.0, &signing_bytes, &next.signature)
}

/// Signs an invite ticket for a private/knock guild.
pub fn sign_invite_ticket(
    issuer: &IdentityKeyPair,
    config: &GuildConfig,
    expires_at: Option<i64>,
    max_uses: Option<u32>,
) -> Result<InviteTicket, CoreError> {
    let issuer_id = issuer.rune_id();
    if !config.has_permission(&issuer_id, RolePermissions::CREATE_INVITE) {
        return Err(CoreError::PermissionDenied(
            "issuer lacks CREATE_INVITE permission".into(),
        ));
    }
    let mut ticket_id = [0u8; 16];
    OsRng.fill_bytes(&mut ticket_id);
    let mut ticket = InviteTicket {
        guild_id: config.guild_id,
        ticket_id,
        issued_by: issuer_id,
        expires_at,
        max_uses,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = ticket.canonical_signing_bytes()?;
    ticket.signature = issuer.sign(&signing_bytes);
    Ok(ticket)
}

/// Verifies an invite ticket against the latest validated `GuildConfig`.
pub fn verify_invite_ticket(
    ticket: &InviteTicket,
    config: &GuildConfig,
    now: i64,
) -> Result<(), CoreError> {
    if ticket.guild_id != config.guild_id {
        return Err(CoreError::InvalidTicket("guild_id mismatch".into()));
    }
    if !config.has_permission(&ticket.issued_by, RolePermissions::CREATE_INVITE) {
        return Err(CoreError::PermissionDenied(
            "invite issuer no longer holds CREATE_INVITE".into(),
        ));
    }
    if let Some(exp) = ticket.expires_at
        && now > exp
    {
        return Err(CoreError::InvalidTicket("invite ticket expired".into()));
    }
    let signing_bytes = ticket.canonical_signing_bytes()?;
    verify_ed25519(&ticket.issued_by.0, &signing_bytes, &ticket.signature)
}

/// Signs a node-level envelope deletion request (used by authors and moderators with `DELETE_ANY`).
pub fn sign_envelope_delete(
    requester: &IdentityKeyPair,
    guild_id: GuildId,
    target_msg_id: MessageId,
    deleted_at: i64,
) -> Result<EnvelopeDelete, CoreError> {
    let mut del = EnvelopeDelete {
        guild_id,
        target_msg_id,
        requested_by: requester.rune_id(),
        deleted_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = del.canonical_signing_bytes()?;
    del.signature = requester.sign(&signing_bytes);
    Ok(del)
}

/// Verifies an `EnvelopeDelete` request on `rune-node` and clients.
pub fn verify_envelope_delete(
    del: &EnvelopeDelete,
    original_sender: &RuneId,
    config: &GuildConfig,
) -> Result<(), CoreError> {
    if del.guild_id != config.guild_id {
        return Err(CoreError::GuildConfigInvalid("guild_id mismatch".into()));
    }
    let signing_bytes = del.canonical_signing_bytes()?;
    verify_ed25519(&del.requested_by.0, &signing_bytes, &del.signature)?;

    let is_author = &del.requested_by == original_sender && !config.is_banned(&del.requested_by);
    let is_moderator = config.has_permission(&del.requested_by, RolePermissions::DELETE_ANY);
    if !is_author && !is_moderator {
        return Err(CoreError::PermissionDenied(
            "requester is neither author nor holds DELETE_ANY".into(),
        ));
    }
    Ok(())
}

/// Encrypts `PrivateGuildMeta` into `GuildConfig::encrypted_meta` (nonce || ciphertext).
pub fn encrypt_private_guild_meta(
    meta_key: &[u8; 32],
    meta: &PrivateGuildMeta,
) -> Result<Vec<u8>, CoreError> {
    let raw = postcard::to_allocvec(meta).map_err(|e| CoreError::Serialization(e.to_string()))?;
    let (nonce, ct) = aead_encrypt(meta_key, &raw, AAD_GUILD_META)?;
    let mut out = Vec::with_capacity(24 + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Decrypts `GuildConfig::encrypted_meta` back into `PrivateGuildMeta`.
pub fn decrypt_private_guild_meta(
    meta_key: &[u8; 32],
    encrypted: &[u8],
) -> Result<PrivateGuildMeta, CoreError> {
    if encrypted.len() < 24 {
        return Err(CoreError::Decryption);
    }
    let nonce: [u8; 24] = encrypted[..24]
        .try_into()
        .map_err(|_| CoreError::Decryption)?;
    let raw = aead_decrypt(meta_key, &nonce, &encrypted[24..], AAD_GUILD_META)?;
    postcard::from_bytes(&raw).map_err(|e| CoreError::Serialization(e.to_string()))
}

/// Signs a join application (`KnockRequest`) for a `JoinPolicy::Knock` guild.
pub fn sign_knock_request(
    applicant: &IdentityKeyPair,
    guild_id: GuildId,
    intro_text: impl Into<String>,
    created_at: i64,
) -> Result<KnockRequest, CoreError> {
    let mut req = KnockRequest {
        guild_id,
        applicant: applicant.rune_id(),
        intro_text: intro_text.into(),
        created_at,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = req.canonical_signing_bytes()?;
    req.signature = applicant.sign(&signing_bytes);
    Ok(req)
}

/// Verifies a signed `KnockRequest` against `req.applicant`'s Ed25519 key.
pub fn verify_knock_request(req: &KnockRequest) -> Result<(), CoreError> {
    let signing_bytes = req.canonical_signing_bytes()?;
    verify_ed25519(&req.applicant.0, &signing_bytes, &req.signature)
}
