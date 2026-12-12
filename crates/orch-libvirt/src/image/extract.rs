use std::fs::{self, File, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use flate2::read::GzDecoder;
use orch_runtime::RuntimeError;
use tar::{Archive, EntryType};

use super::safety::{
    ensure_file_sha256, ensure_no_symlink_ancestors, ensure_symlink_contained, handle_whiteout,
    remove_existing, sanitize_relative_path,
};

const MAX_EXTRACTION_ENTRIES: u64 = 250_000;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExtractionBudget {
    pub remaining_bytes: u64,
    pub remaining_entries: u64,
}

impl ExtractionBudget {
    pub fn new(max_bytes: u64) -> Self {
        Self {
            remaining_bytes: max_bytes,
            remaining_entries: MAX_EXTRACTION_ENTRIES,
        }
    }

    fn take_entry(&mut self) -> Result<(), RuntimeError> {
        self.remaining_entries = self
            .remaining_entries
            .checked_sub(1)
            .ok_or_else(|| RuntimeError::Backend("OCI rootfs entry limit exceeded".to_owned()))?;
        Ok(())
    }

    fn take_bytes(&mut self, bytes: u64) -> Result<(), RuntimeError> {
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(bytes)
            .ok_or_else(|| RuntimeError::Backend("OCI rootfs disk budget exceeded".to_owned()))?;
        Ok(())
    }
}

pub(crate) fn extract_layer_archive(
    archive_path: &Path,
    expected_sha256: Option<&str>,
    is_gzip: bool,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<(), RuntimeError> {
    if let Some(expected) = expected_sha256 {
        ensure_file_sha256(archive_path, expected)?;
    }
    let file =
        File::open(archive_path).map_err(|error| RuntimeError::io("open OCI layer", error))?;
    if is_gzip {
        let mut archive = Archive::new(GzDecoder::new(file));
        apply_entries(&mut archive, rootfs_dir, budget)
    } else {
        let mut archive = Archive::new(file);
        apply_entries(&mut archive, rootfs_dir, budget)
    }
}

fn apply_entries<R: Read>(
    archive: &mut Archive<R>,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<(), RuntimeError> {
    let entries = archive
        .entries()
        .map_err(|error| RuntimeError::io("read OCI layer entries", error))?;
    for entry in entries {
        let mut entry = entry.map_err(|error| RuntimeError::io("read OCI layer entry", error))?;
        let raw_path = entry
            .path()
            .map_err(|error| RuntimeError::io("read OCI entry path", error))?
            .into_owned();
        let relative = sanitize_relative_path(&raw_path)?;
        if relative.as_os_str().is_empty() || handle_whiteout(rootfs_dir, &relative)? {
            continue;
        }
        budget.take_entry()?;
        let parent_rel = relative.parent().unwrap_or_else(|| Path::new(""));
        ensure_no_symlink_ancestors(rootfs_dir, parent_rel, true)?;
        let destination = rootfs_dir.join(&relative);
        extract_entry(&mut entry, &relative, &destination, rootfs_dir, budget)?;
    }
    Ok(())
}

fn extract_entry<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    relative: &Path,
    destination: &Path,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<(), RuntimeError> {
    // Strip setuid, setgid, and sticky bits so untrusted images cannot stage privileged host files.
    let raw_mode = entry.header().mode().unwrap_or(0o644) & 0o0777;
    match entry.header().entry_type() {
        EntryType::Directory => {
            if let Ok(meta) = fs::symlink_metadata(destination)
                && (meta.file_type().is_symlink() || !meta.is_dir())
            {
                remove_existing(destination)?;
            }
            if destination.symlink_metadata().is_err() {
                fs::create_dir(destination)
                    .map_err(|error| RuntimeError::io("create OCI rootfs directory", error))?;
            }
            let dir_mode = raw_mode | 0o700;
            fs::set_permissions(destination, Permissions::from_mode(dir_mode))
                .map_err(|error| RuntimeError::io("set OCI directory permissions", error))?;
        }
        EntryType::Regular | EntryType::Continuous => {
            let size = entry
                .header()
                .size()
                .map_err(|_| RuntimeError::Backend("invalid OCI layer entry size".to_owned()))?;
            budget.take_bytes(size)?;
            if destination.symlink_metadata().is_ok() {
                remove_existing(destination)?;
            }
            let mut out = File::create(destination)
                .map_err(|error| RuntimeError::io("create OCI rootfs file", error))?;
            let copied = io::copy(&mut entry.take(size.saturating_add(1)), &mut out)
                .map_err(|error| RuntimeError::io("extract OCI rootfs file", error))?;
            if copied != size {
                return Err(RuntimeError::Backend(
                    "OCI layer file size did not match tar header".to_owned(),
                ));
            }
            fs::set_permissions(destination, Permissions::from_mode(raw_mode))
                .map_err(|error| RuntimeError::io("set OCI file permissions", error))?;
        }
        EntryType::Symlink => {
            let target = entry
                .link_name()
                .map_err(|error| RuntimeError::io("read OCI symlink target", error))?
                .ok_or_else(|| RuntimeError::Backend("OCI symlink missing target".to_owned()))?;
            ensure_symlink_contained(relative, &target)?;
            if destination.symlink_metadata().is_ok() {
                remove_existing(destination)?;
            }
            std::os::unix::fs::symlink(&target, destination)
                .map_err(|error| RuntimeError::io("create OCI rootfs symlink", error))?;
        }
        EntryType::Link => {
            let target = entry
                .link_name()
                .map_err(|error| RuntimeError::io("read OCI hardlink target", error))?
                .ok_or_else(|| RuntimeError::Backend("OCI hardlink missing target".to_owned()))?;
            let target_rel = sanitize_relative_path(&target)?;
            let target_parent = target_rel.parent().unwrap_or_else(|| Path::new(""));
            if !ensure_no_symlink_ancestors(rootfs_dir, target_parent, false)? {
                return Err(RuntimeError::Backend(
                    "OCI hardlink target does not exist inside rootfs".to_owned(),
                ));
            }
            let target_abs = rootfs_dir.join(&target_rel);
            let target_meta = fs::symlink_metadata(&target_abs)
                .map_err(|error| RuntimeError::io("inspect OCI hardlink target", error))?;
            if target_meta.file_type().is_symlink() || !target_meta.is_file() {
                return Err(RuntimeError::Backend(
                    "OCI hardlink target must be a regular file inside rootfs".to_owned(),
                ));
            }
            if destination.symlink_metadata().is_ok() {
                remove_existing(destination)?;
            }
            fs::hard_link(&target_abs, destination)
                .map_err(|error| RuntimeError::io("create OCI rootfs hardlink", error))?;
        }
        _ => {
            return Err(RuntimeError::Backend(
                "OCI layer contains unsupported special device or FIFO node".to_owned(),
            ));
        }
    }
    Ok(())
}
