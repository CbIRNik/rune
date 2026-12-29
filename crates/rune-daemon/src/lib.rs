//! Rune local user daemon library:
//! multi-account profiles, local device lock (`Argon2id` -> `DEK`), SQLite `WAL + FULL`,
//! 4-tier privacy storage, Forward-Encrypted Outbox, `iroh` P2P, OpenMLS engine, and `rune-node` client.

pub mod engine;
pub mod error;
pub mod ipc;
pub mod mls_policy;
pub mod net_guard;
pub mod node_client;
pub mod node_ws;
pub mod p2p;
pub mod plugins;
pub mod profile;
pub mod storage;
pub mod sync_queue;
pub mod updater;
pub mod vault_merge;

pub use error::DaemonError;
