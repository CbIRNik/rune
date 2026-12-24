//! Shared wire protocol types, identifiers, `GuildConfig`, `rune://` link codecs,
//! four-tier privacy invariants, and IPC contracts for Rune.

pub mod error;
pub mod guild;
pub mod identity;
pub mod ids;
pub mod ipc;
pub mod links;
pub mod message;
pub mod privacy;

pub use error::ProtoError;
pub use guild::*;
pub use identity::*;
pub use ids::*;
pub use ipc::*;
pub use links::*;
pub use message::*;
pub use privacy::*;
