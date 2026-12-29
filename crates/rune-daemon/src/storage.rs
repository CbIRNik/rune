use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;
use rune_core::{
    CoreError,
    lock::{DeviceLockRecord, SecretLayerConfig},
    traits::Storage,
};
use rune_proto::{
    AccountTombstone, ChannelId, Envelope, GroupConfig, GroupId, GuildConfig, GuildId,
    HistorySegmentMeta, MessageId, PrivacyLevel, PublicKeyBytes, ReceiptStatus, RuneId,
    UserProfileCard, WipeTarget,
};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use uuid::Uuid;

use crate::error::DaemonError;

/// Raw row from `profiles` table (secrets remain DEK-encrypted at rest).
#[derive(Clone, Debug)]
pub struct StoredProfileRow {
    pub profile_id: Uuid,
    pub rune_id: RuneId,
    pub display_name: String,
    pub is_hidden: bool,
    pub biometric_enabled: bool,
    pub lock_record: DeviceLockRecord,
    pub secret_config: Option<SecretLayerConfig>,
    pub encrypted_secrets_nonce: [u8; 24],
    pub encrypted_secrets_ct: Vec<u8>,
    pub created_at: i64,
}

/// Encrypted message row stored in `messages` (`Common`/`Shadow`) or `secret_messages` (`Secret`).
#[derive(Clone, Debug)]
pub struct StoredEncryptedMessage {
    pub msg_id: MessageId,
    pub scope_id: String,
    pub channel_id: ChannelId,
    pub privacy_level: PrivacyLevel,
    pub sender_pubkey: RuneId,
    pub nonce: [u8; 24],
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
    pub edited_at: Option<i64>,
    pub is_deleted: bool,
    pub expires_at: Option<i64>,
}

/// Stored delivery / read receipt for a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReceipt {
    pub scope_id: String,
    pub msg_id: MessageId,
    pub by_pubkey: RuneId,
    pub status: ReceiptStatus,
    pub updated_at: i64,
}

/// Persisted offline-first Outbox item (never allowed for `SuperSecret`).
#[derive(Clone, Debug)]
pub struct StoredOutboxItem {
    pub msg_id: MessageId,
    pub scope_id: String,
    pub privacy_level: PrivacyLevel,
    pub recipient_pubkey: Option<RuneId>,
    /// Wire-ready encrypted payload (MLS ciphertext or Forward-Encrypted `SealedPeerPacket`).
    pub wire_payload: Vec<u8>,
    /// Optional local display copy (DEK-encrypted for Common/Shadow, SecretLayerKey-encrypted for Secret).
    pub local_copy_nonce: [u8; 24],
    pub local_copy_ct: Vec<u8>,
    pub created_at: i64,
    pub attempts: u32,
}

/// Local SQLite (`WAL + synchronous = FULL + foreign_keys = ON`) persistence for `rune-daemon`.
#[derive(Clone)]
pub struct DaemonStorage {
    pool: SqlitePool,
    db_path: PathBuf,
}

impl DaemonStorage {
    pub async fn open(db_path: &Path) -> Result<Self, DaemonError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }

        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .pragma("secure_delete", "ON")
            .pragma("cache_size", "-16000")
            .pragma("temp_store", "MEMORY")
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
        }

        let storage = Self {
            pool,
            db_path: db_path.to_path_buf(),
        };
        storage.init_schema().await?;
        Ok(storage)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Forces a full SQLite WAL checkpoint (`TRUNCATE`) before taking a pre-update DB snapshot.
    pub async fn checkpoint_wal(&self) -> Result<(), DaemonError> {
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn begin_immediate(&self) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>, DaemonError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    pub async fn verify_pragmas(&self) -> Result<(String, i64, i64, i64), DaemonError> {
        let jm: String = sqlx::query_scalar("PRAGMA journal_mode;")
            .fetch_one(&self.pool)
            .await?;
        let sync: i64 = sqlx::query_scalar("PRAGMA synchronous;")
            .fetch_one(&self.pool)
            .await?;
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys;")
            .fetch_one(&self.pool)
            .await?;
        let sd: i64 = sqlx::query_scalar("PRAGMA secure_delete;")
            .fetch_one(&self.pool)
            .await?;
        Ok((jm.to_ascii_lowercase(), sync, fk, sd))
    }

    async fn init_schema(&self) -> Result<(), DaemonError> {
        let stmts = [
            r#"
            CREATE TABLE IF NOT EXISTS profiles (
                profile_id              BLOB PRIMARY KEY,
                rune_id                 BLOB NOT NULL UNIQUE,
                display_name            TEXT NOT NULL,
                is_hidden               INTEGER NOT NULL DEFAULT 0,
                biometric_enabled       INTEGER NOT NULL DEFAULT 0,
                lock_record_json        TEXT NOT NULL,
                secret_config_json      TEXT,
                encrypted_secrets_nonce BLOB NOT NULL,
                encrypted_secrets_ct    BLOB NOT NULL,
                created_at              INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS social_graph (
                profile_id  BLOB PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
                nonce       BLOB NOT NULL,
                ciphertext  BLOB NOT NULL,
                updated_at  INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS known_nodes (
                profile_id            BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                node_id               BLOB NOT NULL,
                endpoint_json         TEXT NOT NULL,
                rtt_ms                INTEGER,
                uptime_score          REAL NOT NULL DEFAULT 1.0,
                max_stored_blob_bytes INTEGER,
                last_seen             INTEGER NOT NULL,
                PRIMARY KEY (profile_id, node_id)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS guild_configs (
                profile_id      BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                guild_id        BLOB NOT NULL,
                version         INTEGER NOT NULL,
                raw_signed_blob BLOB NOT NULL,
                PRIMARY KEY (profile_id, guild_id, version)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS history_segments (
                profile_id  BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                guild_id    BLOB NOT NULL,
                segment_idx INTEGER NOT NULL,
                raw_meta    BLOB NOT NULL,
                PRIMARY KEY (profile_id, guild_id, segment_idx)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS cached_envelopes (
                profile_id   BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                guild_id     BLOB NOT NULL,
                seq          INTEGER NOT NULL,
                msg_id       BLOB NOT NULL,
                raw_envelope BLOB NOT NULL,
                PRIMARY KEY (profile_id, guild_id, seq)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS outbox (
                profile_id       BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                msg_id           BLOB NOT NULL,
                scope_id         TEXT NOT NULL,
                privacy_level    INTEGER NOT NULL CHECK (privacy_level IN (0, 1, 2)),
                recipient_pubkey BLOB,
                wire_payload     BLOB NOT NULL,
                local_copy_nonce BLOB NOT NULL,
                local_copy_ct    BLOB NOT NULL,
                created_at       INTEGER NOT NULL,
                attempts         INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (profile_id, msg_id)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS messages (
                profile_id    BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                msg_id        BLOB NOT NULL,
                scope_id      TEXT NOT NULL,
                channel_id    BLOB NOT NULL,
                privacy_level INTEGER NOT NULL CHECK (privacy_level IN (0, 1)),
                sender_pubkey BLOB NOT NULL,
                nonce         BLOB NOT NULL,
                ciphertext    BLOB NOT NULL,
                created_at    INTEGER NOT NULL,
                edited_at     INTEGER,
                is_deleted    INTEGER NOT NULL DEFAULT 0,
                expires_at    INTEGER,
                PRIMARY KEY (profile_id, msg_id)
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_messages_scope_created
                ON messages (profile_id, scope_id, channel_id, created_at);
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_messages_expires
                ON messages (profile_id, expires_at)
                WHERE expires_at IS NOT NULL;
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS secret_messages (
                profile_id    BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                msg_id        BLOB NOT NULL,
                scope_id      TEXT NOT NULL,
                channel_id    BLOB NOT NULL,
                sender_pubkey BLOB NOT NULL,
                nonce         BLOB NOT NULL,
                ciphertext    BLOB NOT NULL,
                created_at    INTEGER NOT NULL,
                edited_at     INTEGER,
                is_deleted    INTEGER NOT NULL DEFAULT 0,
                expires_at    INTEGER,
                PRIMARY KEY (profile_id, msg_id)
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_secret_messages_scope_created
                ON secret_messages (profile_id, scope_id, channel_id, created_at);
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_secret_messages_expires
                ON secret_messages (profile_id, expires_at)
                WHERE expires_at IS NOT NULL;
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS group_configs (
                profile_id      BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                group_id        BLOB NOT NULL,
                version         INTEGER NOT NULL,
                raw_signed_blob BLOB NOT NULL,
                PRIMARY KEY (profile_id, group_id, version)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS receipts (
                profile_id  BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                scope_id    TEXT NOT NULL,
                msg_id      BLOB NOT NULL,
                by_pubkey   BLOB NOT NULL,
                status      INTEGER NOT NULL CHECK (status IN (0, 1)),
                updated_at  INTEGER NOT NULL,
                PRIMARY KEY (profile_id, scope_id, msg_id, by_pubkey)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS user_profiles (
                profile_id  BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                rune_id     BLOB NOT NULL,
                version     INTEGER NOT NULL,
                raw_card    BLOB NOT NULL,
                updated_at  INTEGER NOT NULL,
                PRIMARY KEY (profile_id, rune_id)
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
            CREATE TABLE IF NOT EXISTS mls_state (
                profile_id  BLOB PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
                nonce       BLOB NOT NULL,
                ciphertext  BLOB NOT NULL,
                updated_at  INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS sync_cursors (
                profile_id  BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                scope_key   TEXT NOT NULL,
                last_seq    INTEGER NOT NULL,
                PRIMARY KEY (profile_id, scope_key)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS profile_client_prefs (
                profile_id  BLOB PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
                nonce       BLOB NOT NULL,
                ciphertext  BLOB NOT NULL,
                updated_at  INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS pending_secret_inbox (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                profile_id    BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                wire_payload  BLOB NOT NULL,
                received_at   INTEGER NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS dm_ratchets (
                profile_id    BLOB NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                scope_key     TEXT NOT NULL,
                nonce         BLOB NOT NULL,
                ciphertext    BLOB NOT NULL,
                updated_at    INTEGER NOT NULL,
                PRIMARY KEY (profile_id, scope_key)
            );
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_cached_envelopes_msg_id
                ON cached_envelopes (profile_id, guild_id, msg_id);
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS profile_update_settings (
                profile_id  BLOB PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
                nonce       BLOB NOT NULL,
                ciphertext  BLOB NOT NULL,
                updated_at  INTEGER NOT NULL
            );
            "#,
        ];

        for sql in stmts {
            sqlx::query(sql).execute(&self.pool).await?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Profiles & Encrypted SocialGraph
    // -------------------------------------------------------------------------

    pub async fn insert_profile(&self, row: &StoredProfileRow) -> Result<(), DaemonError> {
        let lock_json = serde_json::to_string(&row.lock_record)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        let secret_json = row
            .secret_config
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;

        sqlx::query(
            r#"
            INSERT INTO profiles (
                profile_id, rune_id, display_name, is_hidden, biometric_enabled,
                lock_record_json, secret_config_json,
                encrypted_secrets_nonce, encrypted_secrets_ct, created_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            "#,
        )
        .bind(row.profile_id.as_bytes().as_slice())
        .bind(row.rune_id.0.as_bytes().as_slice())
        .bind(&row.display_name)
        .bind(i64::from(row.is_hidden))
        .bind(i64::from(row.biometric_enabled))
        .bind(lock_json)
        .bind(secret_json)
        .bind(row.encrypted_secrets_nonce.as_slice())
        .bind(&row.encrypted_secrets_ct)
        .bind(row.created_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_profiles(&self, include_hidden: bool) -> Result<Vec<StoredProfileRow>, DaemonError> {
        let sql = if include_hidden {
            "SELECT * FROM profiles ORDER BY created_at ASC"
        } else {
            "SELECT * FROM profiles WHERE is_hidden = 0 ORDER BY created_at ASC"
        };
        let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
        rows.into_iter().map(row_to_profile).collect()
    }

    pub async fn get_profile(&self, profile_id: Uuid) -> Result<Option<StoredProfileRow>, DaemonError> {
        let row = sqlx::query("SELECT * FROM profiles WHERE profile_id = ?1")
            .bind(profile_id.as_bytes().as_slice())
            .fetch_optional(&self.pool)
            .await?;
        row.map(row_to_profile).transpose()
    }

    pub async fn get_profile_by_rune_id(
        &self,
        rune_id: &RuneId,
    ) -> Result<Option<StoredProfileRow>, DaemonError> {
        let row = sqlx::query("SELECT * FROM profiles WHERE rune_id = ?1")
            .bind(rune_id.0.as_bytes().as_slice())
            .fetch_optional(&self.pool)
            .await?;
        row.map(row_to_profile).transpose()
    }

    pub async fn update_lock_record(
        &self,
        profile_id: Uuid,
        lock: &DeviceLockRecord,
    ) -> Result<(), DaemonError> {
        let lock_json = serde_json::to_string(lock)
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        sqlx::query("UPDATE profiles SET lock_record_json = ?1 WHERE profile_id = ?2")
            .bind(lock_json)
            .bind(profile_id.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_profile_display_name(
        &self,
        profile_id: Uuid,
        display_name: &str,
    ) -> Result<(), DaemonError> {
        sqlx::query("UPDATE profiles SET display_name = ?1 WHERE profile_id = ?2")
            .bind(display_name)
            .bind(profile_id.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_profile_biometric(
        &self,
        profile_id: Uuid,
        enabled: bool,
    ) -> Result<(), DaemonError> {
        sqlx::query("UPDATE profiles SET biometric_enabled = ?1 WHERE profile_id = ?2")
            .bind(i64::from(enabled))
            .bind(profile_id.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_secret_config(
        &self,
        profile_id: Uuid,
        secret_cfg: Option<&SecretLayerConfig>,
    ) -> Result<(), DaemonError> {
        let secret_json = secret_cfg
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| DaemonError::InvalidState(e.to_string()))?;
        sqlx::query("UPDATE profiles SET secret_config_json = ?1 WHERE profile_id = ?2")
            .bind(secret_json)
            .bind(profile_id.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn save_encrypted_social_graph(
        &self,
        profile_id: Uuid,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        updated_at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            r#"
            INSERT INTO social_graph (profile_id, nonce, ciphertext, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(profile_id) DO UPDATE SET
                nonce = excluded.nonce,
                ciphertext = excluded.ciphertext,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_encrypted_social_graph(
        &self,
        profile_id: Uuid,
    ) -> Result<Option<([u8; 24], Vec<u8>)>, DaemonError> {
        let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT nonce, ciphertext FROM social_graph WHERE profile_id = ?1",
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((n, ct)) => Ok(Some((bytes_to_nonce24(&n)?, ct))),
            None => Ok(None),
        }
    }

    pub async fn save_encrypted_client_prefs(
        &self,
        profile_id: Uuid,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        updated_at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            r#"
            INSERT INTO profile_client_prefs (profile_id, nonce, ciphertext, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(profile_id) DO UPDATE SET
                nonce = excluded.nonce,
                ciphertext = excluded.ciphertext,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_encrypted_client_prefs(
        &self,
        profile_id: Uuid,
    ) -> Result<Option<([u8; 24], Vec<u8>)>, DaemonError> {
        let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT nonce, ciphertext FROM profile_client_prefs WHERE profile_id = ?1",
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((n, ct)) => Ok(Some((bytes_to_nonce24(&n)?, ct))),
            None => Ok(None),
        }
    }

    pub async fn save_encrypted_update_settings(
        &self,
        profile_id: Uuid,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        updated_at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            r#"
            INSERT INTO profile_update_settings (profile_id, nonce, ciphertext, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(profile_id) DO UPDATE SET
                nonce = excluded.nonce,
                ciphertext = excluded.ciphertext,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_encrypted_update_settings(
        &self,
        profile_id: Uuid,
    ) -> Result<Option<([u8; 24], Vec<u8>)>, DaemonError> {
        let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT nonce, ciphertext FROM profile_update_settings WHERE profile_id = ?1",
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((n, ct)) => Ok(Some((bytes_to_nonce24(&n)?, ct))),
            None => Ok(None),
        }
    }

    // -------------------------------------------------------------------------
    // Messages (`Common` / `Shadow`) & Isolated `Secret` Messages
    // -------------------------------------------------------------------------

    /// Inserts a new encrypted message (`INSERT OR IGNORE` prevents `msg_id` collision overwrites).
    pub async fn put_message(
        &self,
        profile_id: Uuid,
        msg: &StoredEncryptedMessage,
    ) -> Result<(), DaemonError> {
        match msg.privacy_level {
            PrivacyLevel::Common | PrivacyLevel::Shadow => {
                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO messages (
                        profile_id, msg_id, scope_id, channel_id, privacy_level,
                        sender_pubkey, nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(msg.msg_id.0.as_bytes().as_slice())
                .bind(&msg.scope_id)
                .bind(msg.channel_id.0.as_bytes().as_slice())
                .bind(msg.privacy_level as i64)
                .bind(msg.sender_pubkey.0.as_bytes().as_slice())
                .bind(msg.nonce.as_slice())
                .bind(&msg.ciphertext)
                .bind(msg.created_at)
                .bind(msg.edited_at)
                .bind(i64::from(msg.is_deleted))
                .bind(msg.expires_at)
                .execute(&self.pool)
                .await?;
                Ok(())
            }
            PrivacyLevel::Secret => {
                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO secret_messages (
                        profile_id, msg_id, scope_id, channel_id,
                        sender_pubkey, nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(msg.msg_id.0.as_bytes().as_slice())
                .bind(&msg.scope_id)
                .bind(msg.channel_id.0.as_bytes().as_slice())
                .bind(msg.sender_pubkey.0.as_bytes().as_slice())
                .bind(msg.nonce.as_slice())
                .bind(&msg.ciphertext)
                .bind(msg.created_at)
                .bind(msg.edited_at)
                .bind(i64::from(msg.is_deleted))
                .bind(msg.expires_at)
                .execute(&self.pool)
                .await?;
                Ok(())
            }
            PrivacyLevel::SuperSecret => Err(DaemonError::SuperSecretNotPersistable),
        }
    }

    pub async fn has_message(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
    ) -> Result<bool, DaemonError> {
        let row = sqlx::query(
            r#"
            SELECT 1 FROM messages WHERE profile_id = ?1 AND msg_id = ?2
            UNION ALL
            SELECT 1 FROM secret_messages WHERE profile_id = ?1 AND msg_id = ?2
            LIMIT 1
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn get_message(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
    ) -> Result<Option<StoredEncryptedMessage>, DaemonError> {
        let row = sqlx::query(
            r#"
            SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                   nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
            FROM messages
            WHERE profile_id = ?1 AND msg_id = ?2
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        row.map(row_to_message).transpose()
    }

    pub async fn get_secret_message(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
    ) -> Result<Option<StoredEncryptedMessage>, DaemonError> {
        let row = sqlx::query(
            r#"
            SELECT msg_id, scope_id, channel_id, sender_pubkey,
                   nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
            FROM secret_messages
            WHERE profile_id = ?1 AND msg_id = ?2
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        row.map(row_to_secret_message).transpose()
    }

    /// Physically deletes expired TTL rows from both `messages` and `secret_messages` (`secure_delete = ON`).
    pub async fn purge_expired_messages(
        &self,
        profile_id: Uuid,
        now: i64,
    ) -> Result<u64, DaemonError> {
        let pid = profile_id.as_bytes().as_slice();
        let r1 = sqlx::query(
            "DELETE FROM messages WHERE profile_id = ?1 AND expires_at IS NOT NULL AND expires_at <= ?2",
        )
        .bind(pid)
        .bind(now)
        .execute(&self.pool)
        .await?;
        let r2 = sqlx::query(
            "DELETE FROM secret_messages WHERE profile_id = ?1 AND expires_at IS NOT NULL AND expires_at <= ?2",
        )
        .bind(pid)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(r1.rows_affected().saturating_add(r2.rows_affected()))
    }

    /// Updates ciphertext and sets `edited_at` strictly for the original author (`sender_pubkey`)
    /// in `secret_messages` while preserving original `created_at`.
    pub async fn update_secret_message_edit(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
        sender_pubkey: &RuneId,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        edited_at: i64,
    ) -> Result<bool, DaemonError> {
        let res = sqlx::query(
            r#"
            UPDATE secret_messages
            SET nonce = ?1, ciphertext = ?2, edited_at = ?3
            WHERE profile_id = ?4 AND msg_id = ?5 AND sender_pubkey = ?6 AND is_deleted = 0
            "#,
        )
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(edited_at)
        .bind(profile_id.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .bind(sender_pubkey.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Updates ciphertext and sets `edited_at` strictly for the original author (`sender_pubkey`)
    /// while preserving original `created_at`.
    pub async fn update_message_edit(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
        sender_pubkey: &RuneId,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        edited_at: i64,
    ) -> Result<bool, DaemonError> {
        let res = sqlx::query(
            r#"
            UPDATE messages
            SET nonce = ?1, ciphertext = ?2, edited_at = ?3
            WHERE profile_id = ?4 AND msg_id = ?5 AND sender_pubkey = ?6 AND is_deleted = 0
            "#,
        )
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(edited_at)
        .bind(profile_id.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .bind(sender_pubkey.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Marks a local message deleted and physically wipes its ciphertext (`secure_delete = ON`)
    /// across BOTH `messages` and `secret_messages`.
    pub async fn mark_message_deleted(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
        msg_id: &MessageId,
    ) -> Result<bool, DaemonError> {
        let res = sqlx::query(
            r#"
            UPDATE messages
            SET ciphertext = X'', is_deleted = 1
            WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3 AND msg_id = ?4
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_id)
        .bind(channel_id.0.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;
        let res_sec = sqlx::query(
            r#"
            UPDATE secret_messages
            SET ciphertext = X'', is_deleted = 1
            WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3 AND msg_id = ?4
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_id)
        .bind(channel_id.0.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0 || res_sec.rows_affected() > 0)
    }

    pub async fn list_messages(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        self.list_messages_page(profile_id, scope_id, channel_id, None, None)
            .await
    }

    /// Paginated fetch of encrypted messages (returns rows in ascending `created_at` order).
    /// When `limit` is provided, fetches the latest `limit` messages (optionally strictly before `before_ts`).
    pub async fn list_messages_page(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
        limit: Option<u32>,
        before_ts: Option<i64>,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        let mut rows = match (limit, before_ts) {
            (Some(lim), Some(bts)) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND is_deleted = 0 AND created_at <= ?4
                    ORDER BY created_at DESC, rowid DESC
                    LIMIT ?5
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(bts)
                .bind(i64::from(lim.min(1000)))
                .fetch_all(&self.pool)
                .await?
            }
            (Some(lim), None) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND is_deleted = 0
                    ORDER BY created_at DESC, rowid DESC
                    LIMIT ?4
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(i64::from(lim.min(1000)))
                .fetch_all(&self.pool)
                .await?
            }
            (None, Some(bts)) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND created_at <= ?4
                    ORDER BY created_at ASC, rowid ASC
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(bts)
                .fetch_all(&self.pool)
                .await?
            }
            (None, None) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                    ORDER BY created_at ASC, rowid ASC
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .fetch_all(&self.pool)
                .await?
            }
        };
        if limit.is_some() {
            rows.reverse();
        }
        rows.into_iter().map(row_to_message).collect()
    }

    pub async fn list_all_active_messages(
        &self,
        profile_id: Uuid,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT msg_id, scope_id, channel_id, privacy_level, sender_pubkey,
                   nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
            FROM messages
            WHERE profile_id = ?1 AND is_deleted = 0
            ORDER BY created_at DESC, rowid DESC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(row_to_message).collect()
    }

    pub async fn list_secret_messages(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        self.list_secret_messages_page(profile_id, scope_id, channel_id, None, None)
            .await
    }

    pub async fn list_secret_messages_page(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
        limit: Option<u32>,
        before_ts: Option<i64>,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        let mut rows = match (limit, before_ts) {
            (Some(lim), Some(bts)) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM secret_messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND is_deleted = 0 AND created_at <= ?4
                    ORDER BY created_at DESC, rowid DESC
                    LIMIT ?5
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(bts)
                .bind(i64::from(lim.min(1000)))
                .fetch_all(&self.pool)
                .await?
            }
            (Some(lim), None) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM secret_messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND is_deleted = 0
                    ORDER BY created_at DESC, rowid DESC
                    LIMIT ?4
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(i64::from(lim.min(1000)))
                .fetch_all(&self.pool)
                .await?
            }
            (None, Some(bts)) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM secret_messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                      AND created_at <= ?4
                    ORDER BY created_at ASC, rowid ASC
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .bind(bts)
                .fetch_all(&self.pool)
                .await?
            }
            (None, None) => {
                sqlx::query(
                    r#"
                    SELECT msg_id, scope_id, channel_id, sender_pubkey,
                           nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
                    FROM secret_messages
                    WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
                    ORDER BY created_at ASC, rowid ASC
                    "#,
                )
                .bind(profile_id.as_bytes().as_slice())
                .bind(scope_id)
                .bind(channel_id.0.as_bytes().as_slice())
                .fetch_all(&self.pool)
                .await?
            }
        };
        if limit.is_some() {
            rows.reverse();
        }
        rows.into_iter().map(row_to_secret_message).collect()
    }

    /// Persists an already-E2EE-sealed incoming `Secret` packet while the local Secret layer is locked
    /// so auto-lock or app restart never permanently loses incoming Secret messages!
    pub async fn enqueue_pending_secret_inbox(
        &self,
        profile_id: Uuid,
        wire_payload: &[u8],
        received_at: i64,
    ) -> Result<(), DaemonError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pending_secret_inbox WHERE profile_id = ?1",
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_one(&self.pool)
        .await?;
        if count >= 512 {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO pending_secret_inbox (profile_id, wire_payload, received_at) VALUES (?1, ?2, ?3)",
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(wire_payload)
        .bind(received_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Drains all persisted sealed incoming `Secret` packets atomically once the Secret layer unlocks.
    pub async fn drain_pending_secret_inbox(
        &self,
        profile_id: Uuid,
    ) -> Result<Vec<Vec<u8>>, DaemonError> {
        let mut tx = self.begin_immediate().await?;
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            "SELECT wire_payload FROM pending_secret_inbox WHERE profile_id = ?1 ORDER BY id ASC",
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_all(&mut *tx)
        .await?;
        if !rows.is_empty() {
            sqlx::query("DELETE FROM pending_secret_inbox WHERE profile_id = ?1")
                .bind(profile_id.as_bytes().as_slice())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(rows.into_iter().map(|(b,)| b).collect())
    }

    /// Persists an encrypted Double Ratchet DM session state under the profile DEK or SecretLayerKey.
    pub async fn save_dm_ratchet(
        &self,
        profile_id: Uuid,
        scope_key: &str,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        updated_at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            r#"
            INSERT INTO dm_ratchets (profile_id, scope_key, nonce, ciphertext, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(profile_id, scope_key) DO UPDATE SET
                nonce = excluded.nonce,
                ciphertext = excluded.ciphertext,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_key)
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_dm_ratchet(
        &self,
        profile_id: Uuid,
        scope_key: &str,
    ) -> Result<Option<([u8; 24], Vec<u8>)>, DaemonError> {
        let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT nonce, ciphertext FROM dm_ratchets WHERE profile_id = ?1 AND scope_key = ?2",
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_key)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((n, c)) => {
                let nonce: [u8; 24] = n
                    .try_into()
                    .map_err(|_| DaemonError::InvalidState("invalid dm_ratchet nonce".into()))?;
                Ok(Some((nonce, c)))
            }
            None => Ok(None),
        }
    }

    /// Lists legacy `secret_messages` (deprecated helper retained for internal callers).
    #[allow(dead_code)]
    async fn _list_secret_messages_legacy(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        channel_id: &ChannelId,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT msg_id, scope_id, channel_id, sender_pubkey,
                   nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
            FROM secret_messages
            WHERE profile_id = ?1 AND scope_id = ?2 AND channel_id = ?3
            ORDER BY created_at ASC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_id)
        .bind(channel_id.0.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(row_to_secret_message).collect()
    }

    pub async fn list_all_active_secret_messages(
        &self,
        profile_id: Uuid,
    ) -> Result<Vec<StoredEncryptedMessage>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT msg_id, scope_id, channel_id, sender_pubkey,
                   nonce, ciphertext, created_at, edited_at, is_deleted, expires_at
            FROM secret_messages
            WHERE profile_id = ?1 AND is_deleted = 0
            ORDER BY created_at DESC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(row_to_secret_message).collect()
    }

    // -------------------------------------------------------------------------
    // GroupConfigs, Delivery/Read Receipts, and Cached UserProfileCards
    // -------------------------------------------------------------------------

    pub async fn save_group_config(
        &self,
        profile_id: Uuid,
        cfg: &GroupConfig,
    ) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(cfg)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let ver = i64::try_from(cfg.version)
            .map_err(|_| DaemonError::InvalidState("group config version overflow".into()))?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO group_configs (profile_id, group_id, version, raw_signed_blob)
            VALUES (?1, ?2, ?3, ?4)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(cfg.group_id.0.as_bytes().as_slice())
        .bind(ver)
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_latest_group_config(
        &self,
        profile_id: Uuid,
        group_id: &GroupId,
    ) -> Result<Option<GroupConfig>, DaemonError> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_signed_blob FROM group_configs
            WHERE profile_id = ?1 AND group_id = ?2
            ORDER BY version DESC
            LIMIT 1
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(group_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((raw,)) => Ok(Some(postcard::from_bytes(&raw).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?)),
            None => Ok(None),
        }
    }

    pub async fn upsert_receipt(
        &self,
        profile_id: Uuid,
        receipt: &StoredReceipt,
    ) -> Result<(), DaemonError> {
        let status_i64 = match receipt.status {
            ReceiptStatus::Delivered => 0i64,
            ReceiptStatus::Read => 1i64,
        };
        sqlx::query(
            r#"
            INSERT INTO receipts (profile_id, scope_id, msg_id, by_pubkey, status, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(profile_id, scope_id, msg_id, by_pubkey) DO UPDATE SET
                status = MAX(receipts.status, excluded.status),
                updated_at = MAX(receipts.updated_at, excluded.updated_at)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(&receipt.scope_id)
        .bind(receipt.msg_id.0.as_bytes().as_slice())
        .bind(receipt.by_pubkey.0.as_bytes().as_slice())
        .bind(status_i64)
        .bind(receipt.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Permanently removes all local messages, secret messages, outbox items, and receipts for a chat scope.
    pub async fn delete_messages_for_scope(
        &self,
        profile_id: Uuid,
        scope_id: &str,
    ) -> Result<(), DaemonError> {
        let pid = profile_id.as_bytes().as_slice();
        let mut tx = self.begin_immediate().await?;
        sqlx::query("DELETE FROM messages WHERE profile_id = ?1 AND scope_id = ?2")
            .bind(pid)
            .bind(scope_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM secret_messages WHERE profile_id = ?1 AND scope_id = ?2")
            .bind(pid)
            .bind(scope_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM outbox WHERE profile_id = ?1 AND scope_id = ?2")
            .bind(pid)
            .bind(scope_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM receipts WHERE profile_id = ?1 AND scope_id = ?2")
            .bind(pid)
            .bind(scope_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_receipts_for_scope(
        &self,
        profile_id: Uuid,
        scope_id: &str,
    ) -> Result<Vec<StoredReceipt>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT scope_id, msg_id, by_pubkey, status, updated_at
            FROM receipts
            WHERE profile_id = ?1 AND scope_id = ?2
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_id)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let status = match r.try_get::<i64, _>("status")? {
                0 => ReceiptStatus::Delivered,
                1 => ReceiptStatus::Read,
                other => {
                    return Err(DaemonError::InvalidState(format!(
                        "invalid receipt status: {other}"
                    )));
                }
            };
            out.push(StoredReceipt {
                scope_id: r.try_get("scope_id")?,
                msg_id: MessageId(bytes_to_uuid(&r.try_get::<Vec<u8>, _>("msg_id")?)?),
                by_pubkey: RuneId(bytes_to_pk(&r.try_get::<Vec<u8>, _>("by_pubkey")?)?),
                status,
                updated_at: r.try_get("updated_at")?,
            });
        }
        Ok(out)
    }

    pub async fn list_receipts_for_message(
        &self,
        profile_id: Uuid,
        scope_id: &str,
        msg_id: &MessageId,
    ) -> Result<Vec<StoredReceipt>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT scope_id, msg_id, by_pubkey, status, updated_at
            FROM receipts
            WHERE profile_id = ?1 AND scope_id = ?2 AND msg_id = ?3
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_id)
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let status = match r.try_get::<i64, _>("status")? {
                0 => ReceiptStatus::Delivered,
                1 => ReceiptStatus::Read,
                other => {
                    return Err(DaemonError::InvalidState(format!(
                        "invalid receipt status: {other}"
                    )));
                }
            };
            out.push(StoredReceipt {
                scope_id: r.try_get("scope_id")?,
                msg_id: MessageId(bytes_to_uuid(&r.try_get::<Vec<u8>, _>("msg_id")?)?),
                by_pubkey: RuneId(bytes_to_pk(&r.try_get::<Vec<u8>, _>("by_pubkey")?)?),
                status,
                updated_at: r.try_get("updated_at")?,
            });
        }
        Ok(out)
    }

    pub async fn save_user_profile(
        &self,
        profile_id: Uuid,
        card: &UserProfileCard,
    ) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(card)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let ver = i64::try_from(card.version)
            .map_err(|_| DaemonError::InvalidState("profile card version overflow".into()))?;
        sqlx::query(
            r#"
            INSERT INTO user_profiles (profile_id, rune_id, version, raw_card, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(profile_id, rune_id) DO UPDATE SET
                version = CASE WHEN excluded.version > user_profiles.version THEN excluded.version ELSE user_profiles.version END,
                raw_card = CASE WHEN excluded.version > user_profiles.version THEN excluded.raw_card ELSE user_profiles.raw_card END,
                updated_at = CASE WHEN excluded.version > user_profiles.version THEN excluded.updated_at ELSE user_profiles.updated_at END
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(card.rune_id.0.as_bytes().as_slice())
        .bind(ver)
        .bind(raw)
        .bind(card.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_user_profile(
        &self,
        profile_id: Uuid,
        rune_id: &RuneId,
    ) -> Result<Option<UserProfileCard>, DaemonError> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT raw_card FROM user_profiles WHERE profile_id = ?1 AND rune_id = ?2",
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(rune_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((raw,)) => Ok(Some(postcard::from_bytes(&raw).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?)),
            None => Ok(None),
        }
    }

    // -------------------------------------------------------------------------
    // Offline-First Outbox (Common + Forward-Encrypted Shadow / Secret)
    // -------------------------------------------------------------------------

    pub async fn enqueue_outbox(
        &self,
        profile_id: Uuid,
        item: &StoredOutboxItem,
    ) -> Result<(), DaemonError> {
        if matches!(item.privacy_level, PrivacyLevel::SuperSecret) {
            return Err(DaemonError::SuperSecretNotPersistable);
        }
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO outbox (
                profile_id, msg_id, scope_id, privacy_level, recipient_pubkey,
                wire_payload, local_copy_nonce, local_copy_ct, created_at, attempts
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(item.msg_id.0.as_bytes().as_slice())
        .bind(&item.scope_id)
        .bind(item.privacy_level as i64)
        .bind(item.recipient_pubkey.as_ref().map(|r| r.0.as_bytes().as_slice()))
        .bind(&item.wire_payload)
        .bind(item.local_copy_nonce.as_slice())
        .bind(&item.local_copy_ct)
        .bind(item.created_at)
        .bind(i64::from(item.attempts))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_outbox(&self, profile_id: Uuid) -> Result<Vec<StoredOutboxItem>, DaemonError> {
        let rows = sqlx::query(
            r#"
            SELECT msg_id, scope_id, privacy_level, recipient_pubkey,
                   wire_payload, local_copy_nonce, local_copy_ct, created_at, attempts
            FROM outbox
            WHERE profile_id = ?1
            ORDER BY created_at ASC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(row_to_outbox).collect()
    }

    pub async fn remove_outbox_item(
        &self,
        profile_id: Uuid,
        msg_id: &MessageId,
    ) -> Result<bool, DaemonError> {
        let res = sqlx::query("DELETE FROM outbox WHERE profile_id = ?1 AND msg_id = ?2")
            .bind(profile_id.as_bytes().as_slice())
            .bind(msg_id.0.as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // -------------------------------------------------------------------------
    // Cached GuildConfigs, Envelopes (Anti-Entropy Reseed), & History Segments
    // -------------------------------------------------------------------------

    pub async fn save_guild_config(
        &self,
        profile_id: Uuid,
        cfg: &GuildConfig,
    ) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(cfg)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let ver = i64::try_from(cfg.version)
            .map_err(|_| DaemonError::InvalidState("guild config version overflow".into()))?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO guild_configs (profile_id, guild_id, version, raw_signed_blob)
            VALUES (?1, ?2, ?3, ?4)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(cfg.guild_id.0.as_bytes().as_slice())
        .bind(ver)
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_latest_guild_config(
        &self,
        profile_id: Uuid,
        guild_id: &GuildId,
    ) -> Result<Option<GuildConfig>, DaemonError> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_signed_blob FROM guild_configs
            WHERE profile_id = ?1 AND guild_id = ?2
            ORDER BY version DESC
            LIMIT 1
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some((raw,)) => Ok(Some(postcard::from_bytes(&raw).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?)),
            None => Ok(None),
        }
    }

    pub async fn load_all_guild_configs(
        &self,
        profile_id: Uuid,
        guild_id: &GuildId,
    ) -> Result<Vec<GuildConfig>, DaemonError> {
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_signed_blob FROM guild_configs
            WHERE profile_id = ?1 AND guild_id = ?2
            ORDER BY version ASC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(guild_id.0.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for (raw,) in rows {
            out.push(postcard::from_bytes(&raw).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?);
        }
        Ok(out)
    }

    pub async fn has_cached_envelope_msg_id(
        &self,
        profile_id: Uuid,
        guild_id: &GuildId,
        msg_id: &MessageId,
    ) -> Result<bool, DaemonError> {
        let row: Option<i64> = sqlx::query_scalar(
            r#"
            SELECT 1 FROM cached_envelopes
            WHERE profile_id = ?1 AND guild_id = ?2 AND msg_id = ?3
            LIMIT 1
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(msg_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn cache_envelope(
        &self,
        profile_id: Uuid,
        env: &Envelope,
    ) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(env)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let seq = i64::try_from(env.seq)
            .map_err(|_| DaemonError::InvalidState("envelope seq overflow".into()))?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO cached_envelopes (profile_id, guild_id, seq, msg_id, raw_envelope)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(env.guild_id.0.as_bytes().as_slice())
        .bind(seq)
        .bind(env.msg_id.0.as_bytes().as_slice())
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_cached_envelopes(
        &self,
        profile_id: Uuid,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<Envelope>, DaemonError> {
        let after = i64::try_from(after_seq).unwrap_or(i64::MAX);
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            r#"
            SELECT raw_envelope FROM cached_envelopes
            WHERE profile_id = ?1 AND guild_id = ?2 AND seq > ?3
            ORDER BY seq ASC
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(guild_id.0.as_bytes().as_slice())
        .bind(after)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for (raw,) in rows {
            out.push(postcard::from_bytes(&raw).map_err(|e| {
                DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string()))
            })?);
        }
        Ok(out)
    }

    pub async fn save_history_segment(
        &self,
        profile_id: Uuid,
        seg: &HistorySegmentMeta,
    ) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(seg)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        let idx = i64::try_from(seg.segment_idx)
            .map_err(|_| DaemonError::InvalidState("segment_idx overflow".into()))?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO history_segments (profile_id, guild_id, segment_idx, raw_meta)
            VALUES (?1, ?2, ?3, ?4)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(seg.guild_id.0.as_bytes().as_slice())
        .bind(idx)
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn save_encrypted_mls_state(
        &self,
        profile_id: Uuid,
        nonce: &[u8; 24],
        ciphertext: &[u8],
        updated_at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            r#"
            INSERT INTO mls_state (profile_id, nonce, ciphertext, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(profile_id) DO UPDATE SET
                nonce = excluded.nonce,
                ciphertext = excluded.ciphertext,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_encrypted_mls_state(
        &self,
        profile_id: Uuid,
    ) -> Result<Option<([u8; 24], Vec<u8>)>, DaemonError> {
        let row: Option<(Vec<u8>, Vec<u8>)> =
            sqlx::query_as("SELECT nonce, ciphertext FROM mls_state WHERE profile_id = ?1")
                .bind(profile_id.as_bytes().as_slice())
                .fetch_optional(&self.pool)
                .await?;
        match row {
            Some((n, ct)) => Ok(Some((bytes_to_nonce24(&n)?, ct))),
            None => Ok(None),
        }
    }

    pub async fn get_sync_cursor(
        &self,
        profile_id: Uuid,
        scope_key: &str,
    ) -> Result<u64, DaemonError> {
        let row: Option<i64> = sqlx::query_scalar(
            "SELECT last_seq FROM sync_cursors WHERE profile_id = ?1 AND scope_key = ?2",
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_key)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.unwrap_or(0).max(0) as u64)
    }

    pub async fn set_sync_cursor(
        &self,
        profile_id: Uuid,
        scope_key: &str,
        last_seq: u64,
    ) -> Result<(), DaemonError> {
        let seq_i64 = i64::try_from(last_seq)
            .map_err(|_| DaemonError::InvalidState("sync cursor overflow".into()))?;
        sqlx::query(
            r#"
            INSERT INTO sync_cursors (profile_id, scope_key, last_seq)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(profile_id, scope_key) DO UPDATE SET
                last_seq = MAX(sync_cursors.last_seq, excluded.last_seq)
            "#,
        )
        .bind(profile_id.as_bytes().as_slice())
        .bind(scope_key)
        .bind(seq_i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Account Tombstones & Granular / Full Crypto-Shredding Wipe + VACUUM
    // -------------------------------------------------------------------------

    pub async fn save_account_tombstone(&self, ts: &AccountTombstone) -> Result<(), DaemonError> {
        let raw = postcard::to_allocvec(ts)
            .map_err(|e| DaemonError::Proto(rune_proto::ProtoError::Serialization(e.to_string())))?;
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO account_tombstones (identity_pubkey, deleted_at, raw_tombstone)
            VALUES (?1, ?2, ?3)
            "#,
        )
        .bind(ts.identity_pubkey.0.as_bytes().as_slice())
        .bind(ts.deleted_at)
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn has_account_tombstone(&self, rune_id: &RuneId) -> Result<bool, DaemonError> {
        let row: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM account_tombstones WHERE identity_pubkey = ?1 LIMIT 1",
        )
        .bind(rune_id.0.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// Executes granular local wipe according to `WipeTarget`, followed by WAL truncate & `VACUUM`
    /// so wiped ciphertext pages do not linger on disk.
    pub async fn execute_selective_wipe(
        &self,
        profile_id: Uuid,
        target: &WipeTarget,
    ) -> Result<(), DaemonError> {
        // When `revoke_device` is requested, destroy the entire profile row (including wrapped keys,
        // MLS state, messages, secret_messages, and outbox via ON DELETE CASCADE) + VACUUM!
        if target.revoke_device {
            let _ = self.purge_profile_completely(profile_id).await?;
            return Ok(());
        }

        let pid = profile_id.as_bytes().as_slice();
        let mut tx = self.begin_immediate().await?;

        if target.secret_local {
            sqlx::query("DELETE FROM secret_messages WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM pending_secret_inbox WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM outbox WHERE profile_id = ?1 AND privacy_level = 2")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM dm_ratchets WHERE profile_id = ?1 AND scope_key LIKE 'secret:%'")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE profiles SET secret_config_json = NULL WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
        }

        if target.shadow_local {
            sqlx::query("DELETE FROM messages WHERE profile_id = ?1 AND privacy_level = 1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM outbox WHERE profile_id = ?1 AND privacy_level = 1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM dm_ratchets WHERE profile_id = ?1 AND scope_key LIKE 'shadow:%'")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
        }

        // When wiping BOTH secret and shadow (default Duress policy), also clear receipts,
        // group_configs, and mls_state so sensitive secret/shadow chat/group metadata never leaks!
        if target.secret_local && target.shadow_local {
            sqlx::query("DELETE FROM receipts WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM group_configs WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM mls_state WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
        }

        if target.common_local {
            sqlx::query("DELETE FROM messages WHERE profile_id = ?1 AND privacy_level = 0")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM outbox WHERE profile_id = ?1 AND privacy_level = 0")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM dm_ratchets WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM guild_configs WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM cached_envelopes WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM history_segments WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM social_graph WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM mls_state WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM sync_cursors WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM group_configs WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM receipts WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM user_profiles WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM profile_client_prefs WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM profile_update_settings WHERE profile_id = ?1")
                .bind(pid)
                .execute(&mut *tx)
                .await?;
        }

        // Scrub biometric flag on wipe so OS keychain cannot auto-unlock a wiped profile.
        sqlx::query("UPDATE profiles SET biometric_enabled = 0 WHERE profile_id = ?1")
            .bind(pid)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        self.reclaim_deleted_pages().await?;
        // Overwrite & remove pre-update SQLite backups (`daemon.db.pre-*.bak`) so wiped data
        // cannot be recovered from older update snapshots on disk!
        let db_path = self.db_path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            rune_updater::apply::purge_database_backups(&db_path)
        })
        .await;
        Ok(())
    }

    /// Completely destroys a profile row (cascading to all messages, secret_messages, outbox,
    /// social_graph, cached_envelopes, and keys) and compacts/truncates SQLite + WAL.
    pub async fn purge_profile_completely(&self, profile_id: Uuid) -> Result<bool, DaemonError> {
        let mut tx = self.begin_immediate().await?;
        let res = sqlx::query("DELETE FROM profiles WHERE profile_id = ?1")
            .bind(profile_id.as_bytes().as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        if res.rows_affected() > 0 {
            self.reclaim_deleted_pages().await?;
            let db_path = self.db_path.clone();
            let _ = tokio::task::spawn_blocking(move || {
                rune_updater::apply::purge_database_backups(&db_path)
            })
            .await;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn reclaim_deleted_pages(&self) -> Result<(), DaemonError> {
        sqlx::query("PRAGMA secure_delete = ON;")
            .execute(&self.pool)
            .await?;
        sqlx::query("VACUUM;").execute(&self.pool).await?;
        // Retry TRUNCATE checkpoint briefly until `busy == 0` so WAL frames are truly truncated!
        for attempt in 0..5 {
            let row: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE);")
                .fetch_one(&self.pool)
                .await?;
            if row.0 == 0 {
                break;
            }
            if attempt < 4 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Ok(())
    }

    /// Creates a pre-migration / update backup snapshot atomically via `VACUUM INTO`.
    pub async fn create_backup_snapshot(&self, dest_path: &Path) -> Result<(), DaemonError> {
        if dest_path.is_dir() || dest_path.file_name().is_none() {
            return Err(DaemonError::InvalidState(
                "backup path must be a file path".into(),
            ));
        }
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp_path = dest_path.with_file_name(format!(".backup-{}.db.tmp", Uuid::new_v4()));
        let tmp_str = tmp_path
            .to_str()
            .ok_or_else(|| DaemonError::InvalidState("backup path must be valid UTF-8".into()))?;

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

fn row_to_profile(row: sqlx::sqlite::SqliteRow) -> Result<StoredProfileRow, DaemonError> {
    let lock_json: String = row.try_get("lock_record_json")?;
    let lock_record: DeviceLockRecord = serde_json::from_str(&lock_json)
        .map_err(|e| DaemonError::InvalidState(format!("corrupt lock_record: {e}")))?;
    let secret_json: Option<String> = row.try_get("secret_config_json")?;
    let secret_config = secret_json
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|e| DaemonError::InvalidState(format!("corrupt secret_config: {e}")))?;

    Ok(StoredProfileRow {
        profile_id: bytes_to_uuid(&row.try_get::<Vec<u8>, _>("profile_id")?)?,
        rune_id: RuneId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("rune_id")?)?),
        display_name: row.try_get("display_name")?,
        is_hidden: row.try_get::<i64, _>("is_hidden")? != 0,
        biometric_enabled: row.try_get::<i64, _>("biometric_enabled")? != 0,
        lock_record,
        secret_config,
        encrypted_secrets_nonce: bytes_to_nonce24(
            &row.try_get::<Vec<u8>, _>("encrypted_secrets_nonce")?,
        )?,
        encrypted_secrets_ct: row.try_get("encrypted_secrets_ct")?,
        created_at: row.try_get("created_at")?,
    })
}

fn row_to_message(row: sqlx::sqlite::SqliteRow) -> Result<StoredEncryptedMessage, DaemonError> {
    let lvl = match row.try_get::<i64, _>("privacy_level")? {
        0 => PrivacyLevel::Common,
        1 => PrivacyLevel::Shadow,
        other => {
            return Err(DaemonError::InvalidState(format!(
                "invalid privacy_level {other} in messages table"
            )));
        }
    };
    Ok(StoredEncryptedMessage {
        msg_id: MessageId(bytes_to_uuid(&row.try_get::<Vec<u8>, _>("msg_id")?)?),
        scope_id: row.try_get("scope_id")?,
        channel_id: ChannelId(bytes_to_uuid(&row.try_get::<Vec<u8>, _>("channel_id")?)?),
        privacy_level: lvl,
        sender_pubkey: RuneId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("sender_pubkey")?)?),
        nonce: bytes_to_nonce24(&row.try_get::<Vec<u8>, _>("nonce")?)?,
        ciphertext: row.try_get("ciphertext")?,
        created_at: row.try_get("created_at")?,
        edited_at: row.try_get("edited_at")?,
        is_deleted: row.try_get::<i64, _>("is_deleted")? != 0,
        expires_at: row.try_get("expires_at")?,
    })
}

fn row_to_secret_message(
    row: sqlx::sqlite::SqliteRow,
) -> Result<StoredEncryptedMessage, DaemonError> {
    Ok(StoredEncryptedMessage {
        msg_id: MessageId(bytes_to_uuid(&row.try_get::<Vec<u8>, _>("msg_id")?)?),
        scope_id: row.try_get("scope_id")?,
        channel_id: ChannelId(bytes_to_uuid(&row.try_get::<Vec<u8>, _>("channel_id")?)?),
        privacy_level: PrivacyLevel::Secret,
        sender_pubkey: RuneId(bytes_to_pk(&row.try_get::<Vec<u8>, _>("sender_pubkey")?)?),
        nonce: bytes_to_nonce24(&row.try_get::<Vec<u8>, _>("nonce")?)?,
        ciphertext: row.try_get("ciphertext")?,
        created_at: row.try_get("created_at")?,
        edited_at: row.try_get("edited_at")?,
        is_deleted: row.try_get::<i64, _>("is_deleted")? != 0,
        expires_at: row.try_get("expires_at")?,
    })
}

fn row_to_outbox(row: sqlx::sqlite::SqliteRow) -> Result<StoredOutboxItem, DaemonError> {
    let lvl = match row.try_get::<i64, _>("privacy_level")? {
        0 => PrivacyLevel::Common,
        1 => PrivacyLevel::Shadow,
        2 => PrivacyLevel::Secret,
        other => {
            return Err(DaemonError::InvalidState(format!(
                "invalid privacy_level {other} in outbox"
            )));
        }
    };
    let recipient: Option<Vec<u8>> = row.try_get("recipient_pubkey")?;
    let recipient_pubkey = recipient.as_deref().map(bytes_to_pk).transpose()?.map(RuneId);

    Ok(StoredOutboxItem {
        msg_id: MessageId(bytes_to_uuid(&row.try_get::<Vec<u8>, _>("msg_id")?)?),
        scope_id: row.try_get("scope_id")?,
        privacy_level: lvl,
        recipient_pubkey,
        wire_payload: row.try_get("wire_payload")?,
        local_copy_nonce: bytes_to_nonce24(&row.try_get::<Vec<u8>, _>("local_copy_nonce")?)?,
        local_copy_ct: row.try_get("local_copy_ct")?,
        created_at: row.try_get("created_at")?,
        attempts: row.try_get::<i64, _>("attempts")? as u32,
    })
}

fn bytes_to_uuid(b: &[u8]) -> Result<Uuid, DaemonError> {
    let arr: [u8; 16] = b
        .try_into()
        .map_err(|_| DaemonError::InvalidState("corrupt 16-byte uuid".into()))?;
    Ok(Uuid::from_bytes(arr))
}

fn bytes_to_pk(b: &[u8]) -> Result<PublicKeyBytes, DaemonError> {
    let arr: [u8; 32] = b
        .try_into()
        .map_err(|_| DaemonError::InvalidState("corrupt 32-byte pubkey".into()))?;
    Ok(PublicKeyBytes(arr))
}

fn bytes_to_nonce24(b: &[u8]) -> Result<[u8; 24], DaemonError> {
    b.try_into()
        .map_err(|_| DaemonError::InvalidState("corrupt 24-byte nonce".into()))
}

/// Profile-scoped adapter implementing the platform-independent `rune_core::traits::Storage` trait.
#[derive(Clone)]
pub struct ProfileScopedStorage {
    storage: DaemonStorage,
    profile_id: Uuid,
}

impl ProfileScopedStorage {
    pub fn new(storage: DaemonStorage, profile_id: Uuid) -> Self {
        Self {
            storage,
            profile_id,
        }
    }
}

#[async_trait]
impl Storage for ProfileScopedStorage {
    async fn save_guild_config(&self, config: &GuildConfig) -> Result<(), CoreError> {
        self.storage
            .save_guild_config(self.profile_id, config)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    async fn load_latest_guild_config(
        &self,
        guild_id: &GuildId,
    ) -> Result<Option<GuildConfig>, CoreError> {
        self.storage
            .load_latest_guild_config(self.profile_id, guild_id)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    async fn cache_envelope(&self, envelope: &Envelope) -> Result<(), CoreError> {
        self.storage
            .cache_envelope(self.profile_id, envelope)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    async fn load_cached_envelopes(
        &self,
        guild_id: &GuildId,
        after_seq: u64,
    ) -> Result<Vec<Envelope>, CoreError> {
        self.storage
            .load_cached_envelopes(self.profile_id, guild_id, after_seq)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    async fn save_account_tombstone(
        &self,
        tombstone: &AccountTombstone,
    ) -> Result<(), CoreError> {
        self.storage
            .save_account_tombstone(tombstone)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    async fn has_account_tombstone(&self, rune_id: &RuneId) -> Result<bool, CoreError> {
        self.storage
            .has_account_tombstone(rune_id)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}
