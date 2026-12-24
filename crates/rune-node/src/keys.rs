use std::{fmt, fs, path::Path};

use ed25519_dalek::{Signature, Signer, SigningKey};
use rand::rngs::OsRng;
use rune_proto::{NodeId, PublicKeyBytes, SignatureBytes};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::error::NodeError;

/// Ed25519 node identity key (`NodeKey`), persisted on disk with strict `0600` permissions.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct NodeKeyPair {
    secret: [u8; 32],
}

impl fmt::Debug for NodeKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeKeyPair(node_id={:?})", self.node_id())
    }
}

impl NodeKeyPair {
    pub fn generate() -> Self {
        let sk = SigningKey::generate(&mut OsRng);
        Self {
            secret: sk.to_bytes(),
        }
    }

    pub fn from_secret_bytes(secret: [u8; 32]) -> Self {
        Self { secret }
    }

    pub fn to_secret_bytes(&self) -> [u8; 32] {
        self.secret
    }

    pub fn node_id(&self) -> NodeId {
        let sk = SigningKey::from_bytes(&self.secret);
        NodeId(PublicKeyBytes(sk.verifying_key().to_bytes()))
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        let sk = SigningKey::from_bytes(&self.secret);
        let sig: Signature = sk.sign(message);
        SignatureBytes(sig.to_bytes())
    }

    /// Loads `node.key` from disk or atomically generates a fresh one with `0600` permissions.
    pub fn load_or_generate(path: &Path) -> Result<Self, NodeError> {
        if path.exists() {
            return Self::load(path);
        }
        let kp = Self::generate();
        kp.save_strict(path)?;
        Ok(kp)
    }

    pub fn load(path: &Path) -> Result<Self, NodeError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(path) {
                let mode = meta.permissions().mode() & 0o777;
                if mode & 0o077 != 0 {
                    tracing::warn!(
                        path = %path.display(),
                        mode = format_args!("{mode:04o}"),
                        "node.key has overly permissive permissions; expected 0600"
                    );
                }
            }
        }

        let content = Zeroizing::new(fs::read_to_string(path)?);
        let decoded = Zeroizing::new(
            hex::decode(content.trim())
                .map_err(|e| NodeError::Config(format!("invalid hex in node key file: {e}")))?,
        );
        let arr: [u8; 32] = decoded.as_slice().try_into().map_err(|_| {
            NodeError::Config(format!(
                "expected 32-byte node key, got {} bytes",
                decoded.len()
            ))
        })?;
        Ok(Self { secret: arr })
    }

    /// Writes key material atomically using `0600` file permissions from creation (no race window).
    pub fn save_strict(&self, path: &Path) -> Result<(), NodeError> {
        use std::io::Write;

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let tmp_name = format!(
            ".{}.tmp-{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("node.key"),
            uuid::Uuid::new_v4()
        );
        let tmp_path = path.with_file_name(tmp_name);

        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let mut file = opts.open(&tmp_path)?;
        let hex_key = Zeroizing::new(hex::encode(self.secret));
        let write_res = (|| -> std::io::Result<()> {
            file.write_all(hex_key.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        drop(file);

        fs::rename(&tmp_path, path)?;
        Ok(())
    }
}
