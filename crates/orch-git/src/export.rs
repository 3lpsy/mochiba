use base64::Engine;
use gatehouse_wire::{GitResult, is_git_oid};
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const MAX: u64 = 64 * 1024 * 1024;
const CHUNK: usize = 192 * 1024;
pub struct Export {
    head: String,
    dir: tempfile::TempDir,
    total: u64,
}
impl Export {
    pub async fn chunk(
        slot: &mut Option<Self>,
        workspace: &Path,
        head: &str,
        offset: u64,
    ) -> io::Result<GitResult> {
        if !is_git_oid(head) {
            return Err(io::Error::other("Invalid Git head"));
        }
        if slot.as_ref().is_none_or(|s| s.head != head) {
            if offset != 0 {
                return Err(io::Error::other("Expired export"));
            }
            *slot = Some(Self::create(workspace, head).await?);
        }
        let export = slot
            .as_ref()
            .ok_or_else(|| io::Error::other("Missing Git export"))?;
        if offset >= export.total {
            return Err(io::Error::other("Invalid export cursor"));
        }
        let mut file = tokio::fs::File::open(export.dir.path().join("transfer.bundle")).await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        let end =
            usize::try_from((export.total - offset).min(CHUNK as u64)).map_err(io::Error::other)?;
        let mut bytes = vec![0; end];
        file.read_exact(&mut bytes).await?;
        Ok(GitResult::Export {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            total: export.total,
        })
    }
    async fn create(repo: &Path, head: &str) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root =
            crate::operations::one(repo, dir.path(), &["rev-parse", "--show-toplevel"]).await?;
        if std::fs::canonicalize(root)? != std::fs::canonicalize(repo)?
            || crate::operations::one(repo, dir.path(), &["rev-parse", "HEAD"]).await? != head
        {
            return Err(io::Error::other("Checkout or commit changed"));
        }
        let bundle = dir.path().join("transfer.bundle");
        let mut command = tokio::process::Command::new("/usr/bin/git");
        command
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "pack.threads=1",
                "bundle",
                "create",
            ])
            .arg("-")
            .arg("HEAD")
            .current_dir(repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        crate::placement::configure(&mut command);
        command.process_group(0);
        let mut child = command.spawn()?;
        let _group = crate::process::ProcessGroup(child.id());
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing bundle stream"))?
            .take(MAX + 1);
        let mut file = tokio::fs::File::create(&bundle).await?;
        tokio::time::timeout(Duration::from_secs(25), async {
            if tokio::io::copy(&mut output, &mut file).await? > MAX {
                return Err(io::Error::other("Bundle exceeds the transfer limit"));
            }
            if !child.wait().await?.success() {
                return Err(io::Error::other("Bundle creation failed"));
            }
            Ok(())
        })
        .await
        .map_err(|_| io::Error::other("Export timed out"))??;
        let total = tokio::fs::metadata(&bundle).await?.len();
        if total == 0 || total > MAX {
            return Err(io::Error::other("Git export exceeds bounds"));
        }
        Ok(Self {
            head: head.into(),
            dir,
            total,
        })
    }
}
