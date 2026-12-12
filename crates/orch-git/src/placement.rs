use std::{
    io,
    path::{Path, PathBuf},
};
use tokio::process::Command;

pub struct Placement {
    directory: PathBuf,
    common: PathBuf,
    workspace: PathBuf,
}
tokio::task_local! {static PLACEMENT:Placement;}
impl Placement {
    pub fn resolve(workspace: &Path, pool: Option<&Path>) -> io::Result<Option<Self>> {
        let workspace = workspace.canonicalize()?;
        let marker = workspace.join(".git");
        let metadata = match std::fs::symlink_metadata(&marker) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound && pool.is_none() => return Ok(None),
            Err(e) => return Err(e),
        };
        let (directory, common) = if let Some(pool) = pool {
            if !metadata.is_file() || metadata.len() > 8192 {
                return Err(io::Error::other("Invalid worktree metadata"));
            }
            let pool = pool.canonicalize()?;
            let gitfile = std::fs::read_to_string(&marker)?;
            let entry = gitfile
                .trim_end()
                .strip_prefix("gitdir: ")
                .ok_or_else(|| io::Error::other("Invalid Git worktree pointer"))?;
            let dir = Path::new(entry).canonicalize()?;
            let expected = pool.join("worktrees").join(
                workspace
                    .file_name()
                    .ok_or_else(|| io::Error::other("Invalid workspace name"))?,
            );
            if dir != expected
                || std::fs::read_to_string(dir.join("gitdir"))?.trim_end()
                    != marker.to_string_lossy()
            {
                return Err(io::Error::other("Git worktree placement changed"));
            }
            (dir, pool)
        } else {
            if !metadata.is_dir() {
                return Err(io::Error::other(
                    "Git metadata is outside the authorized checkout",
                ));
            }
            (marker.clone(), marker)
        };
        Ok(Some(Self {
            directory,
            common,
            workspace,
        }))
    }
    pub async fn run<F: std::future::Future>(self, future: F) -> F::Output {
        PLACEMENT.scope(self, future).await
    }
}
pub(super) fn configure(command: &mut Command) {
    let _ = PLACEMENT.try_with(|p| {
        command
            .env("GIT_WORK_TREE", &p.workspace)
            .env("GIT_DIR", &p.directory)
            .env("GIT_COMMON_DIR", &p.common);
    });
}
