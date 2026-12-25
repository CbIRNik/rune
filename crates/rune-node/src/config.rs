use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

use rune_proto::{NodeEndpoint, NodeId, RuneId};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::error::NodeError;

/// Human-readable byte size in `node.toml` (accepts `"10GB"`, `"25MB"`, `"256KB"`, or integer bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ByteSize(pub u64);

impl ByteSize {
    pub const fn as_bytes(self) -> u64 {
        self.0
    }

    pub fn parse_str(input: &str) -> Result<Self, String> {
        let s = input.trim().to_ascii_uppercase();
        if s.is_empty() {
            return Err("empty byte size".into());
        }
        let units: &[(&str, u64)] = &[
            ("TB", 1024 * 1024 * 1024 * 1024),
            ("GB", 1024 * 1024 * 1024),
            ("MB", 1024 * 1024),
            ("KB", 1024),
            ("B", 1),
        ];
        for (suffix, mult) in units {
            if let Some(num_part) = s.strip_suffix(suffix) {
                let n: u64 = num_part
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid byte size number: '{input}'"))?;
                return n
                    .checked_mul(*mult)
                    .map(Self)
                    .ok_or_else(|| format!("byte size overflow: '{input}'"));
            }
        }
        s.parse::<u64>()
            .map(Self)
            .map_err(|_| format!("invalid byte size: '{input}'"))
    }
}

impl fmt::Display for ByteSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const GB: u64 = 1024 * 1024 * 1024;
        const MB: u64 = 1024 * 1024;
        const KB: u64 = 1024;
        if self.0 >= GB && self.0.is_multiple_of(GB) {
            write!(f, "{}GB", self.0 / GB)
        } else if self.0 >= MB && self.0.is_multiple_of(MB) {
            write!(f, "{}MB", self.0 / MB)
        } else if self.0 >= KB && self.0.is_multiple_of(KB) {
            write!(f, "{}KB", self.0 / KB)
        } else {
            write!(f, "{}B", self.0)
        }
    }
}

impl Serialize for ByteSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ByteSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ByteSizeVisitor;
        impl<'de> de::Visitor<'de> for ByteSizeVisitor {
            type Value = ByteSize;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a byte size string like \"25MB\" or an integer number of bytes")
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(ByteSize(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                u64::try_from(v)
                    .map(ByteSize)
                    .map_err(|_| E::custom("byte size cannot be negative"))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                ByteSize::parse_str(v).map_err(E::custom)
            }
        }
        deserializer.deserialize_any(ByteSizeVisitor)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayMode {
    Off,
    Private,
    #[default]
    Public,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    Off,
    #[default]
    Private,
    InviteOnly,
    Public,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeSection {
    pub data_dir: PathBuf,
    pub listen_http: String,
    pub listen_quic: String,
    pub public_api_url: Option<String>,
    pub public_relay_url: Option<String>,
    /// Optional list of owner `RuneId`s exempt from public TTLs and authorized for node administration.
    pub owners: Vec<RuneId>,
    /// Optional backup mirror node links (`rune://node/...`) for full node replication.
    pub mirror_to: Vec<String>,
    /// Whether this node seeds signed Rune client releases via `iroh-blobs`.
    pub mirror_releases: bool,
    /// Enable automatic background update checks (and self-swap when binary is writable).
    pub auto_update: bool,
    /// Interval in seconds between automatic update checks (default: 21600 = 6 hours, min: 300).
    pub auto_update_interval_secs: u64,
    /// Optional custom HTTPS URL for `latest.json` (defaults to official GitHub Releases).
    pub update_manifest_url: Option<String>,
    /// Optional peer `rune-node` URLs or `rune://node/...` links used as P2P update mirrors.
    pub update_peer_nodes: Vec<String>,
}

impl Default for NodeSection {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./rune-node-data"),
            listen_http: "0.0.0.0:8443".into(),
            listen_quic: "0.0.0.0:3340".into(),
            public_api_url: None,
            public_relay_url: None,
            owners: Vec::new(),
            mirror_to: Vec::new(),
            mirror_releases: false,
            auto_update: false,
            auto_update_interval_secs: 21600,
            update_manifest_url: None,
            update_peer_nodes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitsSection {
    pub max_disk_bytes: ByteSize,
    pub max_memory_mb: u64,
    pub max_connections: u32,
    pub max_relay_bandwidth_mbps: u32,
}

impl Default for LimitsSection {
    fn default() -> Self {
        Self {
            max_disk_bytes: ByteSize(10 * 1024 * 1024 * 1024), // 10GB
            max_memory_mb: 512,
            max_connections: 500,
            max_relay_bandwidth_mbps: 50,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RelaySection {
    pub mode: RelayMode,
}

impl Default for RelaySection {
    fn default() -> Self {
        Self {
            mode: RelayMode::Private,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageSection {
    pub mode: StorageMode,
    pub allow_public_vaults: bool,
    pub max_vault_size_kb: u64,
    pub public_vault_ttl_days: u32,
    pub max_guilds: u32,
    pub max_inline_event_kb: u32,
    pub max_stored_blob_bytes: ByteSize,
    pub max_guild_messages_mb: u64,
    pub max_guild_blobs_mb: u64,
    pub blob_ttl_days: u32,
    pub pow_difficulty: u8,
    pub backup_dir: Option<PathBuf>,
}

impl Default for StorageSection {
    fn default() -> Self {
        Self {
            mode: StorageMode::Private,
            allow_public_vaults: false,
            max_vault_size_kb: 256,
            public_vault_ttl_days: 90,
            max_guilds: 50,
            max_inline_event_kb: 512,
            max_stored_blob_bytes: ByteSize(25 * 1024 * 1024), // 25MB
            max_guild_messages_mb: 50,
            max_guild_blobs_mb: 500,
            blob_ttl_days: 30,
            pow_difficulty: 16,
            backup_dir: None,
        }
    }
}

/// Complete `node.toml` configuration for `rune-node`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    pub node: NodeSection,
    pub limits: LimitsSection,
    pub relay: RelaySection,
    pub storage: StorageSection,
}

impl NodeConfig {
    /// Preset for a personal / private self-hosted node.
    pub fn private_preset(data_dir: PathBuf, owner: Option<RuneId>) -> Self {
        let mut cfg = Self::default();
        cfg.node.data_dir = data_dir;
        if let Some(o) = owner {
            cfg.node.owners.push(o);
        }
        cfg.relay.mode = RelayMode::Private;
        cfg.storage.mode = StorageMode::Private;
        cfg.storage.allow_public_vaults = false;
        cfg.storage.max_stored_blob_bytes = ByteSize(256 * 1024 * 1024); // 256MB
        cfg
    }

    /// Preset for a public community node with safe resource quotas.
    pub fn public_preset(data_dir: PathBuf, owner: Option<RuneId>) -> Self {
        let mut cfg = Self::default();
        cfg.node.data_dir = data_dir;
        if let Some(o) = owner {
            cfg.node.owners.push(o);
        }
        cfg.relay.mode = RelayMode::Public;
        cfg.storage.mode = StorageMode::Public;
        cfg.storage.allow_public_vaults = true;
        cfg.storage.max_stored_blob_bytes = ByteSize(25 * 1024 * 1024); // 25MB
        cfg
    }

    pub fn validate(&self) -> Result<(), NodeError> {
        if self.limits.max_disk_bytes.as_bytes() < 1024 * 1024 {
            return Err(NodeError::Config(
                "limits.max_disk_bytes must be at least 1MB".into(),
            ));
        }
        if self.storage.max_stored_blob_bytes.as_bytes() > self.limits.max_disk_bytes.as_bytes() {
            return Err(NodeError::Config(
                "storage.max_stored_blob_bytes cannot exceed limits.max_disk_bytes".into(),
            ));
        }
        if self.storage.max_inline_event_kb == 0 || self.storage.max_inline_event_kb > 2048 {
            return Err(NodeError::Config(
                "storage.max_inline_event_kb must be within 1..=2048".into(),
            ));
        }
        if self.storage.max_vault_size_kb == 0 || self.storage.max_vault_size_kb > 4096 {
            return Err(NodeError::Config(
                "storage.max_vault_size_kb must be within 1..=4096".into(),
            ));
        }
        if self.storage.pow_difficulty > 28 {
            return Err(NodeError::Config(
                "storage.pow_difficulty must be <= 28".into(),
            ));
        }
        Ok(())
    }

    pub fn load_toml(path: &Path) -> Result<Self, NodeError> {
        let raw = fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&raw)
            .map_err(|e| NodeError::Config(format!("failed to parse {}: {e}", path.display())))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save_toml(&self, path: &Path) -> Result<(), NodeError> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let rendered = toml::to_string_pretty(self)
            .map_err(|e| NodeError::Config(format!("failed to render TOML: {e}")))?;
        fs::write(path, rendered)?;
        Ok(())
    }

    pub fn key_path(&self) -> PathBuf {
        self.node.data_dir.join("node.key")
    }

    pub fn db_path(&self) -> PathBuf {
        self.node.data_dir.join("rune-node.db")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.node.data_dir.join("blobs")
    }

    pub fn releases_dir(&self) -> PathBuf {
        self.node.data_dir.join("releases")
    }

    pub fn is_owner(&self, user: &RuneId) -> bool {
        self.node.owners.contains(user)
    }

    pub fn is_public_node(&self) -> bool {
        matches!(self.relay.mode, RelayMode::Public)
            || matches!(self.storage.mode, StorageMode::Public)
    }

    pub fn to_endpoint(&self, node_id: NodeId) -> NodeEndpoint {
        let advertised_quic = advertise_quic_addr(
            &self.node.listen_quic,
            self.node.public_api_url.as_deref(),
        );
        NodeEndpoint {
            node_id,
            relay_url: self.node.public_relay_url.clone(),
            api_url: self.node.public_api_url.clone(),
            direct_addrs: vec![advertised_quic],
        }
    }
}

/// Replaces wildcard bind hosts (`0.0.0.0:<port>` / `[::]:<port>`) with the public host
/// parsed from `public_api_url` so exported `rune://node/...` links carry a reachable QUIC address.
fn advertise_quic_addr(listen_quic: &str, public_api_url: Option<&str>) -> String {
    let port = listen_quic
        .strip_prefix("0.0.0.0:")
        .or_else(|| listen_quic.strip_prefix("[::]:"));
    if let (Some(port_str), Some(api)) = (port, public_api_url) {
        let stripped = api
            .trim()
            .strip_prefix("https://")
            .or_else(|| api.trim().strip_prefix("http://"))
            .unwrap_or(api.trim());
        let authority = stripped.split('/').next().unwrap_or("");
        let host = if authority.starts_with('[') {
            authority
                .find(']')
                .map(|i| &authority[..=i])
                .unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        if !host.is_empty() && host != "0.0.0.0" {
            return format!("{host}:{port_str}");
        }
    }
    listen_quic.to_string()
}
