use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use deployer::DeployError;
use flate2::read::MultiGzDecoder;
use tar::Archive;

use super::entry::extract_entry;
use super::stream::{BoundedReader, PrefixReader, read_up_to};
use crate::layout::{LayerBlob, VerifyingReader};
use crate::safety::{ExtractionBudget, ensure_no_symlink_ancestors, open_regular_nofollow};

const MIN_STREAM_CAP_BYTES: u64 = 64 * 1024 * 1024;

/// Restrictive directory modes deferred until extraction and post-extract writes complete.
#[derive(Debug, Default)]
pub struct DeferredDirModes {
    pub(super) modes: BTreeMap<PathBuf, u32>,
}

impl DeferredDirModes {
    pub fn remove_path(&mut self, path: &Path) {
        self.modes.retain(|key, _| !key.starts_with(path));
    }

    pub(super) fn remove_strict_descendants(&mut self, dir: &Path) {
        self.modes
            .retain(|key, _| key == dir || !key.starts_with(dir));
    }
}

/// Unpack digest-verified OCI tar/tar.gz layers into `rootfs_dir` and apply deferred modes.
pub fn extract_layers(
    layers: &[LayerBlob],
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<(), DeployError> {
    let deferred = extract_layers_deferred(layers, rootfs_dir, budget)?;
    apply_deferred_dir_modes(deferred)
}

/// Unpack digest-verified OCI layers while leaving restrictive directory modes deferred.
pub fn extract_layers_deferred(
    layers: &[LayerBlob],
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<DeferredDirModes, DeployError> {
    ensure_no_symlink_ancestors(rootfs_dir, Path::new(""))?;
    let mut deferred = DeferredDirModes::default();
    for layer in layers {
        extract_single_layer(layer, rootfs_dir, budget, &mut deferred)?;
    }
    Ok(deferred)
}

/// Unpack a single tar or gzip-compressed tar file under `budget` with deferred directory modes.
pub fn extract_tar_file(
    tar_path: &Path,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<DeferredDirModes, DeployError> {
    ensure_no_symlink_ancestors(rootfs_dir, Path::new(""))?;
    let mut file = open_regular_nofollow(tar_path)?;
    let mut magic = [0_u8; 2];
    let magic_len = read_up_to(&mut file, &mut magic)?;
    let is_gzip = magic_len == 2 && magic == [0x1f, 0x8b];
    let prefixed = PrefixReader {
        prefix: magic,
        pos: 0,
        len: magic_len,
        inner: file,
    };
    let stream_cap = budget
        .remaining_bytes()
        .saturating_add(MIN_STREAM_CAP_BYTES);
    let mut deferred = DeferredDirModes::default();
    if is_gzip {
        let bounded = BoundedReader::new(MultiGzDecoder::new(prefixed), stream_cap);
        let _ = unpack_tar_stream(bounded, rootfs_dir, budget, &mut deferred)?;
    } else {
        let bounded = BoundedReader::new(prefixed, stream_cap);
        let _ = unpack_tar_stream(bounded, rootfs_dir, budget, &mut deferred)?;
    }
    Ok(deferred)
}

/// Apply deferred restrictive directory modes deepest-first while keeping owner read/exec bits.
pub fn apply_deferred_dir_modes(deferred: DeferredDirModes) -> Result<(), DeployError> {
    let mut entries: Vec<(PathBuf, u32)> = deferred.modes.into_iter().collect();
    entries.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
    for (dir_path, mode) in entries {
        if let Ok(meta) = fs::symlink_metadata(&dir_path)
            && !meta.file_type().is_symlink()
            && meta.is_dir()
        {
            fs::set_permissions(
                &dir_path,
                fs::Permissions::from_mode((mode & 0o0777) | 0o500),
            )
            .map_err(|_| DeployError::Unavailable)?;
        }
    }
    Ok(())
}

fn extract_single_layer(
    layer: &LayerBlob,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
    deferred: &mut DeferredDirModes,
) -> Result<(), DeployError> {
    let blob_cap = budget.max_bytes().max(MIN_STREAM_CAP_BYTES);
    let mut verifying = VerifyingReader::open(layer, blob_cap)?;
    let mut magic = [0_u8; 2];
    let magic_len = read_up_to(&mut verifying, &mut magic)?;
    let is_gzip = magic_len == 2 && magic == [0x1f, 0x8b];
    let prefixed = PrefixReader {
        prefix: magic,
        pos: 0,
        len: magic_len,
        inner: verifying,
    };
    // Cap decoded stream size to prevent gzip/tar-header decompression bombs.
    let stream_cap = budget
        .remaining_bytes()
        .saturating_add(MIN_STREAM_CAP_BYTES);
    if is_gzip {
        let bounded = BoundedReader::new(MultiGzDecoder::new(prefixed), stream_cap);
        let bounded = unpack_tar_stream(bounded, rootfs_dir, budget, deferred)?;
        bounded.into_inner().into_inner().inner.finish()
    } else {
        let bounded = BoundedReader::new(prefixed, stream_cap);
        let bounded = unpack_tar_stream(bounded, rootfs_dir, budget, deferred)?;
        bounded.into_inner().inner.finish()
    }
}

fn unpack_tar_stream<R: Read>(
    reader: R,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
    deferred: &mut DeferredDirModes,
) -> Result<R, DeployError> {
    let mut archive = Archive::new(reader);
    {
        let entries = archive.entries().map_err(|_| DeployError::Invalid)?;
        for entry in entries {
            let entry = entry.map_err(|_| DeployError::Invalid)?;
            extract_entry(entry, rootfs_dir, budget, deferred)?;
        }
    }
    Ok(archive.into_inner())
}
