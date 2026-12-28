use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use rune_updater::{
    UpdateDeliveryChannel,
    apply::{backup_database_before_update, detect_install_target_from_exe},
    cache::ReleaseCache,
    download_artifact_chunked,
    error::UpdaterError,
    manifest::{
        DEFAULT_CHUNK_SIZE, ReleaseManifest, TrustedReleaseKey, compute_artifact_metadata,
        infer_artifact_key, verify_artifact_file,
    },
    semver::SemVer,
};

fn test_signing_key(seed_byte: u8) -> (SigningKey, TrustedReleaseKey) {
    let sk = SigningKey::from_bytes(&[seed_byte; 32]);
    let vk_hex = hex::encode(sk.verifying_key().to_bytes());
    let trusted = TrustedReleaseKey::from_hex(format!("test-key-{seed_byte}"), &vk_hex).unwrap();
    (sk, trusted)
}

#[test]
fn semver_ordering_and_anti_downgrade_checks() {
    assert!(SemVer::parse("0.2.0").unwrap() > SemVer::parse("0.1.9").unwrap());
    assert!(SemVer::parse("v0.1.2").unwrap() > SemVer::parse("0.1.1").unwrap());
    assert!(SemVer::parse("1.0.0").unwrap() > SemVer::parse("1.0.0-rc.1").unwrap());
    assert!(SemVer::parse("0.1.2-beta.2").unwrap() > SemVer::parse("0.1.2-beta.1").unwrap());
    assert!(SemVer::parse("0.1.24-canary.1").unwrap().is_prerelease());
    assert!(!SemVer::parse("0.1.24").unwrap().is_prerelease());
    assert!(SemVer::parse("0.1.24-canary.1").unwrap() > SemVer::parse("0.1.23").unwrap());
    assert!(SemVer::parse("0.1.24-canary.10").unwrap() > SemVer::parse("0.1.24-canary.2").unwrap());
    assert!(SemVer::parse("0.1.24").unwrap() > SemVer::parse("0.1.24-canary.10").unwrap());
    assert!(SemVer::parse("0.1.24-canary.2").unwrap() > SemVer::parse("0.1.24-canary.1").unwrap());
    assert!(SemVer::parse("not-a-ver").is_err());
}

#[test]
fn signed_manifest_verification_key_rotation_tamper_and_downgrade_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let dmg_path = dir.path().join("Rune-0.2.0-macos-universal.dmg");
    // 600 KiB payload spanning 3 x 256 KiB chunks
    let payload: Vec<u8> = (0..(600 * 1024)).map(|i| ((i * 37) % 251) as u8).collect();
    std::fs::write(&dmg_path, &payload).unwrap();

    let artifact = compute_artifact_metadata(
        &dmg_path,
        "https://github.com/CbIRNik/rune/releases/download/v0.2.0/Rune-0.2.0-macos-universal.dmg"
            .into(),
        DEFAULT_CHUNK_SIZE,
    )
    .unwrap();
    assert_eq!(artifact.size_bytes, payload.len() as u64);
    assert_eq!(artifact.chunk_hashes.len(), 3);
    verify_artifact_file(&dmg_path, &artifact).unwrap();

    let (sk1, tk1) = test_signing_key(0x11);
    let (_sk2, tk2) = test_signing_key(0x22);
    let trusted = vec![tk1.clone(), tk2.clone()];

    let mut artifacts = BTreeMap::new();
    artifacts.insert("macos-universal-dmg".to_string(), artifact.clone());
    let mut manifest = ReleaseManifest {
        version: "0.2.0".into(),
        min_protocol_version: 1,
        published_at: "2026-12-25T20:00:00Z".into(),
        changelog: "Hybrid P2P updates".into(),
        artifacts,
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    manifest.sign(&sk1, Some(tk1.key_id.clone())).unwrap();

    // Valid upgrade from 0.1.1 -> 0.2.0
    let (ver, kid) = manifest.verify_upgrade("0.1.1", &trusted).unwrap();
    assert_eq!(ver.to_string(), "0.2.0");
    assert_eq!(kid, tk1.key_id);

    // Anti-downgrade blocks 0.2.0 -> 0.2.0 and 0.3.0 -> 0.2.0
    assert!(matches!(
        manifest.verify_upgrade("0.2.0", &trusted),
        Err(UpdaterError::DowngradeBlocked { .. })
    ));
    assert!(matches!(
        manifest.verify_upgrade("0.3.0", &trusted),
        Err(UpdaterError::DowngradeBlocked { .. })
    ));

    // Tampering with URL or hash breaks Ed25519 signature immediately!
    let mut tampered = manifest.clone();
    tampered.changelog = "Evil changelog".into();
    assert!(matches!(
        tampered.verify_signature(&trusted),
        Err(UpdaterError::InvalidSignature)
    ));

    // Untrusted key rejected
    assert!(matches!(
        manifest.verify_signature(&[tk2]),
        Err(UpdaterError::UntrustedKey)
    ));
}

#[tokio::test]
async fn chunked_p2p_download_verifies_every_chunk_and_rejects_malicious_peer() {
    let dir = tempfile::tempdir().unwrap();
    let src_path = dir.path().join("Rune-0.2.0-macos-universal.dmg");
    let payload: Vec<u8> = (0..(550 * 1024)).map(|i| ((i * 19 + 7) % 256) as u8).collect();
    std::fs::write(&src_path, &payload).unwrap();

    let artifact = compute_artifact_metadata(
        &src_path,
        "https://example.invalid/Rune-0.2.0-macos-universal.dmg".into(),
        DEFAULT_CHUNK_SIZE,
    )
    .unwrap();

    let (sk, tk) = test_signing_key(0x55);
    let mut artifacts = BTreeMap::new();
    artifacts.insert("macos-universal-dmg".to_string(), artifact.clone());
    let mut manifest = ReleaseManifest {
        version: "0.2.0".into(),
        min_protocol_version: 1,
        published_at: "2026-12-25T20:00:00Z".into(),
        changelog: "P2P chunked test".into(),
        artifacts,
        signing_key_id: None,
        signature_ed25519: String::new(),
    };
    manifest.sign(&sk, Some(tk.key_id.clone())).unwrap();

    // Seed into seeder's ReleaseCache
    let seeder_cache = ReleaseCache::open(dir.path().join("seeder-cache")).unwrap();
    seeder_cache
        .save_verified_manifest(&manifest, std::slice::from_ref(&tk))
        .unwrap();
    seeder_cache
        .store_verified_bytes(&manifest.version, &artifact, &payload)
        .unwrap();

    // 1. Malicious peer flips 1 byte in chunk #1 -> immediately rejected with ChunkHashMismatch!
    let bad_part = dir.path().join("bad.part");
    let bad_res = download_artifact_chunked(
        &artifact,
        &bad_part,
        |chunk_idx, offset, len| {
            let cache = seeder_cache.clone();
            let b3 = artifact.blake3.clone();
            async move {
                let (_total, mut data) = cache.read_chunk(&b3, offset, len)?;
                if chunk_idx == 1 {
                    data[0] ^= 0xff; // Malicious bit flip!
                }
                Ok((data, UpdateDeliveryChannel::PeerP2p))
            }
        },
        |_| {},
    )
    .await;
    assert!(matches!(
        bad_res,
        Err(UpdaterError::ChunkHashMismatch { chunk_index: 1, .. })
    ));
    assert!(!bad_part.exists(), "corrupted .part must be deleted immediately");

    // 2. Honest P2P seeder delivers every verified chunk -> passes full BLAKE3 + SHA-256!
    let good_part = dir.path().join("good.part");
    let mut progress_steps = 0usize;
    let channel = download_artifact_chunked(
        &artifact,
        &good_part,
        |_chunk_idx, offset, len| {
            let cache = seeder_cache.clone();
            let b3 = artifact.blake3.clone();
            async move {
                let (_total, data) = cache.read_chunk(&b3, offset, len)?;
                Ok((data, UpdateDeliveryChannel::PeerP2p))
            }
        },
        |_| {
            progress_steps += 1;
        },
    )
    .await
    .unwrap();
    assert_eq!(channel, UpdateDeliveryChannel::PeerP2p);
    assert_eq!(progress_steps, artifact.chunk_hashes.len());

    let client_cache = ReleaseCache::open(dir.path().join("client-cache")).unwrap();
    let staged = client_cache
        .commit_verified_artifact(&manifest.version, &artifact, &good_part)
        .unwrap();
    assert_eq!(std::fs::read(&staged).unwrap(), payload);
}

#[test]
fn database_backup_and_artifact_key_inference() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("daemon.db");
    std::fs::write(&db, b"sqlite-db-bytes").unwrap();
    let bak = backup_database_before_update(&db, "0.1.1").unwrap();
    assert_eq!(bak.file_name().unwrap(), "daemon.db.pre-0.1.1.bak");
    assert_eq!(std::fs::read(&bak).unwrap(), b"sqlite-db-bytes");

    assert_eq!(
        infer_artifact_key("Rune-0.1.2-macos-universal.dmg"),
        Some("macos-universal-dmg")
    );
    assert_eq!(
        infer_artifact_key("Rune-0.1.2-linux-x86_64.tar.gz"),
        Some("linux-x86_64-tar")
    );
    assert_eq!(
        infer_artifact_key("rune-node-0.1.2-linux-x86_64.tar.gz"),
        Some("rune-node-linux-x86_64")
    );
    assert_eq!(
        infer_artifact_key("rune-node-0.1.2-linux-aarch64.tar.gz"),
        Some("rune-node-linux-aarch64")
    );
    assert_eq!(
        infer_artifact_key("Rune-0.1.2-windows-x86_64.zip"),
        Some("windows-x86_64-zip")
    );

    #[cfg(target_os = "macos")]
    {
        let info = detect_install_target_from_exe(std::path::Path::new(
            "/private/var/folders/xx/AppTranslocation/ABC/d/Rune.app/Contents/MacOS/rune",
        ))
        .unwrap();
        assert!(info.is_translocated_or_readonly);
        assert!(!info.writable);
    }
}
