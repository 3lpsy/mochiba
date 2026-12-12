use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::Path;

use deployer::DeployError;
use tar::{Entry, EntryType};

use super::layers::DeferredDirModes;
use super::stream::copy_exact_len;
use crate::safety::{
    ExtractionBudget, WhiteoutAction, apply_opaque_dir, apply_whiteout_entry, classify_whiteout,
    ensure_no_symlink_ancestors, ensure_symlink_contained, remove_path_nofollow,
    sanitize_relative_path,
};

pub(super) fn extract_entry<R: Read>(
    entry: Entry<'_, R>,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
    deferred: &mut DeferredDirModes,
) -> Result<(), DeployError> {
    budget.charge_entry()?;
    let entry_type = entry.header().entry_type();
    if matches!(entry_type, EntryType::XGlobalHeader | EntryType::XHeader) {
        return Ok(());
    }
    let raw_path = entry.path().map_err(|_| DeployError::Invalid)?;
    let rel = sanitize_relative_path(&raw_path)?;
    if rel.as_os_str().is_empty() {
        return Ok(());
    }
    let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
    if let Some(name) = rel.file_name() {
        match classify_whiteout(name)? {
            WhiteoutAction::OpaqueDir => {
                apply_opaque_dir(rootfs_dir, parent_rel)?;
                deferred.remove_strict_descendants(&rootfs_dir.join(parent_rel));
                return Ok(());
            }
            WhiteoutAction::DeleteEntry(target) => {
                apply_whiteout_entry(rootfs_dir, parent_rel, target)?;
                deferred.remove_path(&rootfs_dir.join(parent_rel).join(target));
                return Ok(());
            }
            WhiteoutAction::IgnoreMeta => return Ok(()),
            WhiteoutAction::None => {}
        }
    }

    ensure_no_symlink_ancestors(rootfs_dir, parent_rel)?;
    let stripped_mode = entry.header().mode().unwrap_or(0o644) & 0o0777;
    let dest = rootfs_dir.join(&rel);

    match entry_type {
        EntryType::Directory => {
            extract_dir_entry(rootfs_dir, parent_rel, &dest, stripped_mode, deferred)
        }
        EntryType::Regular | EntryType::Continuous => extract_regular_entry(
            entry,
            rootfs_dir,
            parent_rel,
            &dest,
            stripped_mode,
            budget,
            deferred,
        ),
        EntryType::Symlink => {
            let target = entry
                .link_name()
                .map_err(|_| DeployError::Invalid)?
                .ok_or(DeployError::Invalid)?;
            ensure_symlink_contained(&rel, &target)?;
            ensure_parent_dirs(rootfs_dir, parent_rel)?;
            remove_path_nofollow(&dest)?;
            deferred.remove_path(&dest);
            symlink(&target, &dest).map_err(|_| DeployError::Unavailable)
        }
        EntryType::Link => {
            let target = entry
                .link_name()
                .map_err(|_| DeployError::Invalid)?
                .ok_or(DeployError::Invalid)?;
            let target_rel = sanitize_relative_path(&target)?;
            if target_rel.as_os_str().is_empty() {
                return Err(DeployError::Invalid);
            }
            ensure_no_symlink_ancestors(rootfs_dir, &target_rel)?;
            let target_path = rootfs_dir.join(&target_rel);
            let meta = fs::symlink_metadata(&target_path).map_err(|_| DeployError::Invalid)?;
            if !meta.file_type().is_file() {
                return Err(DeployError::Invalid);
            }
            ensure_parent_dirs(rootfs_dir, parent_rel)?;
            remove_path_nofollow(&dest)?;
            deferred.remove_path(&dest);
            fs::hard_link(&target_path, &dest).map_err(|_| DeployError::Unavailable)
        }
        _ => Err(DeployError::Invalid),
    }
}

fn extract_dir_entry(
    rootfs_dir: &Path,
    parent_rel: &Path,
    dest: &Path,
    stripped_mode: u32,
    deferred: &mut DeferredDirModes,
) -> Result<(), DeployError> {
    ensure_parent_dirs(rootfs_dir, parent_rel)?;
    if let Ok(meta) = fs::symlink_metadata(dest)
        && (meta.file_type().is_symlink() || !meta.is_dir())
    {
        remove_path_nofollow(dest)?;
    }
    if fs::symlink_metadata(dest).is_err() {
        fs::DirBuilder::new()
            .mode(stripped_mode | 0o700)
            .create(dest)
            .map_err(|_| DeployError::Unavailable)?;
    }
    if stripped_mode & 0o700 == 0o700 {
        deferred.modes.remove(dest);
        fs::set_permissions(dest, fs::Permissions::from_mode(stripped_mode))
            .map_err(|_| DeployError::Unavailable)?;
    } else {
        deferred.modes.insert(dest.to_path_buf(), stripped_mode);
    }
    Ok(())
}

fn extract_regular_entry<R: Read>(
    mut entry: Entry<'_, R>,
    rootfs_dir: &Path,
    parent_rel: &Path,
    dest: &Path,
    stripped_mode: u32,
    budget: &mut ExtractionBudget,
    deferred: &mut DeferredDirModes,
) -> Result<(), DeployError> {
    let expected_len = entry.header().size().map_err(|_| DeployError::Invalid)?;
    budget.charge_bytes(expected_len)?;
    ensure_parent_dirs(rootfs_dir, parent_rel)?;
    remove_path_nofollow(dest)?;
    deferred.remove_path(dest);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(stripped_mode | 0o600)
        .open(dest)
        .map_err(|_| DeployError::Unavailable)?;
    copy_exact_len(&mut entry, &mut file, expected_len)?;
    drop(file);
    // Keep owner read on non-empty files so unprivileged mkfs.ext4 can read them.
    let final_mode = if expected_len > 0 {
        stripped_mode | 0o400
    } else {
        stripped_mode
    };
    fs::set_permissions(dest, fs::Permissions::from_mode(final_mode))
        .map_err(|_| DeployError::Unavailable)
}

fn ensure_parent_dirs(rootfs_dir: &Path, parent_rel: &Path) -> Result<(), DeployError> {
    let mut cursor = rootfs_dir.to_path_buf();
    for component in parent_rel.components() {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(DeployError::Invalid);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .mode(0o755)
                    .create(&cursor)
                    .map_err(|_| DeployError::Unavailable)?;
            }
            Err(_) => return Err(DeployError::Unavailable),
        }
    }
    Ok(())
}
