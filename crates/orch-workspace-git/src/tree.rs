use crate::{GitError, Limits, process};
use std::path::Path;

pub(crate) async fn inspect(
    repo: &Path,
    home: &Path,
    commit: &str,
    limits: &Limits,
) -> Result<(usize, u64), GitError> {
    let bytes = process::run(
        repo,
        home,
        None,
        limits,
        "inspect tree",
        &["ls-tree", "-r", "-l", "-z", commit],
    )
    .await?;
    let mut count = 0usize;
    let mut total = 0u64;
    for entry in bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let tab = entry
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or(GitError::SnapshotMismatch)?;
        let metadata =
            std::str::from_utf8(&entry[..tab]).map_err(|_| GitError::SnapshotMismatch)?;
        let fields: Vec<_> = metadata.split_whitespace().collect();
        if fields.first() == Some(&"160000") {
            return Err(GitError::SubmodulesUnsupported);
        }
        if fields.len() != 4
            || fields[1] != "blob"
            || !matches!(fields[0], "100644" | "100755" | "120000")
        {
            return Err(GitError::SnapshotMismatch);
        }
        let name = &entry[tab + 1..];
        if name.starts_with(b"/")
            || name.split(|b| *b == b'/').any(|part| {
                part.is_empty()
                    || part == b".."
                    || part == b"."
                    || part.eq_ignore_ascii_case(b".git")
            })
        {
            return Err(GitError::SnapshotMismatch);
        }
        count = count.checked_add(1).ok_or(GitError::Limit)?;
        total = total
            .checked_add(
                fields[3]
                    .parse::<u64>()
                    .map_err(|_| GitError::SnapshotMismatch)?,
            )
            .ok_or(GitError::Limit)?;
        if count > limits.max_files || total > limits.max_checkout_bytes {
            return Err(GitError::Limit);
        }
    }
    Ok((count, total))
}

pub(crate) fn ensure_disk(root: &Path, limits: &Limits) -> Result<(), GitError> {
    let mut directories = vec![root.to_owned()];
    let mut bytes = 0u64;
    let mut entries = 0usize;
    while let Some(directory) = directories.pop() {
        let entries_in_directory = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries_in_directory {
            let entry = entry?;
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            entries += 1;
            if metadata.is_dir() {
                directories.push(entry.path());
            } else {
                bytes = bytes.checked_add(metadata.len()).ok_or(GitError::Limit)?;
            }
            if bytes > limits.disk_limit()
                || entries > limits.max_files.saturating_mul(4).saturating_add(1024)
            {
                return Err(GitError::Limit);
            }
        }
    }
    Ok(())
}
