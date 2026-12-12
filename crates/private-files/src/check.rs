use crate::{FileCheck, FileRefusal};
use std::{fs::Metadata, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Directory,
    File,
}

/// Owner-only mode, owned by the server's user, and for a file exactly one hard link.
pub fn ensure_private(path: &Path, metadata: &Metadata, kind: FileKind) -> Result<(), FileRefusal> {
    let refuse = |check| Err(FileRefusal::new(path, check));
    match kind {
        FileKind::Directory if !metadata.is_dir() => return refuse(FileCheck::NotDirectory),
        FileKind::File if !metadata.is_file() => return refuse(FileCheck::NotRegularFile),
        _ => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = metadata.mode() & 0o7777;
        if mode & 0o077 != 0 {
            return refuse(FileCheck::Mode {
                mode,
                offending: mode & 0o077,
            });
        }
        let expected = nix::unistd::geteuid().as_raw();
        if metadata.uid() != expected {
            return refuse(FileCheck::Owner {
                owner: metadata.uid(),
                expected,
            });
        }
        if kind == FileKind::File && metadata.nlink() != 1 {
            return refuse(FileCheck::LinkCount(metadata.nlink()));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        refuse(FileCheck::Unsupported)
    }
}
