use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{error::UpdaterError, manifest::verify_file_digests};

/// Arguments passed to the detached `rune apply-update` helper process (`ARCHITECTURE.md §11.3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyUpdateArgs {
    pub artifact: PathBuf,
    pub target: PathBuf,
    pub wait_pid: u32,
    pub expected_blake3: String,
    pub expected_sha256: String,
}

/// Detected installation location & writability of the running Rune binary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallTargetInfo {
    pub target_path: PathBuf,
    pub is_translocated_or_readonly: bool,
    pub writable: bool,
    pub reason: Option<String>,
}

/// Outcome of requesting the app to apply a verified update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyLaunchOutcome {
    /// Detached helper process was copied to temp and spawned; the caller should now cleanly exit!
    HelperSpawned {
        helper_pid: u32,
        target_path: PathBuf,
    },
    /// macOS App Translocation / read-only volume / insufficient permissions:
    /// opened the verified `.dmg` or archive in Finder/file manager for manual drag-to-Applications.
    ManualFallbackOpened {
        artifact_path: PathBuf,
        reason: String,
    },
}

/// Creates a pre-update SQLite database backup (`daemon.db.pre-<current_version>.bak`)
/// before running migrations of the incoming version (`ARCHITECTURE.md §11.3`).
pub fn backup_database_before_update(
    db_path: &Path,
    current_version: &str,
) -> Result<PathBuf, UpdaterError> {
    if !db_path.is_file() {
        return Err(UpdaterError::ApplyFailed(format!(
            "database file not found at {}",
            db_path.display()
        )));
    }
    let safe_ver: String = current_version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let filename = db_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("daemon.db");
    let backup_path = db_path.with_file_name(format!("{filename}.pre-{safe_ver}.bak"));
    let tmp_path = db_path.with_file_name(format!("{filename}.pre-{safe_ver}.bak.tmp"));
    fs::copy(db_path, &tmp_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_path, &backup_path)?;
    Ok(backup_path)
}

/// Securely overwrites and deletes all pre-update SQLite backup files (`<db>.pre-*.bak*`)
/// during Duress / Account wipe so old encrypted snapshots never survive on disk.
pub fn purge_database_backups(db_path: &Path) -> usize {
    let Some(dir) = db_path.parent() else {
        return 0;
    };
    let base = db_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("daemon.db");
    let prefix = format!("{base}.pre-");
    let mut removed = 0usize;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with(&prefix) && (name.ends_with(".bak") || name.ends_with(".bak.tmp")) {
                // Overwrite file contents with zeros before unlinking.
                if let Ok(meta) = fs::metadata(&path)
                    && let Ok(mut f) = fs::OpenOptions::new().write(true).open(&path)
                {
                    use std::io::Write;
                    let zeros = vec![0u8; 64 * 1024];
                    let mut remaining = meta.len() as usize;
                    while remaining > 0 {
                        let chunk = remaining.min(zeros.len());
                        if f.write_all(&zeros[..chunk]).is_err() {
                            break;
                        }
                        remaining -= chunk;
                    }
                    let _ = f.sync_all();
                }
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// Inspects the running binary path to determine the swap target and detect macOS edge cases
/// (App Translocation, running straight out of a read-only `.dmg` volume, or unwritable `/Applications`).
pub fn detect_install_target() -> Result<InstallTargetInfo, UpdaterError> {
    let exe = std::env::current_exe()?;
    detect_install_target_from_exe(&exe)
}

pub fn detect_install_target_from_exe(exe: &Path) -> Result<InstallTargetInfo, UpdaterError> {
    #[cfg(target_os = "macos")]
    {
        // Walk up from `Rune.app/Contents/MacOS/rune` to `Rune.app`
        let app_bundle = exe
            .ancestors()
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
            .map(Path::to_path_buf);

        let target = app_bundle.unwrap_or_else(|| exe.to_path_buf());
        let path_str = target.to_string_lossy();

        if path_str.contains("/AppTranslocation/") {
            return Ok(InstallTargetInfo {
                target_path: target,
                is_translocated_or_readonly: true,
                writable: false,
                reason: Some(
                    "macOS App Translocation detected; move Rune.app to /Applications or install from the opened DMG"
                        .into(),
                ),
            });
        }
        if path_str.starts_with("/Volumes/") {
            return Ok(InstallTargetInfo {
                target_path: target,
                is_translocated_or_readonly: true,
                writable: false,
                reason: Some("Rune is running directly from a mounted read-only disk image".into()),
            });
        }
        let parent = target.parent().unwrap_or_else(|| Path::new("/Applications"));
        let writable = is_dir_writable(parent);
        let reason = if writable {
            None
        } else {
            Some(format!(
                "insufficient write permissions for {}",
                parent.display()
            ))
        };
        Ok(InstallTargetInfo {
            target_path: target,
            is_translocated_or_readonly: false,
            writable,
            reason,
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        let target_dir = exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let writable = is_dir_writable(&target_dir);
        let reason = if writable {
            None
        } else {
            Some(format!(
                "insufficient write permissions for {}",
                target_dir.display()
            ))
        };
        Ok(InstallTargetInfo {
            target_path: target_dir,
            is_translocated_or_readonly: false,
            writable,
            reason,
        })
    }
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rune-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Copies the current multi-call `rune` binary into temp space and spawns `rune apply-update`
/// detached so the current process can shut down cleanly before the bundle swap (`ARCHITECTURE.md §11.3`).
pub fn spawn_detached_updater(
    artifact_path: &Path,
    expected_blake3: &str,
    expected_sha256: &str,
) -> Result<ApplyLaunchOutcome, UpdaterError> {
    verify_file_digests(artifact_path, expected_blake3, expected_sha256)?;

    let target_info = detect_install_target()?;
    if target_info.is_translocated_or_readonly || !target_info.writable {
        let reason = target_info
            .reason
            .unwrap_or_else(|| "target installation path is not writable".into());
        open_artifact_in_os(artifact_path);
        return Ok(ApplyLaunchOutcome::ManualFallbackOpened {
            artifact_path: artifact_path.to_path_buf(),
            reason,
        });
    }

    // Also detect dev runs (`cargo run` / `target/debug` / non-bundle binary on macOS)
    #[cfg(target_os = "macos")]
    if target_info.target_path.extension().and_then(|e| e.to_str()) != Some("app") {
        open_artifact_in_os(artifact_path);
        return Ok(ApplyLaunchOutcome::ManualFallbackOpened {
            artifact_path: artifact_path.to_path_buf(),
            reason: "Running outside a .app bundle — opened verified DMG in Finder".into(),
        });
    }

    let current_exe = std::env::current_exe()?;
    let pid = std::process::id();
    let helper_name = if cfg!(windows) {
        format!("rune-apply-update-{pid}.exe")
    } else {
        format!("rune-apply-update-{pid}")
    };
    // Create a private mode-0700 randomized temp directory (prevents `/tmp` symlink TOCTOU).
    let helper_dir = tempfile::Builder::new()
        .prefix("rune-updater-")
        .rand_bytes(12)
        .tempdir()?
        .keep();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&helper_dir, fs::Permissions::from_mode(0o700));
    }
    let helper_path = helper_dir.join(helper_name);
    fs::copy(&current_exe, &helper_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&helper_path, fs::Permissions::from_mode(0o700));
    }

    let child = Command::new(&helper_path)
        .arg("apply-update")
        .arg("--artifact")
        .arg(artifact_path)
        .arg("--target")
        .arg(&target_info.target_path)
        .arg("--wait-pid")
        .arg(pid.to_string())
        .arg("--blake3")
        .arg(expected_blake3)
        .arg("--sha256")
        .arg(expected_sha256)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| UpdaterError::ApplyFailed(format!("failed to spawn update helper: {e}")))?;

    Ok(ApplyLaunchOutcome::HelperSpawned {
        helper_pid: child.id(),
        target_path: target_info.target_path,
    })
}

fn open_artifact_in_os(artifact_path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg(artifact_path).spawn();
    #[cfg(target_os = "linux")]
    let _ = Command::new("xdg-open")
        .arg(artifact_path.parent().unwrap_or(artifact_path))
        .spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer")
        .arg(artifact_path.parent().unwrap_or(artifact_path))
        .spawn();
}

/// Executes inside the detached `/tmp/rune-apply-update-<pid>` process (`ARCHITECTURE.md §11.3`).
pub fn run_apply_update_helper(args: ApplyUpdateArgs) -> Result<(), UpdaterError> {
    // 1. Wait cleanly for the parent Rune process & embedded daemon to exit.
    wait_for_pid_exit(args.wait_pid, Duration::from_secs(20));

    // 2. Re-verify BOTH BLAKE3 and SHA-256 of the staged artifact (TOCTOU defense).
    verify_file_digests(&args.artifact, &args.expected_blake3, &args.expected_sha256)?;

    // 3. Platform-specific atomic swap with automatic rollback on failure.
    #[cfg(target_os = "macos")]
    {
        apply_macos_dmg(&args.artifact, &args.target)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        apply_linux_archive(&args.artifact, &args.target)?;
    }
    #[cfg(target_os = "windows")]
    {
        apply_windows_zip(&args.artifact, &args.target)?;
    }

    Ok(())
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    if pid == 0 {
        return;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_process_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn is_process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
}

#[cfg(target_os = "macos")]
fn extract_codesign_team_id(app_path: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app_path)
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stderr.lines() {
        if let Some(rest) = line.strip_prefix("TeamIdentifier=") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() && trimmed != "not set" {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn apply_macos_dmg(dmg_path: &Path, target_app: &Path) -> Result<(), UpdaterError> {
    let mount_dir = tempfile::Builder::new()
        .prefix("rune-dmg-mount-")
        .rand_bytes(12)
        .tempdir()?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(mount_dir.path(), fs::Permissions::from_mode(0o700));
    }
    let mount_point = mount_dir.path().to_path_buf();

    let attach = Command::new("/usr/bin/hdiutil")
        .arg("attach")
        .arg(dmg_path)
        .args(["-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount_point)
        .output()
        .map_err(|e| UpdaterError::ApplyFailed(format!("hdiutil attach failed: {e}")))?;

    if !attach.status.success() {
        let _ = fs::remove_dir_all(&mount_point);
        return Err(UpdaterError::ApplyFailed(format!(
            "hdiutil attach exited with {}: {}",
            attach.status,
            String::from_utf8_lossy(&attach.stderr)
        )));
    }

    let swap_result = (|| -> Result<(), UpdaterError> {
        let mounted_app = find_app_bundle(&mount_point).ok_or_else(|| {
            UpdaterError::ApplyFailed("no .app bundle found inside mounted DMG".into())
        })?;

        // Verify bundle signature integrity (`codesign --verify --deep --strict`)
        let verify = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&mounted_app)
            .output()
            .map_err(|e| UpdaterError::ApplyFailed(format!("codesign verify error: {e}")))?;
        if !verify.status.success() {
            return Err(UpdaterError::ApplyFailed(format!(
                "new app bundle failed codesign verification: {}",
                String::from_utf8_lossy(&verify.stderr)
            )));
        }

        // If the currently installed bundle has a real Apple Team ID, require exact Team ID match!
        if target_app.exists()
            && let Some(expected_team) = extract_codesign_team_id(target_app)
        {
            let new_team = extract_codesign_team_id(&mounted_app);
            if new_team.as_deref() != Some(expected_team.as_str()) {
                return Err(UpdaterError::ApplyFailed(format!(
                    "Apple Team ID mismatch: expected {expected_team}, got {new_team:?}"
                )));
            }
        }

        // Atomic rollback-protected swap: `Rune.app -> Rune.app.bak`, `ditto new -> Rune.app`
        let backup_app = target_app.with_extension("app.bak");
        if backup_app.exists() {
            let _ = fs::remove_dir_all(&backup_app);
        }
        let had_existing = target_app.exists();
        if had_existing {
            fs::rename(target_app, &backup_app)?;
        }

        let copy_res = Command::new("/usr/bin/ditto")
            .arg(&mounted_app)
            .arg(target_app)
            .output();

        match copy_res {
            Ok(out) if out.status.success() => {
                if backup_app.exists() {
                    let _ = fs::remove_dir_all(&backup_app);
                }
                Ok(())
            }
            Ok(out) => {
                let _ = fs::remove_dir_all(target_app);
                if had_existing && backup_app.exists() {
                    let _ = fs::rename(&backup_app, target_app);
                }
                Err(UpdaterError::ApplyFailed(format!(
                    "ditto failed (rolled back): {}",
                    String::from_utf8_lossy(&out.stderr)
                )))
            }
            Err(e) => {
                let _ = fs::remove_dir_all(target_app);
                if had_existing && backup_app.exists() {
                    let _ = fs::rename(&backup_app, target_app);
                }
                Err(UpdaterError::ApplyFailed(format!(
                    "ditto spawn failed (rolled back): {e}"
                )))
            }
        }
    })();

    // Always detach DMG cleanly
    let detach = Command::new("/usr/bin/hdiutil")
        .arg("detach")
        .arg(&mount_point)
        .status();
    if !detach.map(|s| s.success()).unwrap_or(false) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&mount_point)
            .status();
    }
    let _ = fs::remove_dir_all(&mount_point);

    swap_result?;

    // Relaunch updated Rune.app
    let _ = Command::new("/usr/bin/open")
        .arg("-n")
        .arg(target_app)
        .spawn();

    Ok(())
}

#[cfg(target_os = "macos")]
fn find_app_bundle(mount_point: &Path) -> Option<PathBuf> {
    let preferred = mount_point.join("Rune.app");
    if preferred.is_dir() {
        return Some(preferred);
    }
    let entries = fs::read_dir(mount_point).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("app") {
            return Some(p);
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn apply_linux_archive(archive_path: &Path, target_dir: &Path) -> Result<(), UpdaterError> {
    let stage_dir = tempfile::Builder::new()
        .prefix("rune-linux-stage-")
        .rand_bytes(12)
        .tempdir()?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(stage_dir.path(), fs::Permissions::from_mode(0o700));
    }
    let staging = stage_dir.path().to_path_buf();

    let extract = Command::new("tar")
        .arg("-xzf")
        .arg(archive_path)
        .arg("-C")
        .arg(&staging)
        .output()
        .map_err(|e| UpdaterError::ApplyFailed(format!("tar extract failed: {e}")))?;
    if !extract.status.success() {
        let _ = fs::remove_dir_all(&staging);
        return Err(UpdaterError::ApplyFailed(format!(
            "tar extract failed: {}",
            String::from_utf8_lossy(&extract.stderr)
        )));
    }

    // Locate extracted root (archive may contain a single top-level directory)
    let src_root = find_extracted_root(&staging);
    let new_bin = src_root.join("rune");
    if !new_bin.is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err(UpdaterError::ApplyFailed(
            "extracted archive does not contain 'rune' binary".into(),
        ));
    }

    let target_bin = target_dir.join("rune");
    let backup_bin = target_dir.join("rune.bak");
    if target_bin.exists() {
        let _ = fs::rename(&target_bin, &backup_bin);
    }
    if let Err(e) = fs::copy(&new_bin, &target_bin) {
        if backup_bin.exists() {
            let _ = fs::rename(&backup_bin, &target_bin);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(UpdaterError::ApplyFailed(format!(
            "failed to replace rune binary (rolled back): {e}"
        )));
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&target_bin, fs::Permissions::from_mode(0o755));
    }
    let _ = fs::remove_file(&backup_bin);

    // Also update bundled web/ directory if present
    let new_web = src_root.join("web");
    if new_web.is_dir() {
        let target_web = target_dir.join("web");
        let backup_web = target_dir.join("web.bak");
        let _ = fs::remove_dir_all(&backup_web);
        if target_web.exists() {
            let _ = fs::rename(&target_web, &backup_web);
        }
        if copy_dir_recursive(&new_web, &target_web).is_ok() {
            let _ = fs::remove_dir_all(&backup_web);
        } else if backup_web.exists() {
            let _ = fs::remove_dir_all(&target_web);
            let _ = fs::rename(&backup_web, &target_web);
        }
    }

    let _ = fs::remove_dir_all(&staging);
    let _ = Command::new(&target_bin).spawn();
    Ok(())
}

#[cfg(target_os = "windows")]
fn apply_windows_zip(zip_path: &Path, target_dir: &Path) -> Result<(), UpdaterError> {
    let stage_dir = tempfile::Builder::new()
        .prefix("rune-win-stage-")
        .rand_bytes(12)
        .tempdir()?;
    let staging = stage_dir.path().to_path_buf();

    // Prefer native `tar.exe` (zero shell parsing); fall back to PowerShell with `-LiteralPath`
    // reading paths strictly from environment variables (eliminates PowerShell command injection).
    let tar_ok = Command::new("tar.exe")
        .arg("-xf")
        .arg(zip_path)
        .arg("-C")
        .arg(&staging)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !tar_ok {
        let out = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Expand-Archive -LiteralPath $env:RUNE_UPD_ZIP -DestinationPath $env:RUNE_UPD_STAGE -Force",
            ])
            .env("RUNE_UPD_ZIP", zip_path)
            .env("RUNE_UPD_STAGE", &staging)
            .output()
            .map_err(|e| UpdaterError::ApplyFailed(format!("Expand-Archive failed: {e}")))?;
        if !out.status.success() {
            return Err(UpdaterError::ApplyFailed(format!(
                "Expand-Archive failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )));
        }
    }

    let src_root = find_extracted_root(&staging);
    let new_bin = src_root.join("rune.exe");
    if !new_bin.is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err(UpdaterError::ApplyFailed(
            "extracted ZIP does not contain rune.exe".into(),
        ));
    }

    let target_bin = target_dir.join("rune.exe");
    let backup_bin = target_dir.join("rune.exe.bak");
    if target_bin.exists() {
        let _ = fs::rename(&target_bin, &backup_bin);
    }
    if let Err(e) = fs::copy(&new_bin, &target_bin) {
        if backup_bin.exists() {
            let _ = fs::rename(&backup_bin, &target_bin);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(UpdaterError::ApplyFailed(format!(
            "failed to replace rune.exe (rolled back): {e}"
        )));
    }
    let _ = fs::remove_file(&backup_bin);

    let new_web = src_root.join("web");
    if new_web.is_dir() {
        let target_web = target_dir.join("web");
        let backup_web = target_dir.join("web.bak");
        let _ = fs::remove_dir_all(&backup_web);
        if target_web.exists() {
            let _ = fs::rename(&target_web, &backup_web);
        }
        if copy_dir_recursive(&new_web, &target_web).is_ok() {
            let _ = fs::remove_dir_all(&backup_web);
        } else if backup_web.exists() {
            let _ = fs::remove_dir_all(&target_web);
            let _ = fs::rename(&backup_web, &target_web);
        }
    }

    let _ = fs::remove_dir_all(&staging);
    let _ = Command::new(&target_bin).spawn();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn find_extracted_root(staging: &Path) -> PathBuf {
    if staging.join("rune").is_file() || staging.join("rune.exe").is_file() {
        return staging.to_path_buf();
    }
    if let Ok(entries) = fs::read_dir(staging) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && (p.join("rune").is_file() || p.join("rune.exe").is_file()) {
                return p;
            }
        }
    }
    staging.to_path_buf()
}

#[cfg(not(target_os = "macos"))]
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}
