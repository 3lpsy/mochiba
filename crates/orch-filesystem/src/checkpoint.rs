use crate::{AssetRoot, FilesystemError, LocalFilesystem, entry::version, sys};
use ignore::WalkBuilder;
use ignore::gitignore::GitignoreBuilder;
use mochiba_checkpoint::{
    CaptureRules, CheckpointFile, MAX_FILE_BYTES, MAX_FILES, MAX_WORKSPACE_BYTES, PackedWorkspace,
    is_checkpoint_path,
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

impl LocalFilesystem {
    /// The walker selects names only. Every byte read uses a contained, pinned, regular-file FD.
    pub fn capture_checkpoint(
        &self,
        rules: &CaptureRules,
    ) -> Result<PackedWorkspace, FilesystemError> {
        let files = self.checkpoint_files(rules)?;
        PackedWorkspace::pack(&files).map_err(|_| FilesystemError::Limit)
    }

    fn checkpoint_files(
        &self,
        rules: &CaptureRules,
    ) -> Result<BTreeMap<String, CheckpointFile>, FilesystemError> {
        if !rules.is_valid() {
            return Err(FilesystemError::Unsupported);
        }
        // The kernel FD magic link pins the authorized starting directory while it is enumerated.
        let path = PathBuf::from(format!("/proc/self/fd/{}", self.root.as_raw_fd()));
        let mut exclusions = GitignoreBuilder::new(&path);
        for pattern in &rules.excludes {
            exclusions
                .add_line(None, pattern)
                .map_err(|_| FilesystemError::Unsupported)?;
        }
        let exclusions = exclusions
            .build()
            .map_err(|_| FilesystemError::Unsupported)?;
        let base = path.clone();
        let walk = WalkBuilder::new(&path)
            .standard_filters(false)
            .hidden(false)
            .git_ignore(rules.honor_gitignore)
            .git_exclude(rules.honor_gitignore)
            .git_global(false)
            .require_git(false)
            .parents(false)
            .follow_links(false)
            .same_file_system(true)
            .filter_entry(move |e| {
                if e.depth() == 0 {
                    return true;
                }
                let Ok(relative) = e.path().strip_prefix(&base) else {
                    return false;
                };
                relative.to_str().is_some_and(is_checkpoint_path)
                    && !exclusions
                        .matched_path_or_any_parents(
                            e.path(),
                            e.file_type().is_some_and(|ty| ty.is_dir()),
                        )
                        .is_ignore()
            })
            .build();
        let mut files = BTreeMap::new();
        let mut versions = BTreeMap::new();
        let mut total = 0;
        for entry in walk {
            let entry = entry.map_err(|_| FilesystemError::Unavailable)?;
            let relative = entry
                .path()
                .strip_prefix(&path)
                .ok()
                .and_then(Path::to_str)
                .ok_or(FilesystemError::Unsupported)?;
            let descriptor = sys::open(&self.root, relative, libc::O_PATH)?;
            let before = descriptor.metadata()?;
            if versions.len() >= MAX_FILES * 2 || entry.depth() > 64 {
                return Err(FilesystemError::Limit);
            }
            versions.insert(
                relative.to_owned(),
                (before.is_dir(), entry_version(&before)),
            );
            if before.is_dir() {
                if !relative.is_empty() {
                    files.insert(relative.to_owned(), CheckpointFile::directory());
                }
                continue;
            }
            if !before.is_file() || before.nlink() != 1 {
                return Err(FilesystemError::Unsupported);
            }
            if files.len() >= MAX_FILES
                || before.len() > rules.max_file_bytes.min(MAX_FILE_BYTES as u64)
            {
                return Err(FilesystemError::Limit);
            }
            total += before.len();
            if total > rules.max_snapshot_bytes.min(MAX_WORKSPACE_BYTES as u64) {
                return Err(FilesystemError::Limit);
            }
            let mut bytes = Vec::new();
            let input = File::open(format!("/proc/self/fd/{}", descriptor.as_raw_fd()))?;
            input.take(before.len() + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != before.len() {
                return Err(FilesystemError::Conflict);
            }
            files.insert(
                relative.to_owned(),
                CheckpointFile::new(&bytes, before.mode() & 0o111 != 0)
                    .map_err(|_| FilesystemError::Limit)?,
            );
        }
        for (path, (is_dir, expected)) in &versions {
            let after = sys::open(&self.root, path, libc::O_PATH)?.metadata()?;
            if after.is_dir() != *is_dir || entry_version(&after) != *expected {
                return Err(FilesystemError::Conflict);
            }
        }
        Ok(files)
    }

    /// Create-only restoration can resume after an interruption. Existing paths must already match.
    pub fn restore_checkpoint(
        &self,
        workspace: &PackedWorkspace,
        rules: &CaptureRules,
    ) -> Result<(), FilesystemError> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        if !self.is_create_enabled {
            return Err(FilesystemError::Unauthorized);
        }
        let files = workspace.unpack().map_err(|_| FilesystemError::Limit)?;
        let existing = self.checkpoint_files(rules)?;
        for (path, current) in &existing {
            let expected = files.get(path).ok_or(FilesystemError::Conflict)?;
            if current.is_directory != expected.is_directory
                || current.is_executable != expected.is_executable
                || current.bytes().ok() != expected.bytes().ok()
            {
                return Err(FilesystemError::Conflict);
            }
        }
        let root = AssetRoot(self.root.try_clone()?);
        let mut policy = GitignoreBuilder::new("/");
        for pattern in &rules.excludes {
            policy
                .add_line(None, pattern)
                .map_err(|_| FilesystemError::Unsupported)?;
        }
        let policy = policy.build().map_err(|_| FilesystemError::Unsupported)?;
        let mut total = 0;
        for (path, file) in &files {
            let bytes = file.bytes().map_err(|_| FilesystemError::Limit)?;
            total += bytes.len() as u64;
            if bytes.len() as u64 > rules.max_file_bytes
                || total > rules.max_snapshot_bytes
                || policy
                    .matched_path_or_any_parents(Path::new("/").join(path), false)
                    .is_ignore()
            {
                return Err(FilesystemError::Unauthorized);
            }
        }
        for (path, file) in files {
            if existing.contains_key(&path) {
                continue;
            }
            if file.is_directory {
                root.directory_for_owner(&path, false, self.owner)?;
                continue;
            }
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let parent = if parent.is_empty() {
                self.root.try_clone()?
            } else {
                root.directory_for_owner(parent, false, self.owner)?.0
            };
            let bytes = file.bytes().map_err(|_| FilesystemError::Limit)?;
            let mode = if file.is_executable { 0o700 } else { 0o600 };
            if let Some(staging) = &self.staging {
                staging.create_with_mode(&parent, name, &bytes, mode, self.owner)?;
            } else {
                sys::create_with_mode(&parent, name, &bytes, mode, self.owner)?;
            }
        }
        Ok(())
    }
}

/// Directory versions omit ctime so read-only walks on fuse-overlayfs do not false-conflict.
fn entry_version(metadata: &std::fs::Metadata) -> String {
    if metadata.is_dir() {
        format!(
            "d:{}:{}:{}:{}:{}:{}",
            metadata.dev(),
            metadata.ino(),
            metadata.mode(),
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
        )
    } else {
        version(metadata)
    }
}
