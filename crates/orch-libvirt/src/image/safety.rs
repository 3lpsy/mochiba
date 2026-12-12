use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use orch_runtime::RuntimeError;
use sha2::{Digest, Sha256};

/// Walk every component of `relative` under `rootfs_dir` without ever traversing a symlink.
pub(crate) fn ensure_no_symlink_ancestors(
    rootfs_dir: &Path,
    relative: &Path,
    create_missing: bool,
) -> Result<bool, RuntimeError> {
    let mut current = rootfs_dir.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(RuntimeError::Backend(
                "OCI path contains non-normal component".to_owned(),
            ));
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(RuntimeError::Backend(
                        "OCI path traverses symlink inside rootfs".to_owned(),
                    ));
                }
                if !meta.is_dir() {
                    return Err(RuntimeError::Backend(
                        "OCI path ancestor is not a directory".to_owned(),
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if create_missing {
                    fs::create_dir(&current)
                        .map_err(|err| RuntimeError::io("create OCI rootfs directory", err))?;
                } else {
                    return Ok(false);
                }
            }
            Err(error) => return Err(RuntimeError::io("inspect OCI rootfs ancestor", error)),
        }
    }
    Ok(true)
}

pub(crate) fn handle_whiteout(rootfs_dir: &Path, relative: &Path) -> Result<bool, RuntimeError> {
    let Some(name) = relative.file_name().and_then(|n| n.to_str()) else {
        return Ok(false);
    };
    let parent_rel = relative.parent().unwrap_or_else(|| Path::new(""));
    if name == ".wh..wh..opq" {
        if !ensure_no_symlink_ancestors(rootfs_dir, parent_rel, false)? {
            return Ok(true);
        }
        let parent = rootfs_dir.join(parent_rel);
        let meta = fs::symlink_metadata(&parent)
            .map_err(|error| RuntimeError::io("inspect opaque whiteout dir", error))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(RuntimeError::Backend(
                "OCI opaque whiteout target is not a real directory".to_owned(),
            ));
        }
        for child in fs::read_dir(&parent)
            .map_err(|error| RuntimeError::io("read opaque whiteout dir", error))?
        {
            let child =
                child.map_err(|error| RuntimeError::io("inspect opaque whiteout", error))?;
            remove_existing(&child.path())?;
        }
        return Ok(true);
    }
    if let Some(target) = name.strip_prefix(".wh.") {
        if target.is_empty() || target.contains('/') || target == "." || target == ".." {
            return Err(RuntimeError::Backend(
                "invalid OCI whiteout marker".to_owned(),
            ));
        }
        if !ensure_no_symlink_ancestors(rootfs_dir, parent_rel, false)? {
            return Ok(true);
        }
        let victim = rootfs_dir.join(parent_rel).join(target);
        if victim.symlink_metadata().is_ok() {
            remove_existing(&victim)?;
        }
        return Ok(true);
    }
    Ok(false)
}

pub(crate) fn sanitize_relative_path(raw: &Path) -> Result<PathBuf, RuntimeError> {
    if raw.to_string_lossy().contains('\0') {
        return Err(RuntimeError::Backend(
            "OCI entry path contains NUL byte".to_owned(),
        ));
    }
    let mut clean = PathBuf::new();
    for component in raw.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => clean.push(part),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RuntimeError::Backend(
                    "OCI entry path escapes rootfs boundary".to_owned(),
                ));
            }
        }
    }
    Ok(clean)
}

pub(crate) fn ensure_symlink_contained(link_rel: &Path, target: &Path) -> Result<(), RuntimeError> {
    if target.to_string_lossy().contains('\0') {
        return Err(RuntimeError::Backend(
            "OCI symlink target contains NUL byte".to_owned(),
        ));
    }
    let mut depth: isize = if target.is_absolute() {
        0
    } else {
        let parent_depth = link_rel
            .parent()
            .map_or(0, |parent| parent.components().count());
        isize::try_from(parent_depth).unwrap_or(0)
    };
    for component in target.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(_) => depth += 1,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return Err(RuntimeError::Backend(
                        "OCI symlink target escapes guest rootfs".to_owned(),
                    ));
                }
            }
            Component::Prefix(_) => {
                return Err(RuntimeError::Backend(
                    "OCI symlink target uses unsupported path prefix".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn remove_existing(path: &Path) -> Result<(), RuntimeError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("inspect existing OCI entry", error))?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
            .map_err(|error| RuntimeError::io("remove replaced OCI directory", error))
    } else {
        fs::remove_file(path).map_err(|error| RuntimeError::io("remove replaced OCI file", error))
    }
}

pub(crate) fn parse_sha256_digest(digest: &str) -> Result<&str, RuntimeError> {
    let hex = digest
        .strip_prefix("sha256:")
        .ok_or_else(|| RuntimeError::Backend("OCI digest must use sha256".to_owned()))?;
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(RuntimeError::Backend(
            "OCI sha256 digest is malformed".to_owned(),
        ));
    }
    Ok(hex)
}

pub(crate) fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, RuntimeError> {
    let file = File::open(path).map_err(|error| RuntimeError::io("open OCI metadata", error))?;
    let mut bytes = Vec::new();
    let limit = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| RuntimeError::io("read OCI metadata", error))?;
    if bytes.len() > max_bytes {
        return Err(RuntimeError::OutputTooLarge);
    }
    Ok(bytes)
}

pub(crate) fn read_verified_blob(
    path: &Path,
    expected_hex: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, RuntimeError> {
    let bytes = read_bounded_file(path, max_bytes)?;
    let actual = hex::encode(Sha256::digest(&bytes));
    if actual != expected_hex {
        return Err(RuntimeError::Backend(
            "OCI blob failed sha256 verification".to_owned(),
        ));
    }
    Ok(bytes)
}

pub(crate) fn ensure_file_sha256(path: &Path, expected_hex: &str) -> Result<(), RuntimeError> {
    let mut file = File::open(path).map_err(|error| RuntimeError::io("open OCI blob", error))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 16_384];
    loop {
        let count = file
            .read(&mut buf)
            .map_err(|error| RuntimeError::io("hash OCI blob", error))?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
    }
    if hex::encode(hasher.finalize()) != expected_hex {
        return Err(RuntimeError::Backend(
            "OCI artifact failed sha256 verification".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn is_gzip_magic(path: &Path) -> Result<bool, RuntimeError> {
    let mut file = File::open(path).map_err(|error| RuntimeError::io("probe OCI layer", error))?;
    let mut magic = [0_u8; 2];
    let read = file
        .read(&mut magic)
        .map_err(|error| RuntimeError::io("probe OCI layer", error))?;
    Ok(read == 2 && magic == [0x1f, 0x8b])
}
