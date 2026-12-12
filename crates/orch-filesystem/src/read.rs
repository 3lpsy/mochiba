use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, MetadataExt};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::FilesystemResponse;

use crate::entry::{entry, is_protected_name, version};
use crate::{FilesystemError, LocalFilesystem, sys};

const MAX_SCAN_ENTRIES: usize = 10_000;

impl LocalFilesystem {
    pub(crate) fn read(
        &self,
        path: &str,
        offset: u64,
        length: u32,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let (bytes, ver, total) = self.read_raw(path, offset, length)?;
        let count = bytes.len() as u64;
        Ok(FilesystemResponse::Read {
            bytes,
            version: ver,
            is_eof: offset.saturating_add(count) >= total,
        })
    }

    pub(crate) fn read_chunk(
        &self,
        path: &str,
        offset: u64,
        length: u32,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let (bytes, ver, total) = self.read_raw(path, offset, length)?;
        let count = bytes.len() as u64;
        Ok(FilesystemResponse::ReadChunk {
            data_base64: STANDARD.encode(bytes),
            version: ver,
            total_size: total,
            is_eof: offset.saturating_add(count) >= total,
        })
    }

    fn read_raw(
        &self,
        path: &str,
        offset: u64,
        length: u32,
    ) -> Result<(Vec<u8>, String, u64), FilesystemError> {
        // Inspect with O_PATH before opening to avoid device/FIFO side effects.
        let descriptor = sys::open(&self.root, path, libc::O_PATH)?;
        let before = descriptor.metadata()?;
        if !before.is_file() || before.nlink() != 1 {
            return Err(FilesystemError::Unavailable);
        }
        // Reopen the pinned regular-file descriptor through the kernel's FD namespace.
        let file = File::open(format!("/proc/self/fd/{}", descriptor.as_raw_fd()))?;
        let mut bytes = vec![0; length as usize];
        let count = file.read_at(&mut bytes, offset)?;
        bytes.truncate(count);
        let after = file.metadata()?;
        if version(&before) != version(&after) {
            return Err(FilesystemError::Conflict);
        }
        Ok((bytes, version(&after), after.len()))
    }

    pub(crate) fn list(
        &self,
        path: &str,
        after: Option<&str>,
        limit: u16,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let directory = sys::open(&self.root, path, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let mut names = BTreeMap::new();
        for (scanned, item) in
            std::fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))?.enumerate()
        {
            if scanned >= MAX_SCAN_ENTRIES {
                return Err(FilesystemError::Limit);
            }
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if after.is_some_and(|after| name.as_str() <= after)
                || name.contains('\\')
                || is_protected_name(&name)
            {
                continue;
            }
            // Re-resolve from the pinned directory to reject links and mount crossings.
            let Ok(file) = sys::open(&directory, &name, libc::O_PATH) else {
                continue;
            };
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            if let Ok(entry) = entry(&name, &metadata) {
                names.insert(name, entry);
                if names.len() > usize::from(limit) + 1 {
                    names.pop_last();
                }
            }
        }
        let has_more = names.len() > usize::from(limit);
        if has_more {
            names.pop_last();
        }
        let next = if has_more {
            names.last_key_value().map(|(name, _)| name.clone())
        } else {
            None
        };
        Ok(FilesystemResponse::List {
            entries: names.into_values().collect(),
            next,
        })
    }
}
