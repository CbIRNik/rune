use serde::{Deserialize, Serialize};

use crate::{
    error::ProtoError,
    identity::DeviceCertificate,
    ids::{DeviceId, RuneId, SignatureBytes},
};

pub const DOMAIN_VOICE_STATE: &[u8] = b"rune:v1:voice-state:";

/// Signed per-device voice/screen-share presence record.
///
/// Enforces the Discord-style single-active-device invariant: for any `RuneId`, only the
/// device with the highest monotonic `session_seq` (backed by a valid `DeviceCertificate`)
/// is active in a voice room/call; joining from a second device cleanly transfers the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceState {
    /// Voice channel or call identifier (e.g. `"guild:<id>:<chan>"`, `"dm:<chat_id>"`, `"group:<id>"`).
    pub room_id: String,
    pub rune_id: RuneId,
    pub device_id: DeviceId,
    /// Monotonically increasing sequence number for seamless single-device call transfer.
    pub session_seq: u64,
    /// `true` when joined/active in `room_id`; `false` when leaving.
    pub active: bool,
    pub muted: bool,
    pub deafened: bool,
    pub screen_sharing: bool,
    pub timestamp: i64,
    /// Proves `device_id` genuinely belongs to `rune_id` (signed by `IdentityKey`).
    pub device_cert: DeviceCertificate,
    /// Signed by `device_id` over `canonical_signing_bytes()`.
    pub signature: SignatureBytes,
}

#[derive(Serialize)]
struct VoiceStateSignable<'a> {
    room_id: &'a str,
    rune_id: RuneId,
    device_id: DeviceId,
    session_seq: u64,
    active: bool,
    muted: bool,
    deafened: bool,
    screen_sharing: bool,
    timestamp: i64,
}

impl VoiceState {
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let payload = postcard::to_allocvec(&VoiceStateSignable {
            room_id: &self.room_id,
            rune_id: self.rune_id,
            device_id: self.device_id,
            session_seq: self.session_seq,
            active: self.active,
            muted: self.muted,
            deafened: self.deafened,
            screen_sharing: self.screen_sharing,
            timestamp: self.timestamp,
        })
        .map_err(|e| ProtoError::Serialization(e.to_string()))?;
        let mut out = Vec::with_capacity(DOMAIN_VOICE_STATE.len() + payload.len());
        out.extend_from_slice(DOMAIN_VOICE_STATE);
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

/// WebRTC ICE server entry (STUN or ephemeral HMAC-authenticated TURN) issued by a `rune-node`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IceServerCredential {
    /// One or more `stun:` / `turn:` URIs (e.g. `stun:77.239.127.114:3478`, `turn:77.239.127.114:3478?transport=udp`).
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    /// Remaining credential validity in seconds (`0` for unauthenticated STUN-only entries).
    #[serde(default)]
    pub ttl_secs: u64,
    /// Source `NodeId` hex that issued this ICE server (for routing/diagnostics).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}
