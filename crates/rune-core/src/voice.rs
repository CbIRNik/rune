use std::collections::HashMap;

use rune_proto::{DeviceCertificate, RuneId, SignatureBytes, VoiceState};

use crate::{
    error::CoreError,
    identity::verify_device_certificate,
    keys::{DeviceKeyPair, verify_ed25519},
};

/// Signs a `VoiceState` update with the active device's Ed25519 key (backed by `DeviceCertificate`).
#[allow(clippy::too_many_arguments)]
pub fn sign_voice_state(
    device: &DeviceKeyPair,
    device_cert: DeviceCertificate,
    room_id: impl Into<String>,
    session_seq: u64,
    active: bool,
    muted: bool,
    deafened: bool,
    screen_sharing: bool,
    timestamp: i64,
) -> Result<VoiceState, CoreError> {
    let mut state = VoiceState {
        room_id: room_id.into(),
        rune_id: device_cert.identity_pubkey,
        device_id: device.device_id(),
        session_seq,
        active,
        muted,
        deafened,
        screen_sharing,
        timestamp,
        device_cert,
        signature: SignatureBytes([0u8; 64]),
    };
    let signing_bytes = state.canonical_signing_bytes()?;
    state.signature = device.sign(&signing_bytes);
    Ok(state)
}

/// Cryptographically verifies a `VoiceState`:
/// 1. `device_cert` is validly signed by `state.rune_id` (`IdentityKey`),
/// 2. `device_cert.device_pubkey == state.device_id`,
/// 3. `state.signature` is validly signed by `state.device_id`.
pub fn verify_voice_state(state: &VoiceState) -> Result<(), CoreError> {
    verify_device_certificate(&state.device_cert)?;
    if state.device_cert.identity_pubkey != state.rune_id
        || state.device_cert.device_pubkey != state.device_id
    {
        return Err(CoreError::PermissionDenied(
            "VoiceState device_cert does not match (rune_id, device_id)".into(),
        ));
    }
    let signing_bytes = state.canonical_signing_bytes()?;
    verify_ed25519(&state.device_id.0, &signing_bytes, &state.signature)
}

/// Outcome of applying a verified `VoiceState` update inside `VoiceRoomTracker`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceStateOutcome {
    /// Update applied normally (first join, mute/deafen/screenshare toggle, or leave).
    Updated,
    /// Update applied AND superseded another active `DeviceId` of the same `RuneId` (single-device transfer!).
    TransferredFromOtherDevice,
    /// Ignored because an equal or higher `session_seq` was already seen for this `RuneId`.
    StaleIgnored,
}

/// Tracks active voice participants enforcing the Discord-style **single active device per `RuneId`** rule.
#[derive(Default)]
pub struct VoiceRoomTracker {
    /// Latest verified state per `RuneId` (`session_seq` strictly monotonic across all devices of that user).
    latest_by_user: HashMap<RuneId, VoiceState>,
}

impl VoiceRoomTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Verifies and applies an incoming `VoiceState`.
    /// If the same `RuneId` joins from a second `DeviceId` with a higher `session_seq`,
    /// the older device is immediately evicted and `TransferredFromOtherDevice` is returned.
    pub fn apply(&mut self, state: VoiceState) -> Result<VoiceStateOutcome, CoreError> {
        verify_voice_state(&state)?;
        if let Some(prev) = self.latest_by_user.get(&state.rune_id) {
            if state.session_seq <= prev.session_seq {
                return Ok(VoiceStateOutcome::StaleIgnored);
            }
            // Leaving (`active = false`) from a device that no longer owns the active call
            // MUST NOT evict the newly transferred device (fixes multi-device leave race!).
            if prev.active && !state.active && prev.device_id != state.device_id {
                return Ok(VoiceStateOutcome::StaleIgnored);
            }
            let transferred = prev.active && state.active && prev.device_id != state.device_id;
            self.latest_by_user.insert(state.rune_id, state);
            return Ok(if transferred {
                VoiceStateOutcome::TransferredFromOtherDevice
            } else {
                VoiceStateOutcome::Updated
            });
        }
        self.latest_by_user.insert(state.rune_id, state);
        Ok(VoiceStateOutcome::Updated)
    }

    /// Returns all currently active participants in `room_id` (at most 1 device per `RuneId`!).
    pub fn active_in_room(&self, room_id: &str) -> Vec<&VoiceState> {
        self.latest_by_user
            .values()
            .filter(|s| s.active && s.room_id == room_id)
            .collect()
    }

    pub fn latest_for_user(&self, user: &RuneId) -> Option<&VoiceState> {
        self.latest_by_user.get(user)
    }

    /// Marks `(user, device_id)` inactive in `room_id` upon an authoritative relay disconnect or
    /// room-switch notification from `rune-node`, returning a local `active = false` state snapshot
    /// for UI notification ONLY if that exact device was actively tracked in `room_id`.
    /// Never evicts a newer transferred device (`prev.device_id != device_id`) or another room!
    pub fn mark_disconnected(
        &mut self,
        room_id: &str,
        user: &RuneId,
        device_id: &rune_proto::DeviceId,
        timestamp: i64,
    ) -> Option<VoiceState> {
        let matches = self.latest_by_user.get(user).is_some_and(|prev| {
            prev.active && prev.room_id == room_id && &prev.device_id == device_id
        });
        if !matches {
            return None;
        }
        let mut st = self.latest_by_user.get(user)?.clone();
        st.active = false;
        st.screen_sharing = false;
        st.timestamp = timestamp;
        // Keep `prev.session_seq` intact in tracker (do not inflate above real client seqs) so
        // if the user reconnects quickly they are not rejected as stale.
        self.latest_by_user.insert(*user, st.clone());
        Some(st)
    }
}
