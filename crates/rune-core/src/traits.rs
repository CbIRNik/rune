use async_trait::async_trait;
use rune_proto::{
    AccountTombstone, BlobId, Envelope, GuildConfig, GuildId, NodeEndpoint, ProfileVaultBlob,
    RuneId,
};

use crate::error::CoreError;

/// Platform-independent network transport abstraction.
///
/// Implemented by `iroh` + `axum` client in `rune-daemon` (Native)
/// and by `WebSocket` / `WebTransport` in future WASM browser builds.
#[async_trait]
pub trait Transport: Send + Sync {
    async fn push_envelope(
        &self,
        node: &NodeEndpoint,
        envelope: &Envelope,
    ) -> Result<u64, CoreError>;

    async fn fetch_envelopes(
        &self,
        node: &NodeEndpoint,
        guild_id: &GuildId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Envelope>, CoreError>;

    async fn upload_blob(
        &self,
        node: &NodeEndpoint,
        blob_id: &BlobId,
        ciphertext: &[u8],
    ) -> Result<(), CoreError>;

    async fn download_blob(
        &self,
        node: &NodeEndpoint,
        blob_id: &BlobId,
    ) -> Result<Vec<u8>, CoreError>;

    async fn upload_vault(
        &self,
        node: &NodeEndpoint,
        blob: &ProfileVaultBlob,
    ) -> Result<(), CoreError>;

    async fn fetch_vault(
        &self,
        node: &NodeEndpoint,
        owner: &RuneId,
    ) -> Result<Option<ProfileVaultBlob>, CoreError>;

    async fn publish_account_tombstone(
        &self,
        node: &NodeEndpoint,
        tombstone: &AccountTombstone,
    ) -> Result<(), CoreError>;
}

/// Platform-independent persistence abstraction.
///
/// Implemented by SQLite (`WAL + synchronous = FULL`) in `rune-daemon`
/// and by `IndexedDB` / OPFS in future WASM browser builds.
#[async_trait]
pub trait Storage: Send + Sync {
    async fn save_guild_config(&self, config: &GuildConfig) -> Result<(), CoreError>;

    async fn load_latest_guild_config(
        &self,
        guild_id: &GuildId,
    ) -> Result<Option<GuildConfig>, CoreError>;

    async fn cache_envelope(&self, envelope: &Envelope) -> Result<(), CoreError>;

    async fn load_cached_envelopes(
        &self,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<Envelope>, CoreError>;

    async fn save_account_tombstone(
        &self,
        tombstone: &AccountTombstone,
    ) -> Result<(), CoreError>;

    async fn has_account_tombstone(&self, rune_id: &RuneId) -> Result<bool, CoreError>;
}
