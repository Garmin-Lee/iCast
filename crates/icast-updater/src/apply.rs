// SPDX-License-Identifier: GPL-3.0-only
//! Safe transactional replacement of an installed portable iCast directory.
//! Preserves user configuration (`settings.json`) and `logs/`, and rolls back
//! automatically if any file replacement fails.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{PendingUpdate, Result, UpdateError};

const BACKUP_DIR_NAME: &str = ".icast-update-backup";

fn is_preserved_relative(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    let name = first.as_os_str().to_string_lossy();
    if name.eq_ignore_ascii_case(BACKUP_DIR_NAME) || name.eq_ignore_ascii_case("logs") {
        return true;
    }
    if name.eq_ignore_ascii_case("settings.json") {
        return true;
    }
    if name.eq_ignore_ascii_case("resources") {
        if let Some(second) = comps.next() {
            if second.as_os_str().to_string_lossy().eq_ignore_ascii_case("kernel") {
                if let Some(third) = comps.next() {
                    let t = third.as_os_str().to_string_lossy();
                    if t.eq_ignore_ascii_case("logs") || t.eq_ignore_ascii_case("settings.json") {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn collect_files(root: &Path, base: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(base)
            .map_err(|e| UpdateError::InvalidArchive(e.to_string()))?
            .to_path_buf();
        if is_preserved_relative(&rel) {
            continue;
        }
        if meta.is_dir() {
            collect_files(&path, base, out)?;
        } else if meta.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

/// Applies an already-extracted, SHA-256-verified payload directory onto
/// `install_dir`. If any copy step fails, backed-up original files are restored.
pub fn apply_payload_transaction(install_dir: &Path, payload_dir: &Path) -> Result<()> {
    if !payload_dir.join("iCast.exe").is_file() {
        return Err(UpdateError::InvalidArchive(
            "更新包缺少 iCast.exe".to_string(),
        ));
    }
    if !payload_dir
        .join("resources")
        .join("kernel")
        .join("icast-core.exe")
        .is_file()
    {
        return Err(UpdateError::InvalidArchive(
            "更新包缺少 resources/kernel/icast-core.exe".to_string(),
        ));
    }

    fs::create_dir_all(install_dir)?;
    let backup_dir = install_dir.join(BACKUP_DIR_NAME);
    if backup_dir.exists() {
        fs::remove_dir_all(&backup_dir)?;
    }
    fs::create_dir_all(&backup_dir)?;

    let mut payload_files = Vec::new();
    collect_files(payload_dir, payload_dir, &mut payload_files)?;

    let mut backed_up: Vec<PathBuf> = Vec::new();
    let mut newly_added: Vec<PathBuf> = Vec::new();

    let copy_result: Result<()> = (|| {
        for rel in &payload_files {
            let src = payload_dir.join(rel);
            let dst = install_dir.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            if dst.exists() {
                let bkp = backup_dir.join(rel);
                if let Some(parent) = bkp.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&dst, &bkp)?;
                backed_up.push(rel.clone());
            } else {
                newly_added.push(rel.clone());
            }
            fs::copy(&src, &dst)?;
        }
        Ok(())
    })();

    if let Err(err) = copy_result {
        for rel in newly_added.iter().rev() {
            let _ = fs::remove_file(install_dir.join(rel));
        }
        for rel in backed_up.iter().rev() {
            let dst = install_dir.join(rel);
            let bkp = backup_dir.join(rel);
            let _ = fs::remove_file(&dst);
            if bkp.exists() {
                let _ = fs::rename(&bkp, &dst);
            }
        }
        let _ = fs::remove_dir_all(&backup_dir);
        return Err(err);
    }

    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}

/// Cleans up `pending_file` and the staged directory after a successful update.
pub fn cleanup_after_apply(pending_file: &Path, pending: &PendingUpdate) {
    let _ = fs::remove_file(pending_file);
    let payload = PathBuf::from(&pending.payload_dir);
    if let Some(version_dir) = payload.parent() {
        let _ = fs::remove_dir_all(version_dir);
    }
}
