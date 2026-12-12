use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};

use mochiba_private_files::{FileKind, FileRefusal, ensure_private};

use crate::BackupError;

/// The name a copy is built under. SQLite fills an empty file, so it is created private first.
const PARTIAL_FILE: &str = ".gatehouse.db.partial";

/// The private directory, and in it an empty private file for SQLite to fill.
pub(crate) fn prepare(directory: &Path) -> Result<PathBuf, BackupError> {
    let io = |path: &Path, operation| {
        let path = path.to_owned();
        move |error: std::io::Error| FileRefusal::io(&path, operation, &error)
    };
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(directory) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(io(directory, "create")(error).into());
        }
        _ => {}
    }
    // Not followed: a link here would put the copy wherever it points.
    let metadata = fs::symlink_metadata(directory).map_err(io(directory, "inspect"))?;
    ensure_private(directory, &metadata, FileKind::Directory)?;
    let partial = directory.join(PARTIAL_FILE);
    discard(&partial);
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&partial).map_err(io(&partial, "create"))?;
    Ok(partial)
}

/// Sync the finished copy, check it is still private and give it its name.
pub(crate) fn publish(partial: &Path, target: &Path) -> Result<u64, BackupError> {
    place(partial, target, |from, to| fs::rename(from, to))
}

/// As `publish`, but a file already at `target` stays and the call fails with `AlreadyExists`.
pub(crate) fn publish_new(partial: &Path, target: &Path) -> Result<u64, BackupError> {
    place(partial, target, |from, to| {
        fs::hard_link(from, to).and_then(|()| fs::remove_file(from))
    })
}

fn place(
    partial: &Path,
    target: &Path,
    name: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<u64, BackupError> {
    let done = (|| {
        let io =
            |operation| move |error: std::io::Error| FileRefusal::io(partial, operation, &error);
        let file = File::open(partial).map_err(io("open"))?;
        let metadata = file.metadata().map_err(io("inspect"))?;
        ensure_private(partial, &metadata, FileKind::File)?;
        file.sync_all().map_err(io("sync"))?;
        name(partial, target).map_err(io("rename"))?;
        // The rename is durable once the directory that holds it is.
        if let Some(directory) = target.parent() {
            File::open(directory)
                .and_then(|directory| directory.sync_all())
                .map_err(io("sync directory"))?;
        }
        Ok(metadata.len())
    })();
    if done.is_err() {
        discard(partial);
    }
    done
}

pub(crate) fn discard(partial: &Path) {
    let _ = fs::remove_file(partial);
}

/// How long ago the copy was written; none when there is no readable copy.
pub(crate) fn age(target: &Path) -> Option<Duration> {
    let written = fs::metadata(target).and_then(|metadata| metadata.modified());
    written.ok().map(|at| at.elapsed().unwrap_or_default())
}
