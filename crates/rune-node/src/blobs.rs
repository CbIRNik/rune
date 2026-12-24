use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use rune_proto::{BlobId, Hash32};
use uuid::Uuid;

use crate::error::NodeError;

/// Content-addressed blind file store (`<blobs_dir>/<2-char-hex>/<64-char-hex>.blob`).
///
/// Path derivation uses strongly typed `[u8; 32]` hashes exclusively, making path traversal
/// structurally impossible. Every write is atomic (`tmp` + `sync_all` + `rename`) and verified
/// against BLAKE3 on both write and read.
#[derive(Clone, Debug)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, NodeError> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&root, fs::Permissions::from_mode(0o700));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Computes canonical shard path from the 32-byte BLAKE3 hash (no untrusted string input).
    pub fn blob_path(&self, blob_id: &BlobId) -> PathBuf {
        let hex_id = blob_id.0.to_hex();
        let prefix = &hex_id[..2];
        self.root.join(prefix).join(format!("{hex_id}.blob"))
    }

    /// Verifies `blake3(ciphertext) == expected_id` and atomically persists the encrypted blob.
    pub fn put(&self, expected_id: &BlobId, ciphertext: &[u8]) -> Result<u64, NodeError> {
        let actual = Hash32::blake3(ciphertext);
        if actual != expected_id.0 {
            return Err(NodeError::BlobHashMismatch);
        }

        let final_path = self.blob_path(expected_id);
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent)?;
        }

        // Content-addressed deduplication: only skip rewrite if existing file passes BLAKE3 check
        // (self-heals on-disk corruption if a valid copy is re-uploaded).
        if let Ok(existing) = fs::read(&final_path)
            && existing.len() == ciphertext.len()
            && Hash32::blake3(&existing) == expected_id.0
        {
            return Ok(existing.len() as u64);
        }

        let tmp_path = self.root.join(format!(".tmp-{}", Uuid::new_v4()));
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let mut file = opts.open(&tmp_path)?;
        let write_res = (|| -> std::io::Result<()> {
            file.write_all(ciphertext)?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        drop(file);

        fs::rename(&tmp_path, &final_path)?;
        Ok(ciphertext.len() as u64)
    }

    /// Loads a blob from disk and re-verifies its BLAKE3 integrity before returning.
    pub fn get(&self, blob_id: &BlobId) -> Result<Vec<u8>, NodeError> {
        let path = self.blob_path(blob_id);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(NodeError::NotFound(format!("blob {}", blob_id.0)));
            }
            Err(e) => return Err(e.into()),
        };

        if Hash32::blake3(&data) != blob_id.0 {
            return Err(NodeError::BlobHashMismatch);
        }
        Ok(data)
    }

    /// Reads a single slice `[offset..offset+len]` directly from disk in O(len) memory
    /// for resumable chunked transfers (client verifies full BLAKE3 on reassembly).
    pub fn read_chunk(
        &self,
        blob_id: &BlobId,
        offset: u64,
        len: usize,
    ) -> Result<(u64, Vec<u8>), NodeError> {
        use std::io::{Read, Seek, SeekFrom};

        let path = self.blob_path(blob_id);
        let mut file = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(NodeError::NotFound(format!("blob {}", blob_id.0)));
            }
            Err(e) => return Err(e.into()),
        };
        let total_size = file.metadata()?.len();
        if offset >= total_size || len == 0 {
            return Ok((total_size, Vec::new()));
        }
        file.seek(SeekFrom::Start(offset))?;
        let to_read = (len as u64).min(total_size - offset) as usize;
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf)?;
        Ok((total_size, buf))
    }

    /// Deletes a blob file if present; returns `true` if a file was actually removed.
    pub fn delete(&self, blob_id: &BlobId) -> Result<bool, NodeError> {
        let path = self.blob_path(blob_id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn exists(&self, blob_id: &BlobId) -> bool {
        self.blob_path(blob_id).is_file()
    }
}
