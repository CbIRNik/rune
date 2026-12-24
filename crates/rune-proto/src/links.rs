use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    guild::InviteTicket,
    identity::NodeAccessTicket,
    ids::{GuildId, NodeEndpoint, RuneId, X25519PublicKeyBytes},
};

const LINK_VERSION_V1: u8 = 1;

/// Contact Rune (`rune://user/<v1_payload>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRuneLink {
    pub identity_pubkey: RuneId,
    pub x25519_pubkey: X25519PublicKeyBytes,
    pub display_name: Option<String>,
    pub routing_hints: Vec<NodeEndpoint>,
    pub friend_token: [u8; 16],
    pub node_access_ticket: Option<NodeAccessTicket>,
}

/// Guild Invite Rune (`rune://guild/<v1_payload>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildRuneLink {
    pub guild_id: GuildId,
    pub guild_name_hint: Option<String>,
    pub primary_node: NodeEndpoint,
    pub backup_nodes: Vec<NodeEndpoint>,
    pub relays: Vec<NodeEndpoint>,
    pub invite_ticket: Option<InviteTicket>,
}

/// Node Connection Rune (`rune://node/<v1_payload>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRuneLink {
    pub endpoint: NodeEndpoint,
    pub is_public: bool,
    pub access_ticket: Option<NodeAccessTicket>,
}

/// Ephemeral Device Pairing Rune (`rune://device/<v1_payload>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRuneLink {
    pub identity_pubkey: RuneId,
    pub handshake_pubkey: X25519PublicKeyBytes,
    pub pairing_secret: [u8; 16],
    pub relays: Vec<NodeEndpoint>,
    pub expires_at: i64,
}

/// Unified `rune://` link codec (version byte + postcard + base64url without padding).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuneLink {
    User(UserRuneLink),
    Guild(GuildRuneLink),
    Node(NodeRuneLink),
    Device(DeviceRuneLink),
}

impl RuneLink {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Guild(_) => "guild",
            Self::Node(_) => "node",
            Self::Device(_) => "device",
        }
    }

    pub fn encode(&self) -> Result<String, ProtoError> {
        let body = match self {
            Self::User(v) => postcard::to_allocvec(v),
            Self::Guild(v) => postcard::to_allocvec(v),
            Self::Node(v) => postcard::to_allocvec(v),
            Self::Device(v) => postcard::to_allocvec(v),
        }
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;

        let mut versioned = Vec::with_capacity(1 + body.len());
        versioned.push(LINK_VERSION_V1);
        versioned.extend_from_slice(&body);

        let encoded = URL_SAFE_NO_PAD.encode(&versioned);
        Ok(format!("rune://{}/{encoded}", self.kind_str()))
    }

    pub fn decode(input: &str) -> Result<Self, ProtoError> {
        let trimmed = input.trim();
        let rest = trimmed
            .strip_prefix("rune://")
            .ok_or_else(|| ProtoError::InvalidLink("missing rune:// scheme".into()))?;
        let (kind, payload_b64) = rest
            .split_once('/')
            .ok_or_else(|| ProtoError::InvalidLink("expected rune://<kind>/<payload>".into()))?;

        let raw = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|e| ProtoError::InvalidLink(format!("invalid base64url: {e}")))?;
        let (&version, body) = raw
            .split_first()
            .ok_or_else(|| ProtoError::InvalidLink("empty payload".into()))?;
        if version != LINK_VERSION_V1 {
            return Err(ProtoError::UnsupportedLinkVersion(version));
        }

        match kind {
            "user" => postcard::from_bytes(body)
                .map(Self::User)
                .map_err(|e| ProtoError::Serialization(e.to_string())),
            "guild" => postcard::from_bytes(body)
                .map(Self::Guild)
                .map_err(|e| ProtoError::Serialization(e.to_string())),
            "node" => postcard::from_bytes(body)
                .map(Self::Node)
                .map_err(|e| ProtoError::Serialization(e.to_string())),
            "device" => postcard::from_bytes(body)
                .map(Self::Device)
                .map_err(|e| ProtoError::Serialization(e.to_string())),
            other => Err(ProtoError::InvalidLink(format!("unknown link kind: {other}"))),
        }
    }

    /// Formats a browser-friendly join URL hosted by a `rune-node`, e.g. `https://node.org/join/guild/<payload>`.
    pub fn to_web_join_url(&self, origin: &str) -> Result<String, ProtoError> {
        let encoded = self.encode()?;
        let path = encoded
            .strip_prefix("rune://")
            .ok_or_else(|| ProtoError::InvalidLink("internal encode failure".into()))?;
        let origin = origin.trim_end_matches('/');
        Ok(format!("{origin}/join/{path}"))
    }
}
