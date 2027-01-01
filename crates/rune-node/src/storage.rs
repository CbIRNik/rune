use std::{path::Path, sync::Arc, time::Duration};

use rune_proto::{
    AccountTombstone, BlobId, Envelope, EnvelopeKind, ExploreGuildEntry, GuildConfig, GuildId,
    Hash32, HistorySegmentMeta, JoinPolicy, KnockRequest, MessageId, ProfileVaultBlob,
    PublicKeyBytes, RuneId, UserProfileCard,
};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{blobs::BlobStore, config::NodeConfig, error::NodeError};

/// Summary metrics reported by `rune-node info` and `/info`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageStats {
    pub guild_count: u64,
    pub envelope_count: u64,
    pub blob_count: u64,
    pub total_blob_bytes: u64,
    pub vault_count: u64,
    pub tombstone_count: u64,
}

/// Persisted mailbox record stored blindly on `rune-node`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxEntry {
    pub recipient_pubkey: RuneId,
    pub seq: u64,
    pub msg_id: MessageId,
    pub sender_pubkey: RuneId,
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
}

/// SQLite (`WAL + synchronous = FULL`) + content-addressed `BlobStore` persistence for `rune-node`.
#[derive(Clone)]
pub struct NodeStorage {
    pool: SqlitePool,
    blobs: BlobStore,
    /// Serializes quota calculation + FIFO eviction + disk writes so concurrent uploads cannot exceed caps.
    blob_write_lock: Arc<Mutex<()>>,
}

impl NodeStorage {
    /// Opens (or initializes) SQLite with `WAL + synchronous = FULL + foreign_keys = ON` and `blobs/`.
    pub async fn open(db_path: &Path, blobs_dir: &Path) -> Result<Self, NodeError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let blobs = BlobStore::open(blobs_dir)?;

        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .pragma("secure_delete", "ON")
            .pragma("cache_size", "-16000")
            .pragma("mmap_size", "67108864")
            .pragma("temp_store", "MEMORY")
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
        }

        let storage = Self {
            pool,
            blobs,
            blob_write_lock: Arc::new(Mutex::new(())),
        };
        storage.init_schema().await?;
        Ok(storage)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// Starts an IMMEDIATE write transaction to prevent SQLite WAL `DEFERRED -> WRITE` busy deadlocks.
    async fn begin_immediate(&self) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>, NodeError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    /// Reads active SQLite durability pragmas (`journal_mode`, `synchronous`, `foreign_keys`).
    pub async fn verify_pragmas(&self) -> Result<(String, i64, i64), NodeError> {
        let jm: String = sqlx::query_scalar("PRAGMA journal_mode;")
            .fetch_one(&self.pool)
            .await?;
        let sync: i64 = sqlx::query_scalar("PRAGMA synchronous;")
            .fetch_one(&self.pool)
            .await?;
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys;")
            .fetch_one(&self.pool)
            .await?;
        Ok((jm.to_ascii_lowercase(), sync, fk))
    }

    async fn init_schema(&self) -> Result<(), NodeError> {
        let stmts = [
            r#"
            CREATE TABLE IF NOT EXISTS guild_configs (
                guild_id        BLOB NOT NULL,
                version         INTEGER NOT NULL,
                hash            BLOB NOT NULL,
                owner_pubkey    BLOB NOT NULL,
                raw_signed_blob BLOB NOT NULL,
                updated_at      INTEGER NOT NULL,
                PRIMARY KEY (guild_id, version)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS envelopes (
                guild_id        BLOB NOT NULL,
                seq             INTEGER NOT NULL,
                msg_id          BLOB NOT NULL,
                prev_hash       BLOB NOT NULL,
                envelope_hash   BLOB NOT NULL,
                sender_pubkey   BLOB NOT NULL,
                mls_epoch       INTEGER NOT NULL,
                kind            INTEGER NOT NULL,
                ciphertext      BLOB NOT NULL,
                created_at      INTEGER NOT NULL,
                expires_at      INTEGER,
                is_tombstone    INTEGER NOT NULL DEFAULT 0,
                deleted_by      BLOB,
                deleted_at      INTEGER,
                PRIMARY KEY (guild_id, seq),
                UNIQUE (guild_id, msg_id)
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_envelopes_expires
                ON envelopes (expires_at) WHERE expires_at IS NOT NULL AND is_tombstone = 0;
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS history_segments (
                guild_id        BLOB NOT NULL,
                segment_idx     INTEGER NOT NULL,
                seq_from        INTEGER NOT NULL,
                seq_to          INTEGER NOT NULL,
                segment_hash    BLOB NOT NULL,
                locations_json  TEXT NOT NULL,
                PRIMARY KEY (guild_id, segment_idx)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS mls_group_info (
                guild_id        BLOB PRIMARY KEY,
                epoch           INTEGER NOT NULL,
                raw_group_info  BLOB NOT NULL,
                updated_at      INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS key_packages (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                rune_id         BLOB NOT NULL,
                device_id       BLOB NOT NULL,
                raw_key_package BLOB NOT NULL,
                uploaded_at     INTEGER NOT NULL,
                consumed        INTEGER NOT NULL DEFAULT 0
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_key_packages_rune_unconsumed
                ON key_packages (rune_id, consumed, id);
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS blobs (
                blob_id         BLOB NOT NULL,
                guild_id        BLOB NOT NULL,
                uploader_pubkey BLOB NOT NULL,
                size_bytes      INTEGER NOT NULL,
                is_pinned       INTEGER NOT NULL DEFAULT 0,
                created_at      INTEGER NOT NULL,
                expires_at      INTEGER,
                PRIMARY KEY (blob_id, guild_id)
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_blobs_eviction
                ON blobs (is_pinned, expires_at, created_at);
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_blobs_guild_evict
                ON blobs (guild_id, is_pinned, created_at);
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_blobs_global_evict
                ON blobs (is_pinned, created_at);
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS mailboxes (
                recipient_pubkey BLOB NOT NULL,
                seq              INTEGER NOT NULL,
                msg_id           BLOB NOT NULL,
                sender_pubkey    BLOB NOT NULL,
                ciphertext       BLOB NOT NULL,
                created_at       INTEGER NOT NULL,
                PRIMARY KEY (recipient_pubkey, seq),
                UNIQUE (recipient_pubkey, msg_id)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS mailbox_seq_counters (
                recipient_pubkey BLOB PRIMARY KEY,
                last_seq         INTEGER NOT NULL DEFAULT 0
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS vaults (
                owner_pubkey    BLOB PRIMARY KEY,
                version         INTEGER NOT NULL,
                raw_blob        BLOB NOT NULL,
                size_bytes      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL,
                expires_at      INTEGER
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS account_tombstones (
                identity_pubkey BLOB PRIMARY KEY,
                deleted_at      INTEGER NOT NULL,
                raw_tombstone   BLOB NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS gossip_listings (
                listing_id      TEXT PRIMARY KEY,
                kind            TEXT NOT NULL,
                raw_listing     BLOB NOT NULL,
                expires_at      INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS user_profiles (
                rune_id         BLOB PRIMARY KEY,
                version         INTEGER NOT NULL,
                raw_card        BLOB NOT NULL,
                updated_at      INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS knock_requests (
                guild_id        BLOB NOT NULL,
                applicant       BLOB NOT NULL,
                raw_request     BLOB NOT NULL,
                created_at      INTEGER NOT NULL,
                PRIMARY KEY (guild_id, applicant)
            );
            "#,
        ];

        for sql in stmts {
            sqlx::query(sql).execute(&self.pool).await?;
        }
        // Seamless migration for pre-existing SQLite databases:
        // 1. Backfill monotonic `mailbox_seq_counters` from existing `mailboxes` rows so an immediate
        //    `purge_mailbox` after upgrade can NEVER reset `seq` back to 1!
        sqlx::query(
            r#"
            INSERT INTO mailbox_seq_counters (recipient_pubkey, last_seq)
            SELECT recipient_pubkey, MAX(seq)
            FROM mailboxes
            GROUP BY recipient_pubkey
            ON CONFLICT(recipient_pubkey) DO UPDATE SET
                last_seq = MAX(mailbox_seq_counters.last_seq, excluded.last_seq)
            "#,
        )
        .execute(&self.pool)
        .await?;
        // 2. Clear lingering `expires_at` on legacy tombstones so `fetch_envelopes` never filters them out.
        sqlx::query("UPDATE envelopes SET expires_at = NULL WHERE is_tombstone = 1 AND expires_at IS NOT NULL")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn ensure_not_tombstoned_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        user: &RuneId,
    ) -> Result<(), NodeError> {
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM account_tombstones WHERE identity_pubkey = ?1 LIMIT 1",
        )
        .bind(user.0.as_bytes().as_slice())
        .fetch_optional(&mut **tx)
        .await?;
        if exists.is_some() {
            return Err(NodeError::AccountDeleted);
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Guild configs
    // -------------------------------------------------------------------------

    pub async fn put_guild_config(&self, config: &GuildConfig) -> Result<(), NodeError> {
        self.put_guild_config_checked(config, None).await
    }

    /// Atomically persists a `GuildConfig` inside `BEGIN IMMEDIATE`, optionally enforcing
    /// `max_guilds` for genesis inserts without a TOCTOU race.
    pub async fn put_guild_config_checked(
        &self,
        config: &GuildConfig,
        enforce_max_guilds: Option<u32>,
    ) -> Result<(), NodeError> {
        let hash = config.config_hash()?;
        let raw = postcard::to_allocvec(config)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let version = u64_to_i64(config.version, "guild_config.version")?;

        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, &config.signed_by).await?;

        if let Some(max_guilds) = enforce_max_guilds
            && config.version == 1
        {
            let already_exists: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM guild_configs WHERE guild_id = ?1 LIMIT 1",
            )
            .bind(config.guild_id.0.as_bytes().as_slice())
            .fetch_optional(&mut *tx)
            .await?;
            if already_exists.is_none() {
                let count: i64 =
                    sqlx::query_scalar("SELECT COUNT(DISTINCT guild_id) FROM guild_configs")
                        .fetch_one(&mut *tx)
                        .await?;
                if (count.max(0) as u64) >= u64::from(max_guilds) {
                    return Err(NodeError::QuotaExceeded(format!(
                        "node reached max_guilds limit ({max_guilds})"
                    )));
                }
            }
        }

        sqlx::query(
            r#"
            INSERT INTO guild_configs (guild_id, version, hash, owner_pubkey, raw_signed_blob, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
        )
        .bind(config.guild_id.0.as_bytes().as_slice())
        .bind(version)
        .bind(hash.as_bytes().as_slice())
        .bind(config.owner_pubkey.0.as_bytes().as_slice())
        .bind(&raw)
        .bind(config.updated_at)
        .execute(&mut *tx)
        .await
        .map_err(map_unique_conflict)?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_latest_guild_config(
        &self,
        guild_id: &GuildId,
    ) -> Result<Option<GuildConfig>, NodeError> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_signed_blob FROM guild_configs
            WHERE guild_id = ?1
            ORDER BY version DESC
            LIMIT 1
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some((raw,)) => {
                let cfg: GuildConfig = postcard::from_bytes(&raw).map_err(|e| {
                    NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                Ok(Some(cfg))
            }
            None => Ok(None),
        }
    }

    pub async fn get_guild_config_history(
        &self,
        guild_id: &GuildId,
        after_version: u64,
    ) -> Result<Vec<GuildConfig>, NodeError> {
        let after_i64 = i64::try_from(after_version).unwrap_or(i64::MAX);
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_signed_blob FROM guild_configs
            WHERE guild_id = ?1 AND version > ?2
            ORDER BY version ASC
            LIMIT 256
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(after_i64)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for (raw,) in rows {
            let cfg: GuildConfig = postcard::from_bytes(&raw).map_err(|e| {
                NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?;
            out.push(cfg);
        }
        Ok(out)
    }

    pub async fn count_guilds(&self) -> Result<u64, NodeError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT guild_id) FROM guild_configs")
            .fetch_one(&self.pool)
            .await?;
        Ok(count.max(0) as u64)
    }

    // -------------------------------------------------------------------------
    // Blind Envelopes (strict sequential numbering + immutable hash chain + physical wipe)
    // -------------------------------------------------------------------------

    /// Atomically appends an envelope to a guild's timeline, assigning the next monotonic `seq`
    /// and chaining `prev_hash` to the previous envelope's immutable `envelope_hash` (survives tombstones!).
    pub async fn append_envelope(&self, mut env: Envelope) -> Result<Envelope, NodeError> {
        let epoch_i64 = u64_to_i64(env.mls_epoch, "envelope.mls_epoch")?;
        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, &env.sender_pubkey).await?;

        let prev: Option<(i64, Vec<u8>)> = sqlx::query_as(
            r#"
            SELECT seq, envelope_hash FROM envelopes
            WHERE guild_id = ?1
            ORDER BY seq DESC
            LIMIT 1
            "#,
        )
        .bind(env.guild_id.0.as_bytes().as_slice())
        .fetch_optional(&mut *tx)
        .await?;

        let (next_seq, prev_hash) = match prev {
            Some((last_seq, last_hash_bytes)) => {
                let next = (last_seq as u64)
                    .checked_add(1)
                    .ok_or_else(|| NodeError::Conflict("envelope seq overflow".into()))?;
                (next, bytes_to_hash32(&last_hash_bytes)?)
            }
            None => (1u64, Hash32::ZERO),
        };

        env.seq = next_seq;
        env.prev_hash = prev_hash;
        let seq_i64 = u64_to_i64(env.seq, "envelope.seq")?;
        let env_hash = env.envelope_hash()?;

        sqlx::query(
            r#"
            INSERT INTO envelopes (
                guild_id, seq, msg_id, prev_hash, envelope_hash, sender_pubkey,
                mls_epoch, kind, ciphertext, created_at, expires_at, is_tombstone
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0)
            "#,
        )
        .bind(env.guild_id.0.as_bytes().as_slice())
        .bind(seq_i64)
        .bind(env.msg_id.0.as_bytes().as_slice())
        .bind(env.prev_hash.as_bytes().as_slice())
        .bind(env_hash.as_bytes().as_slice())
        .bind(env.sender_pubkey.0.as_bytes().as_slice())
        .bind(epoch_i64)
        .bind(envelope_kind_to_i64(env.kind))
        .bind(&env.ciphertext)
        .bind(env.created_at)
        .bind(env.expires_at)
        .execute(&mut *tx)
        .await
        .map_err(map_unique_conflict)?;

        tx.commit().await?;
        Ok(env)
    }

    pub async fn fetch_envelopes(
        &self,
        guild_id: &GuildId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Envelope>, NodeError> {
        let after_i64 = i64::try_from(after_seq).unwrap_or(i64::MAX);
        let clamped_limit = i64::from(limit.clamp(1, 500));
        let rows = sqlx::query(
            r#"
            SELECT guild_id, seq, msg_id, prev_hash, sender_pubkey, mls_epoch, kind, ciphertext, created_at, expires_at
            FROM envelopes
            WHERE guild_id = ?1 AND seq > ?2
            ORDER BY seq ASC
            LIMIT ?3
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(after_i64)
        .bind(clamped_limit)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(row_to_envelope).collect()
    }

    pub async fn get_envelope_by_msg_id(
        &self,
        guild_id: &GuildId,
        msg_id: &MessageId,
    ) -> Result<Option<Envelope>, NodeError> {
        let row = sqlx::query(
            r#"
            SELECT guild_id, seq, msg_id, prev_hash, sender_pubkey, mls_epoch, kind, ciphertext, created_at, expires_at
            FROM envelopes
            WHERE guild_id = ?1 AND msg_id = ?2
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;

        row.map(row_to_envelope).transpose()
    }

    /// Physically shreds ciphertexts of all expired TTL envelopes while preserving `envelope_hash`
    /// so the guild's hash chain remains unbroken, and clears `expires_at = NULL` so tombstones
    /// are no longer repeatedly filtered as expired rows!
    pub async fn purge_expired_envelopes(&self, now: i64) -> Result<u64, NodeError> {
        let empty: &[u8] = &[];
        let res = sqlx::query(
            r#"
            UPDATE envelopes
            SET ciphertext = ?1,
                kind = ?2,
                is_tombstone = 1,
                expires_at = NULL,
                deleted_at = ?3
            WHERE expires_at IS NOT NULL AND expires_at <= ?3 AND is_tombstone = 0
            "#,
        )
        .bind(empty)
        .bind(envelope_kind_to_i64(EnvelopeKind::Tombstone))
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Physically wipes the envelope's ciphertext in SQLite and converts it to a `Tombstone` marker,
    /// while preserving `envelope_hash` so subsequent envelopes maintain a valid hash chain.
    pub async fn tombstone_envelope(
        &self,
        guild_id: &GuildId,
        msg_id: &MessageId,
        deleted_by: &RuneId,
        deleted_at: i64,
    ) -> Result<bool, NodeError> {
        let empty: &[u8] = &[];
        let res = sqlx::query(
            r#"
            UPDATE envelopes
            SET ciphertext = ?1,
                kind = ?2,
                is_tombstone = 1,
                deleted_by = ?3,
                deleted_at = ?4
            WHERE guild_id = ?5 AND msg_id = ?6
            "#,
        )
        .bind(empty)
        .bind(envelope_kind_to_i64(EnvelopeKind::Tombstone))
        .bind(deleted_by.0.as_bytes().as_slice())
        .bind(deleted_at)
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;

        Ok(res.rows_affected() > 0)
    }

    // -------------------------------------------------------------------------
    // History Segments (Layer 2 sharding index)
    // -------------------------------------------------------------------------

    pub async fn put_history_segment(&self, seg: &HistorySegmentMeta) -> Result<(), NodeError> {
        let seg_idx = u64_to_i64(seg.segment_idx, "segment_idx")?;
        let seq_from = u64_to_i64(seg.seq_from, "seq_from")?;
        let seq_to = u64_to_i64(seg.seq_to, "seq_to")?;
        let loc_json = serde_json::to_string(&seg.locations)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO history_segments
                (guild_id, segment_idx, seq_from, seq_to, segment_hash, locations_json)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
        )
        .bind(seg.guild_id.0.as_bytes().as_slice())
        .bind(seg_idx)
        .bind(seq_from)
        .bind(seq_to)
        .bind(seg.segment_hash.as_bytes().as_slice())
        .bind(loc_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_history_segments(
        &self,
        guild_id: &GuildId,
    ) -> Result<Vec<HistorySegmentMeta>, NodeError> {
        let rows = sqlx::query(
            r#"
            SELECT guild_id, segment_idx, seq_from, seq_to, segment_hash, locations_json
            FROM history_segments
            WHERE guild_id = ?1
            ORDER BY segment_idx ASC
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let gid = GuildId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("guild_id")?)?);
            let seg_idx = row.try_get::<i64, _>("segment_idx")? as u64;
            let seq_from = row.try_get::<i64, _>("seq_from")? as u64;
            let seq_to = row.try_get::<i64, _>("seq_to")? as u64;
            let seg_hash = bytes_to_hash32(&row.try_get::<Vec<u8>, _>("segment_hash")?)?;
            let loc_json: String = row.try_get("locations_json")?;
            let locations = serde_json::from_str(&loc_json).map_err(|e| {
                NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?;
            out.push(HistorySegmentMeta {
                guild_id: gid,
                segment_idx: seg_idx,
                seq_from,
                seq_to,
                segment_hash: seg_hash,
                locations,
            });
        }
        Ok(out)
    }

    // -------------------------------------------------------------------------
    // MLS GroupInfo & single-use KeyPackages
    // -------------------------------------------------------------------------

    pub async fn put_mls_group_info(
        &self,
        guild_id: &GuildId,
        epoch: u64,
        raw_group_info: &[u8],
        now: i64,
    ) -> Result<(), NodeError> {
        self.put_mls_group_info_checked(guild_id, epoch, raw_group_info, false, now)
            .await
    }

    /// Atomically updates `mls_group_info` inside `BEGIN IMMEDIATE`.
    /// When `require_strict_plus_one == true` (e.g. Public External Commit joiners), atomically
    /// verifies `epoch == current_epoch + 1` to eliminate TOCTOU races and `u64::MAX` epoch poisoning!
    pub async fn put_mls_group_info_checked(
        &self,
        guild_id: &GuildId,
        epoch: u64,
        raw_group_info: &[u8],
        require_strict_plus_one: bool,
        now: i64,
    ) -> Result<(), NodeError> {
        let epoch_i64 = u64_to_i64(epoch, "mls_group_info.epoch")?;
        let mut tx = self.begin_immediate().await?;
        let current: Option<(i64,)> = sqlx::query_as(
            "SELECT epoch FROM mls_group_info WHERE guild_id = ?1",
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_optional(&mut *tx)
        .await?;

        if let Some((cur_i64,)) = current {
            let cur_epoch = cur_i64.max(0) as u64;
            if require_strict_plus_one {
                if epoch != cur_epoch.saturating_add(1) {
                    return Err(NodeError::Forbidden(
                        "public External Commit GroupInfo must advance epoch by +1".into(),
                    ));
                }
            } else if epoch < cur_epoch {
                tx.commit().await?;
                return Ok(());
            }
        }

        sqlx::query(
            r#"
            INSERT INTO mls_group_info (guild_id, epoch, raw_group_info, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(guild_id) DO UPDATE SET
                epoch = excluded.epoch,
                raw_group_info = excluded.raw_group_info,
                updated_at = excluded.updated_at
            WHERE excluded.epoch >= mls_group_info.epoch
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(epoch_i64)
        .bind(raw_group_info)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_mls_group_info(
        &self,
        guild_id: &GuildId,
    ) -> Result<Option<(u64, Vec<u8>)>, NodeError> {
        let row: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT epoch, raw_group_info FROM mls_group_info WHERE guild_id = ?1",
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(e, b)| (e as u64, b)))
    }

    pub async fn add_key_package(
        &self,
        rune_id: &RuneId,
        device_id: &[u8; 32],
        raw_key_package: &[u8],
        now: i64,
    ) -> Result<(), NodeError> {
        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, rune_id).await?;
        sqlx::query(
            r#"
            INSERT INTO key_packages (rune_id, device_id, raw_key_package, uploaded_at, consumed)
            VALUES (?1, ?2, ?3, ?4, 0)
            "#,
        )
        .bind(rune_id.0.as_bytes().as_slice())
        .bind(device_id.as_slice())
        .bind(raw_key_package)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Atomically claims and marks one unconsumed `KeyPackage` for `rune_id`.
    pub async fn claim_key_package(&self, rune_id: &RuneId) -> Result<Option<Vec<u8>>, NodeError> {
        self.claim_key_package_for_device(rune_id, None).await
    }

    /// Atomically claims and marks one unconsumed `KeyPackage` for `rune_id`, optionally filtered
    /// to a specific `device_id` (for multi-device MLS group onboarding).
    pub async fn claim_key_package_for_device(
        &self,
        rune_id: &RuneId,
        device_id: Option<&[u8; 32]>,
    ) -> Result<Option<Vec<u8>>, NodeError> {
        let mut tx = self.begin_immediate().await?;
        let row: Option<(i64, Vec<u8>)> = if let Some(dev_id) = device_id {
            sqlx::query_as(
                r#"
                SELECT id, raw_key_package FROM key_packages
                WHERE rune_id = ?1 AND device_id = ?2 AND consumed = 0
                ORDER BY id DESC
                LIMIT 1
                "#,
            )
            .bind(rune_id.0.as_bytes().as_slice())
            .bind(dev_id.as_slice())
            .fetch_optional(&mut *tx)
            .await?
        } else {
            sqlx::query_as(
                r#"
                SELECT id, raw_key_package FROM key_packages
                WHERE rune_id = ?1 AND consumed = 0
                ORDER BY id ASC
                LIMIT 1
                "#,
            )
            .bind(rune_id.0.as_bytes().as_slice())
            .fetch_optional(&mut *tx)
            .await?
        };

        let Some((id, raw)) = row else {
            tx.commit().await?;
            return Ok(None);
        };

        sqlx::query("UPDATE key_packages SET consumed = 1 WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(raw))
    }

    // -------------------------------------------------------------------------
    // Encrypted Blobs (Serialized quota enforcement + TTL/FIFO eviction without touching text)
    // -------------------------------------------------------------------------

    /// Stores an encrypted blob subject to node limits (`max_stored_blob_bytes`, guild quota, total disk cap).
    /// Serialized via `blob_write_lock` + `BEGIN IMMEDIATE` so concurrent uploads cannot race past quotas.
    pub async fn store_blob(
        &self,
        cfg: &NodeConfig,
        guild_id: &GuildId,
        uploader: &RuneId,
        blob_id: &BlobId,
        ciphertext: &[u8],
        now: i64,
    ) -> Result<(), NodeError> {
        let size = ciphertext.len() as u64;
        let size_i64 = u64_to_i64(size, "blob.size_bytes")?;
        let is_owner = cfg.is_owner(uploader);

        if !is_owner && size > cfg.storage.max_stored_blob_bytes.as_bytes() {
            return Err(NodeError::BlobTooLarge {
                size,
                max_allowed: cfg.storage.max_stored_blob_bytes.as_bytes(),
            });
        }
        if size > cfg.limits.max_disk_bytes.as_bytes() {
            return Err(NodeError::BlobTooLarge {
                size,
                max_allowed: cfg.limits.max_disk_bytes.as_bytes(),
            });
        }

        // Verify BLAKE3 integrity AND write blob to disk on a blocking thread BEFORE opening
        // `BEGIN IMMEDIATE`, so slow disk I/O / `fsync` never stalls Tokio workers or causes SQLITE_BUSY!
        let bid_copy = *blob_id;
        let data_vec = ciphertext.to_vec();
        let blobs_for_write = self.blobs.clone();
        let existed_before = tokio::task::spawn_blocking(move || -> Result<bool, NodeError> {
            if Hash32::blake3(&data_vec) != bid_copy.0 {
                return Err(NodeError::BlobHashMismatch);
            }
            let existed = blobs_for_write.exists(&bid_copy);
            blobs_for_write.put(&bid_copy, &data_vec)?;
            Ok(existed)
        })
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))??;

        let _guard = self.blob_write_lock.lock().await;
        let mut unreferenced_to_delete: Vec<BlobId> = Vec::new();

        let tx_res: Result<(), NodeError> = (async {
            let mut tx = self.begin_immediate().await?;
            Self::ensure_not_tombstoned_tx(&mut tx, uploader).await?;

            // 1. Evict expired unpinned blobs.
            let expired: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
                r#"
                SELECT blob_id, guild_id FROM blobs
                WHERE is_pinned = 0 AND expires_at IS NOT NULL AND expires_at <= ?1
                "#,
            )
            .bind(now)
            .fetch_all(&mut *tx)
            .await?;
            for (bid_b, gid_b) in expired {
                let bid = BlobId(bytes_to_hash32(&bid_b)?);
                let gid = GuildId(bytes_to_pk(&gid_b)?);
                if delete_blob_row_tx(&mut tx, &gid, &bid).await? {
                    unreferenced_to_delete.push(bid);
                }
            }

            // 2. Enforce per-guild blob quota for non-owners (FIFO eviction within guild).
            let already_in_guild: bool = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM blobs WHERE blob_id = ?1 AND guild_id = ?2",
            )
            .bind(blob_id.0.as_bytes().as_slice())
            .bind(guild_id.0.as_bytes().as_slice())
            .fetch_one(&mut *tx)
            .await?
                > 0;

            let already_on_disk: bool =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM blobs WHERE blob_id = ?1")
                    .bind(blob_id.0.as_bytes().as_slice())
                    .fetch_one(&mut *tx)
                    .await?
                    > 0;

            let added_guild_bytes = if already_in_guild { 0 } else { size };
            let added_disk_bytes = if already_on_disk { 0 } else { size };

            if !is_owner && added_guild_bytes > 0 {
                let max_guild_bytes = cfg.storage.max_guild_blobs_mb.saturating_mul(1024 * 1024);
                if added_guild_bytes > max_guild_bytes {
                    return Err(NodeError::QuotaExceeded(format!(
                        "blob size {size} exceeds guild blob quota {max_guild_bytes}"
                    )));
                }
                loop {
                    let used: i64 = sqlx::query_scalar(
                        "SELECT COALESCE(SUM(size_bytes), 0) FROM blobs WHERE guild_id = ?1",
                    )
                    .bind(guild_id.0.as_bytes().as_slice())
                    .fetch_one(&mut *tx)
                    .await?;
                    if (used.max(0) as u64).saturating_add(added_guild_bytes) <= max_guild_bytes {
                        break;
                    }
                    let oldest: Option<(Vec<u8>,)> = sqlx::query_as(
                        r#"
                        SELECT blob_id FROM blobs
                        WHERE guild_id = ?1 AND is_pinned = 0
                        ORDER BY created_at ASC, rowid ASC
                        LIMIT 1
                        "#,
                    )
                    .bind(guild_id.0.as_bytes().as_slice())
                    .fetch_optional(&mut *tx)
                    .await?;
                    match oldest {
                        Some((bid_b,)) => {
                            let bid = BlobId(bytes_to_hash32(&bid_b)?);
                            if delete_blob_row_tx(&mut tx, guild_id, &bid).await? {
                                unreferenced_to_delete.push(bid);
                            }
                        }
                        None => {
                            return Err(NodeError::QuotaExceeded(
                                "guild blob quota exhausted by pinned blobs".into(),
                            ));
                        }
                    }
                }
            }

            // 3. Enforce global disk cap (distinct blobs + vaults + envelopes + mailboxes) via FIFO eviction of unpinned blobs.
            let max_disk = cfg.limits.max_disk_bytes.as_bytes();
            if added_disk_bytes > 0 {
                loop {
                    let used = total_tracked_disk_bytes_tx(&mut tx).await?;
                    if used.saturating_add(added_disk_bytes) <= max_disk {
                        break;
                    }
                    let oldest: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
                        r#"
                        SELECT blob_id, guild_id FROM blobs
                        WHERE is_pinned = 0
                        ORDER BY created_at ASC, rowid ASC
                        LIMIT 1
                        "#,
                    )
                    .fetch_optional(&mut *tx)
                    .await?;
                    match oldest {
                        Some((bid_b, gid_b)) => {
                            let bid = BlobId(bytes_to_hash32(&bid_b)?);
                            let gid = GuildId(bytes_to_pk(&gid_b)?);
                            if delete_blob_row_tx(&mut tx, &gid, &bid).await? {
                                unreferenced_to_delete.push(bid);
                            }
                        }
                        None => {
                            return Err(NodeError::QuotaExceeded(
                                "node global disk cap exhausted by pinned blobs/vaults".into(),
                            ));
                        }
                    }
                }
            }

            let expires_at = if is_owner || cfg.storage.blob_ttl_days == 0 {
                None
            } else {
                Some(now.saturating_add(i64::from(cfg.storage.blob_ttl_days) * 86_400))
            };

            sqlx::query(
                r#"
                INSERT INTO blobs (blob_id, guild_id, uploader_pubkey, size_bytes, is_pinned, created_at, expires_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(blob_id, guild_id) DO UPDATE SET
                    is_pinned = MAX(blobs.is_pinned, excluded.is_pinned),
                    expires_at = CASE
                        WHEN excluded.expires_at IS NULL THEN NULL
                        WHEN blobs.expires_at IS NULL THEN NULL
                        ELSE MAX(blobs.expires_at, excluded.expires_at)
                    END
                "#,
            )
            .bind(blob_id.0.as_bytes().as_slice())
            .bind(guild_id.0.as_bytes().as_slice())
            .bind(uploader.0.as_bytes().as_slice())
            .bind(size_i64)
            .bind(i64::from(is_owner))
            .bind(now)
            .bind(expires_at)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok(())
        })
        .await;

        if let Err(err) = tx_res {
            if !existed_before {
                let blobs = self.blobs.clone();
                let bid = *blob_id;
                let _ = tokio::task::spawn_blocking(move || blobs.delete(&bid)).await;
            }
            return Err(err);
        }

        // Delete unreferenced evicted blob files on a blocking thread AFTER commit succeeds.
        if !unreferenced_to_delete.is_empty() {
            let blobs = self.blobs.clone();
            let keep_bid = *blob_id;
            let _ = tokio::task::spawn_blocking(move || {
                for evicted_id in unreferenced_to_delete {
                    if evicted_id != keep_bid {
                        let _ = blobs.delete(&evicted_id);
                    }
                }
            })
            .await;
        }

        Ok(())
    }

    /// Returns all `GuildId`s currently referencing `blob_id` (used for guild membership/ban IDOR checks).
    pub async fn list_blob_guilds(&self, blob_id: &BlobId) -> Result<Vec<GuildId>, NodeError> {
        let rows: Vec<(Vec<u8>,)> =
            sqlx::query_as("SELECT guild_id FROM blobs WHERE blob_id = ?1")
                .bind(blob_id.0.as_bytes().as_slice())
                .fetch_all(&self.pool)
                .await?;
        let mut out = Vec::with_capacity(rows.len());
        for (gid_b,) in rows {
            out.push(GuildId(bytes_to_pk(&gid_b)?));
        }
        Ok(out)
    }

    pub async fn load_blob(&self, blob_id: &BlobId) -> Result<Vec<u8>, NodeError> {
        let blobs = self.blobs.clone();
        let bid = *blob_id;
        tokio::task::spawn_blocking(move || blobs.get(&bid))
            .await
            .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?
    }

    pub async fn load_blob_chunk(
        &self,
        blob_id: &BlobId,
        offset: u64,
        len: usize,
    ) -> Result<(u64, Vec<u8>), NodeError> {
        let blobs = self.blobs.clone();
        let bid = *blob_id;
        tokio::task::spawn_blocking(move || blobs.read_chunk(&bid, offset, len))
            .await
            .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))?
    }

    /// Deletes a guild's reference to `blob_id` and removes the file from disk only if unreferenced.
    pub async fn delete_guild_blob(
        &self,
        guild_id: &GuildId,
        blob_id: &BlobId,
    ) -> Result<bool, NodeError> {
        let _guard = self.blob_write_lock.lock().await;
        let mut tx = self.begin_immediate().await?;
        let res = sqlx::query("DELETE FROM blobs WHERE blob_id = ?1 AND guild_id = ?2")
            .bind(blob_id.0.as_bytes().as_slice())
            .bind(guild_id.0.as_bytes().as_slice())
            .execute(&mut *tx)
            .await?;
        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE blob_id = ?1")
            .bind(blob_id.0.as_bytes().as_slice())
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;

        if remaining == 0 {
            let blobs = self.blobs.clone();
            let bid = *blob_id;
            tokio::task::spawn_blocking(move || blobs.delete(&bid))
                .await
                .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))??;
        }
        Ok(res.rows_affected() > 0)
    }

    pub async fn evict_expired_blobs(&self, now: i64) -> Result<u64, NodeError> {
        let _guard = self.blob_write_lock.lock().await;
        let mut tx = self.begin_immediate().await?;
        let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            r#"
            SELECT blob_id, guild_id FROM blobs
            WHERE is_pinned = 0 AND expires_at IS NOT NULL AND expires_at <= ?1
            "#,
        )
        .bind(now)
        .fetch_all(&mut *tx)
        .await?;

        let mut evicted_count = 0u64;
        let mut files_to_delete = Vec::new();
        for (bid_bytes, gid_bytes) in rows {
            let bid = BlobId(bytes_to_hash32(&bid_bytes)?);
            let gid = GuildId(bytes_to_pk(&gid_bytes)?);
            evicted_count += 1;
            if delete_blob_row_tx(&mut tx, &gid, &bid).await? {
                files_to_delete.push(bid);
            }
        }
        tx.commit().await?;

        if !files_to_delete.is_empty() {
            let blobs = self.blobs.clone();
            let _ = tokio::task::spawn_blocking(move || {
                for bid in files_to_delete {
                    let _ = blobs.delete(&bid);
                }
            })
            .await;
        }
        Ok(evicted_count)
    }

    // -------------------------------------------------------------------------
    // Blind Mailboxes (offline Common DMs)
    // -------------------------------------------------------------------------

    pub async fn append_mailbox_message(
        &self,
        recipient: &RuneId,
        msg_id: &MessageId,
        sender: &RuneId,
        ciphertext: &[u8],
        now: i64,
    ) -> Result<u64, NodeError> {
        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, recipient).await?;
        Self::ensure_not_tombstoned_tx(&mut tx, sender).await?;

        // Strictly monotonic sequence counter that NEVER resets to 1 after `purge_mailbox`!
        let counter_seq: Option<i64> = sqlx::query_scalar(
            "SELECT last_seq FROM mailbox_seq_counters WHERE recipient_pubkey = ?1",
        )
        .bind(recipient.0.as_bytes().as_slice())
        .fetch_optional(&mut *tx)
        .await?;

        let existing_max: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(seq) FROM mailboxes WHERE recipient_pubkey = ?1",
        )
        .bind(recipient.0.as_bytes().as_slice())
        .fetch_one(&mut *tx)
        .await?;

        let base_seq = counter_seq
            .unwrap_or(0)
            .max(existing_max.unwrap_or(0))
            .max(0) as u64;
        let next_seq = base_seq
            .checked_add(1)
            .ok_or_else(|| NodeError::Conflict("mailbox seq overflow".into()))?;
        let next_seq_i64 = u64_to_i64(next_seq, "mailbox.seq")?;

        sqlx::query(
            r#"
            INSERT INTO mailboxes (recipient_pubkey, seq, msg_id, sender_pubkey, ciphertext, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
        )
        .bind(recipient.0.as_bytes().as_slice())
        .bind(next_seq_i64)
        .bind(msg_id.0.as_bytes().as_slice())
        .bind(sender.0.as_bytes().as_slice())
        .bind(ciphertext)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_unique_conflict)?;

        sqlx::query(
            r#"
            INSERT INTO mailbox_seq_counters (recipient_pubkey, last_seq)
            VALUES (?1, ?2)
            ON CONFLICT(recipient_pubkey) DO UPDATE SET
                last_seq = MAX(mailbox_seq_counters.last_seq, excluded.last_seq)
            "#,
        )
        .bind(recipient.0.as_bytes().as_slice())
        .bind(next_seq_i64)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(next_seq)
    }

    pub async fn fetch_mailbox_messages(
        &self,
        recipient: &RuneId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<MailboxEntry>, NodeError> {
        let after_i64 = i64::try_from(after_seq).unwrap_or(i64::MAX);
        let clamped_limit = i64::from(limit.clamp(1, 500));
        let rows = sqlx::query(
            r#"
            SELECT recipient_pubkey, seq, msg_id, sender_pubkey, ciphertext, created_at
            FROM mailboxes
            WHERE recipient_pubkey = ?1 AND seq > ?2
            ORDER BY seq ASC
            LIMIT ?3
            "#,
        )
        .bind(recipient.0.as_bytes().as_slice())
        .bind(after_i64)
        .bind(clamped_limit)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(MailboxEntry {
                recipient_pubkey: RuneId(bytes_to_pk(
                    &row.try_get::<Vec<u8>, _>("recipient_pubkey")?,
                )?),
                seq: row.try_get::<i64, _>("seq")? as u64,
                msg_id: bytes_to_msg_id(&row.try_get::<Vec<u8>, _>("msg_id")?)?,
                sender_pubkey: RuneId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("sender_pubkey")?)?),
                ciphertext: row.try_get("ciphertext")?,
                created_at: row.try_get("created_at")?,
            });
        }
        Ok(out)
    }

    pub async fn purge_mailbox(&self, recipient: &RuneId) -> Result<u64, NodeError> {
        let mut tx = self.begin_immediate().await?;
        // Atomically snapshot `MAX(seq)` into `mailbox_seq_counters` BEFORE deleting rows so
        // upgraded DBs or concurrent purges NEVER reset `mailboxes.seq` back to 1!
        sqlx::query(
            r#"
            INSERT INTO mailbox_seq_counters (recipient_pubkey, last_seq)
            SELECT ?1, COALESCE(MAX(seq), 0)
            FROM mailboxes
            WHERE recipient_pubkey = ?1
            ON CONFLICT(recipient_pubkey) DO UPDATE SET
                last_seq = MAX(mailbox_seq_counters.last_seq, excluded.last_seq)
            "#,
        )
        .bind(recipient.0.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
        let res = sqlx::query("DELETE FROM mailboxes WHERE recipient_pubkey = ?1")
            .bind(recipient.0.as_bytes().as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(res.rows_affected())
    }

    // -------------------------------------------------------------------------
    // Encrypted Profile Vaults (size-capped, monotonic version, TTL for non-owners)
    // -------------------------------------------------------------------------

    pub async fn put_vault(
        &self,
        cfg: &NodeConfig,
        blob: &ProfileVaultBlob,
        now: i64,
    ) -> Result<(), NodeError> {
        let version_i64 = u64_to_i64(blob.version, "vault.version")?;
        let raw = postcard::to_allocvec(blob)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let size = raw.len() as u64;
        let size_i64 = u64_to_i64(size, "vault.size_bytes")?;
        let is_owner = cfg.is_owner(&blob.owner_pubkey);

        let max_bytes = cfg.storage.max_vault_size_kb.saturating_mul(1024);
        if !is_owner && size > max_bytes {
            return Err(NodeError::BlobTooLarge {
                size,
                max_allowed: max_bytes,
            });
        }

        let expires_at = if is_owner || cfg.storage.public_vault_ttl_days == 0 {
            None
        } else {
            Some(now.saturating_add(i64::from(cfg.storage.public_vault_ttl_days) * 86_400))
        };

        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, &blob.owner_pubkey).await?;

        let existing: Option<(i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT version, size_bytes, raw_blob FROM vaults WHERE owner_pubkey = ?1",
        )
        .bind(blob.owner_pubkey.0.as_bytes().as_slice())
        .fetch_optional(&mut *tx)
        .await?;

        let prev_size = if let Some((prev_ver, prev_sz, prev_raw)) = existing {
            if version_i64 < prev_ver {
                return Err(NodeError::Conflict(format!(
                    "vault downgrade rejected: incoming version {} < stored version {}",
                    blob.version, prev_ver
                )));
            }
            if version_i64 == prev_ver && prev_raw != raw {
                return Err(NodeError::Conflict(format!(
                    "vault same-version overwrite rejected: version {} already exists with different payload",
                    blob.version
                )));
            }
            prev_sz.max(0) as u64
        } else {
            0
        };

        let total_used = total_tracked_disk_bytes_tx(&mut tx).await?;
        let projected = total_used.saturating_sub(prev_size).saturating_add(size);
        if projected > cfg.limits.max_disk_bytes.as_bytes() {
            return Err(NodeError::QuotaExceeded(
                "vault upload would exceed node global disk cap".into(),
            ));
        }

        sqlx::query(
            r#"
            INSERT INTO vaults (owner_pubkey, version, raw_blob, size_bytes, updated_at, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(owner_pubkey) DO UPDATE SET
                version = excluded.version,
                raw_blob = excluded.raw_blob,
                size_bytes = excluded.size_bytes,
                updated_at = excluded.updated_at,
                expires_at = excluded.expires_at
            "#,
        )
        .bind(blob.owner_pubkey.0.as_bytes().as_slice())
        .bind(version_i64)
        .bind(&raw)
        .bind(size_i64)
        .bind(blob.updated_at)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_vault(&self, owner: &RuneId) -> Result<Option<ProfileVaultBlob>, NodeError> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT raw_blob FROM vaults WHERE owner_pubkey = ?1")
                .bind(owner.0.as_bytes().as_slice())
                .fetch_optional(&self.pool)
                .await?;

        match row {
            Some((raw,)) => {
                let blob: ProfileVaultBlob = postcard::from_bytes(&raw).map_err(|e| {
                    NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                Ok(Some(blob))
            }
            None => Ok(None),
        }
    }

    pub async fn delete_vault(&self, owner: &RuneId) -> Result<bool, NodeError> {
        let res = sqlx::query("DELETE FROM vaults WHERE owner_pubkey = ?1")
            .bind(owner.0.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn evict_expired_vaults(&self, now: i64) -> Result<u64, NodeError> {
        let res = sqlx::query("DELETE FROM vaults WHERE expires_at IS NOT NULL AND expires_at <= ?1")
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    // -------------------------------------------------------------------------
    // Account Tombstones (atomic wipe of vault + mailbox + key_packages)
    // -------------------------------------------------------------------------

    /// Records a verified `AccountTombstone` and atomically purges the user's vault, mailbox,
    /// and unconsumed MLS key packages in the same transaction.
    pub async fn record_account_tombstone(
        &self,
        tombstone: &AccountTombstone,
    ) -> Result<(), NodeError> {
        let raw = postcard::to_allocvec(tombstone)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let pk = tombstone.identity_pubkey.0.as_bytes().as_slice();

        let mut tx = self.begin_immediate().await?;
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO account_tombstones (identity_pubkey, deleted_at, raw_tombstone)
            VALUES (?1, ?2, ?3)
            "#,
        )
        .bind(pk)
        .bind(tombstone.deleted_at)
        .bind(&raw)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM vaults WHERE owner_pubkey = ?1")
            .bind(pk)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM mailboxes WHERE recipient_pubkey = ?1")
            .bind(pk)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM key_packages WHERE rune_id = ?1")
            .bind(pk)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM user_profiles WHERE rune_id = ?1")
            .bind(pk)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM knock_requests WHERE applicant = ?1")
            .bind(pk)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Signed User Profile Cards (`UserProfileCard`)
    // -------------------------------------------------------------------------

    pub async fn put_user_profile(&self, card: &UserProfileCard) -> Result<(), NodeError> {
        let raw = postcard::to_allocvec(card)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let ver_i64 = u64_to_i64(card.version, "user_profile.version")?;
        let pk = card.rune_id.0.as_bytes().as_slice();

        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, &card.rune_id).await?;

        let existing_ver: Option<i64> =
            sqlx::query_scalar("SELECT version FROM user_profiles WHERE rune_id = ?1")
                .bind(pk)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(prev) = existing_ver
            && ver_i64 <= prev
        {
            return Err(NodeError::Conflict(format!(
                "profile version {} must exceed current version {prev}",
                card.version
            )));
        }

        sqlx::query(
            r#"
            INSERT INTO user_profiles (rune_id, version, raw_card, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(rune_id) DO UPDATE SET
                version = excluded.version,
                raw_card = excluded.raw_card,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(pk)
        .bind(ver_i64)
        .bind(&raw)
        .bind(card.updated_at)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_user_profile(
        &self,
        rune_id: &RuneId,
    ) -> Result<Option<UserProfileCard>, NodeError> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT raw_card FROM user_profiles WHERE rune_id = ?1")
                .bind(rune_id.0.as_bytes().as_slice())
                .fetch_optional(&self.pool)
                .await?;
        match row {
            Some((raw,)) => Ok(Some(postcard::from_bytes(&raw).map_err(|e| {
                NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?)),
            None => Ok(None),
        }
    }

    // -------------------------------------------------------------------------
    // Knock Join Requests (`JoinPolicy::Knock`)
    // -------------------------------------------------------------------------

    pub async fn put_knock_request(&self, req: &KnockRequest) -> Result<(), NodeError> {
        let raw = postcard::to_allocvec(req)
            .map_err(|e| NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let mut tx = self.begin_immediate().await?;
        Self::ensure_not_tombstoned_tx(&mut tx, &req.applicant).await?;
        sqlx::query(
            r#"
            INSERT INTO knock_requests (guild_id, applicant, raw_request, created_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(guild_id, applicant) DO UPDATE SET
                raw_request = excluded.raw_request,
                created_at = excluded.created_at
            "#,
        )
        .bind(req.guild_id.0.as_bytes().as_slice())
        .bind(req.applicant.0.as_bytes().as_slice())
        .bind(&raw)
        .bind(req.created_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_knock_requests(
        &self,
        guild_id: &GuildId,
    ) -> Result<Vec<KnockRequest>, NodeError> {
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_request FROM knock_requests
            WHERE guild_id = ?1
            ORDER BY created_at ASC
            LIMIT 200
            "#,
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for (raw,) in rows {
            out.push(postcard::from_bytes(&raw).map_err(|e| {
                NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?);
        }
        Ok(out)
    }

    pub async fn delete_knock_request(
        &self,
        guild_id: &GuildId,
        applicant: &RuneId,
    ) -> Result<bool, NodeError> {
        let res = sqlx::query(
            "DELETE FROM knock_requests WHERE guild_id = ?1 AND applicant = ?2",
        )
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(applicant.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    // -------------------------------------------------------------------------
    // Public Guild Discovery Catalog (`GET /v1/explore`)
    // -------------------------------------------------------------------------

    pub async fn list_explore_guilds(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        limit: u32,
    ) -> Result<Vec<ExploreGuildEntry>, NodeError> {
        let max_items = limit.clamp(1, 100) as usize;
        let q_lower = query
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let tag_lower = tag
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT gc.raw_signed_blob
            FROM guild_configs gc
            INNER JOIN (
                SELECT guild_id, MAX(version) AS max_ver
                FROM guild_configs
                GROUP BY guild_id
            ) latest ON gc.guild_id = latest.guild_id AND gc.version = latest.max_ver
            ORDER BY gc.updated_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::new();
        for (raw,) in rows {
            if out.len() >= max_items {
                break;
            }
            let Ok(cfg) = postcard::from_bytes::<GuildConfig>(&raw) else {
                continue;
            };
            if !matches!(cfg.join_policy, JoinPolicy::Public | JoinPolicy::Knock) {
                continue;
            }
            let Some(meta) = cfg.public_meta else {
                continue;
            };
            if let Some(ref t) = tag_lower
                && !meta.tags.iter().any(|x| x.to_lowercase() == *t)
            {
                continue;
            }
            if let Some(ref q) = q_lower {
                let in_name = meta.name.to_lowercase().contains(q);
                let in_desc = meta.description.to_lowercase().contains(q);
                let in_tags = meta.tags.iter().any(|x| x.to_lowercase().contains(q));
                if !in_name && !in_desc && !in_tags {
                    continue;
                }
            }
            out.push(ExploreGuildEntry {
                guild_id: cfg.guild_id,
                primary_node: cfg.primary_node,
                meta,
                join_policy: cfg.join_policy,
                member_count: cfg.member_roles.len().max(1) as u32,
                updated_at: cfg.updated_at,
            });
        }
        Ok(out)
    }

    pub async fn get_account_tombstone(
        &self,
        rune_id: &RuneId,
    ) -> Result<Option<AccountTombstone>, NodeError> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT raw_tombstone FROM account_tombstones WHERE identity_pubkey = ?1",
        )
        .bind(rune_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some((raw,)) => {
                let ts: AccountTombstone = postcard::from_bytes(&raw).map_err(|e| {
                    NodeError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
                })?;
                Ok(Some(ts))
            }
            None => Ok(None),
        }
    }

    // -------------------------------------------------------------------------
    // Gossip listings (Explore directory cache)
    // -------------------------------------------------------------------------

    pub async fn put_gossip_listing(
        &self,
        listing_id: &str,
        kind: &str,
        raw_listing: &[u8],
        expires_at: i64,
    ) -> Result<(), NodeError> {
        sqlx::query(
            r#"
            INSERT INTO gossip_listings (listing_id, kind, raw_listing, expires_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(listing_id) DO UPDATE SET
                kind = excluded.kind,
                raw_listing = excluded.raw_listing,
                expires_at = excluded.expires_at
            "#,
        )
        .bind(listing_id)
        .bind(kind)
        .bind(raw_listing)
        .bind(expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_active_gossip_listings(
        &self,
        kind: &str,
        now: i64,
    ) -> Result<Vec<Vec<u8>>, NodeError> {
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            "SELECT raw_listing FROM gossip_listings WHERE kind = ?1 AND expires_at > ?2",
        )
        .bind(kind)
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(b,)| b).collect())
    }

    pub async fn evict_expired_gossip(&self, now: i64) -> Result<u64, NodeError> {
        let res = sqlx::query("DELETE FROM gossip_listings WHERE expires_at <= ?1")
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    // -------------------------------------------------------------------------
    // Stats & Online consistent SQLite snapshot (`VACUUM INTO`)
    // -------------------------------------------------------------------------

    pub async fn stats(&self) -> Result<StorageStats, NodeError> {
        let guild_count = self.count_guilds().await?;
        let envelope_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM envelopes")
            .fetch_one(&self.pool)
            .await?;
        let blob_count: i64 =
            sqlx::query_scalar("SELECT COUNT(DISTINCT blob_id) FROM blobs")
                .fetch_one(&self.pool)
                .await?;
        let total_blob_bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM (SELECT DISTINCT blob_id, size_bytes FROM blobs)",
        )
        .fetch_one(&self.pool)
        .await?;
        let vault_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vaults")
            .fetch_one(&self.pool)
            .await?;
        let tombstone_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM account_tombstones")
            .fetch_one(&self.pool)
            .await?;

        Ok(StorageStats {
            guild_count,
            envelope_count: envelope_count.max(0) as u64,
            blob_count: blob_count.max(0) as u64,
            total_blob_bytes: total_blob_bytes.max(0) as u64,
            vault_count: vault_count.max(0) as u64,
            tombstone_count: tombstone_count.max(0) as u64,
        })
    }

    /// Creates an atomic, consistent online SQLite snapshot via `VACUUM INTO` (blind E2EE data).
    pub async fn create_snapshot(&self, dest_path: &Path) -> Result<(), NodeError> {
        if dest_path.is_dir() || dest_path.file_name().is_none() {
            return Err(NodeError::Config(
                "snapshot destination must be a file path, not a directory".into(),
            ));
        }
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp_path = dest_path.with_file_name(format!(".snapshot-{}.db.tmp", Uuid::new_v4()));
        let tmp_str = tmp_path
            .to_str()
            .ok_or_else(|| NodeError::Config("snapshot path must be valid UTF-8".into()))?;

        // Parameterized bind prevents SQL injection on destination paths.
        let res = sqlx::query("VACUUM INTO ?1")
            .bind(tmp_str)
            .execute(&self.pool)
            .await;

        if let Err(err) = res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
        }

        std::fs::rename(&tmp_path, dest_path)?;
        Ok(())
    }
}

/// Removes `(blob_id, guild_id)` row and returns `true` iff zero references to `blob_id` remain.
async fn delete_blob_row_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    guild_id: &GuildId,
    blob_id: &BlobId,
) -> Result<bool, NodeError> {
    sqlx::query("DELETE FROM blobs WHERE blob_id = ?1 AND guild_id = ?2")
        .bind(blob_id.0.as_bytes().as_slice())
        .bind(guild_id.0.as_bytes().as_slice())
        .execute(&mut **tx)
        .await?;
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE blob_id = ?1")
        .bind(blob_id.0.as_bytes().as_slice())
        .fetch_one(&mut **tx)
        .await?;
    Ok(remaining == 0)
}

async fn total_tracked_disk_bytes_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<u64, NodeError> {
    let blob_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM (SELECT DISTINCT blob_id, size_bytes FROM blobs)",
    )
    .fetch_one(&mut **tx)
    .await?;
    let vault_bytes: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes), 0) FROM vaults")
        .fetch_one(&mut **tx)
        .await?;
    let envelope_bytes: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(LENGTH(ciphertext)), 0) FROM envelopes")
            .fetch_one(&mut **tx)
            .await?;
    let mailbox_bytes: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(LENGTH(ciphertext)), 0) FROM mailboxes")
            .fetch_one(&mut **tx)
            .await?;
    Ok((blob_bytes.max(0) as u64)
        .saturating_add(vault_bytes.max(0) as u64)
        .saturating_add(envelope_bytes.max(0) as u64)
        .saturating_add(mailbox_bytes.max(0) as u64))
}

fn u64_to_i64(val: u64, field: &str) -> Result<i64, NodeError> {
    i64::try_from(val).map_err(|_| NodeError::Config(format!("{field} overflows signed 64-bit integer")))
}

fn row_to_envelope(row: sqlx::sqlite::SqliteRow) -> Result<Envelope, NodeError> {
    Ok(Envelope {
        guild_id: GuildId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("guild_id")?)?),
        seq: row.try_get::<i64, _>("seq")? as u64,
        msg_id: bytes_to_msg_id(&row.try_get::<Vec<u8>, _>("msg_id")?)?,
        prev_hash: bytes_to_hash32(&row.try_get::<Vec<u8>, _>("prev_hash")?)?,
        sender_pubkey: RuneId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("sender_pubkey")?)?),
        mls_epoch: row.try_get::<i64, _>("mls_epoch")? as u64,
        kind: i64_to_envelope_kind(row.try_get::<i64, _>("kind")?)?,
        ciphertext: row.try_get("ciphertext")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
    })
}

fn envelope_kind_to_i64(kind: EnvelopeKind) -> i64 {
    match kind {
        EnvelopeKind::MlsApplication => 0,
        EnvelopeKind::MlsCommit => 1,
        EnvelopeKind::MlsProposal => 2,
        EnvelopeKind::GuildConfigUpdate => 3,
        EnvelopeKind::Tombstone => 4,
    }
}

fn i64_to_envelope_kind(val: i64) -> Result<EnvelopeKind, NodeError> {
    match val {
        0 => Ok(EnvelopeKind::MlsApplication),
        1 => Ok(EnvelopeKind::MlsCommit),
        2 => Ok(EnvelopeKind::MlsProposal),
        3 => Ok(EnvelopeKind::GuildConfigUpdate),
        4 => Ok(EnvelopeKind::Tombstone),
        other => Err(NodeError::Config(format!("unknown envelope kind: {other}"))),
    }
}

fn bytes_to_pk(bytes: &[u8]) -> Result<PublicKeyBytes, NodeError> {
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| NodeError::Config("corrupted 32-byte pubkey in db".into()))?;
    Ok(PublicKeyBytes(arr))
}

fn bytes_to_hash32(bytes: &[u8]) -> Result<Hash32, NodeError> {
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| NodeError::Config("corrupted 32-byte hash in db".into()))?;
    Ok(Hash32(arr))
}

fn bytes_to_msg_id(bytes: &[u8]) -> Result<MessageId, NodeError> {
    let arr: [u8; 16] = bytes
        .try_into()
        .map_err(|_| NodeError::Config("corrupted 16-byte msg_id in db".into()))?;
    Ok(MessageId(Uuid::from_bytes(arr)))
}

fn map_unique_conflict(err: sqlx::Error) -> NodeError {
    if let sqlx::Error::Database(ref db_err) = err
        && db_err.is_unique_violation()
    {
        return NodeError::Conflict(db_err.message().to_string());
    }
    NodeError::Db(err)
}
