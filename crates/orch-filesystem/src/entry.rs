use crate::FilesystemError;
use gatehouse_wire::FilesystemEntry;
use std::{fs::Metadata, os::unix::fs::MetadataExt};
pub(crate) fn entry(name: &str, metadata: &Metadata) -> Result<FilesystemEntry, FilesystemError> {
    if !(metadata.is_dir() || metadata.is_file() && metadata.nlink() == 1) {
        return Err(FilesystemError::Unavailable);
    }
    Ok(FilesystemEntry {
        name: name.rsplit('/').next().unwrap_or_default().to_owned(),
        is_directory: metadata.is_dir(),
        size: metadata.len(),
        version: version(metadata),
    })
}

pub(crate) fn version(metadata: &Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec()
    )
}

pub(crate) use gatehouse_wire::is_protected_workspace_name as is_protected_name;
