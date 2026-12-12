use std::path::{Path, PathBuf};

/// A path the server refused to use, and why. Never carries file contents.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}: {check}", path.display())]
pub struct FileRefusal {
    pub path: PathBuf,
    pub check: FileCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileCheck {
    #[error("path is not absolute or has a relative component")]
    NotAbsolute,
    #[error("not a directory")]
    NotDirectory,
    #[error("not a regular file")]
    NotRegularFile,
    #[error("mode {mode:04o} has the refused bits {offending:04o}")]
    Mode { mode: u32, offending: u32 },
    #[error("owned by uid {owner}, the server runs as uid {expected}")]
    Owner { owner: u32, expected: u32 },
    #[error("has {0} hard links, expected 1")]
    LinkCount(u64),
    #[error("lock is held by another process")]
    LockHeld,
    #[error("missing")]
    Missing,
    #[error("size of {0} bytes is outside what is accepted")]
    Size(u64),
    #[error("{operation} failed: {kind}")]
    Io {
        operation: &'static str,
        kind: std::io::ErrorKind,
    },
    #[error("this platform has no private file modes")]
    Unsupported,
}

impl FileRefusal {
    #[must_use]
    pub fn new(path: &Path, check: FileCheck) -> Self {
        Self {
            path: path.to_owned(),
            check,
        }
    }

    /// Keeps the error kind only: an I/O message can quote file contents.
    #[must_use]
    pub fn io(path: &Path, operation: &'static str, error: &std::io::Error) -> Self {
        let check = if error.kind() == std::io::ErrorKind::NotFound {
            FileCheck::Missing
        } else {
            FileCheck::Io {
                operation,
                kind: error.kind(),
            }
        };
        Self::new(path, check)
    }
}
