use crate::{process, status};
use gatehouse_wire::{FilesystemRequest, GitOperation, GitResult, is_git_oid};
use std::{io, path::Path};

pub(super) async fn bytes(repo: &Path, home: &Path, args: &[&str]) -> io::Result<process::Output> {
    let value = process::run(repo, home, args).await?;
    if !value.is_success {
        return Err(io::Error::other(
            "Git operation failed; refresh the repository state",
        ));
    }
    Ok(value)
}
pub(super) async fn one(repo: &Path, home: &Path, args: &[&str]) -> io::Result<String> {
    let value = bytes(repo, home, args).await?;
    if value.is_truncated {
        return Err(io::Error::other("Git response exceeds the limit"));
    }
    String::from_utf8(value.bytes)
        .map(|v| v.trim_end().to_owned())
        .map_err(|_| io::Error::other("Invalid Git output"))
}
async fn oid(repo: &Path, home: &Path, args: &[&str]) -> io::Result<String> {
    let value = one(repo, home, args).await?;
    if !is_git_oid(&value) {
        return Err(io::Error::other("Invalid object ID"));
    }
    Ok(value)
}
pub(super) async fn run(
    repo: &Path,
    home: &Path,
    request: &FilesystemRequest,
    operation: &GitOperation,
) -> io::Result<GitResult> {
    if !request.path.is_empty() && !status::is_visible(&request.path) {
        return Err(io::Error::other("protected path"));
    }
    match operation {
        GitOperation::Head => {
            let head = oid(repo, home, &["rev-parse", "--verify", "HEAD"]).await?;
            let branch = one(repo, home, &["branch", "--show-current"]).await?;
            let index = oid(repo, home, &["write-tree"]).await?;
            Ok(GitResult::Head {
                head,
                branch: (!branch.is_empty()).then_some(branch),
                index,
            })
        }
        GitOperation::Stage | GitOperation::Unstage => {
            let changes = crate::execute::working_tree(repo, home).await?.files;
            if !changes.iter().any(|row| row.path == request.path) {
                return Err(io::Error::other("Select an individual changed file"));
            }
            let args = if matches!(operation, GitOperation::Stage) {
                vec!["add", "--", request.path.as_str()]
            } else {
                vec!["reset", "--quiet", "HEAD", "--", request.path.as_str()]
            };
            bytes(repo, home, &args).await?;
            Ok(GitResult::Updated)
        }
        GitOperation::Commit {
            head,
            index,
            message,
        } => {
            let changed = bytes(
                repo,
                home,
                &[
                    "diff",
                    "--cached",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    head,
                    "--",
                ],
            )
            .await?;
            if changed.is_truncated
                || changed.bytes.is_empty()
                || changed
                    .bytes
                    .split(|b| *b == 0)
                    .filter(|p| !p.is_empty())
                    .any(|p| std::str::from_utf8(p).map_or(true, |v| !status::is_visible(v)))
            {
                return Err(io::Error::other("No eligible staged changes"));
            }
            if oid(repo, home, &["write-tree"]).await? != *index {
                return Err(io::Error::other("Staged contents changed"));
            }
            let author = format!("user.email={}@users.invalid", request.actor_id);
            let commit = oid(
                repo,
                home,
                &[
                    "-c",
                    "user.name=Mochiba",
                    "-c",
                    &author,
                    "-c",
                    "commit.gpgSign=false",
                    "commit-tree",
                    index,
                    "-p",
                    head,
                    "-m",
                    message,
                ],
            )
            .await?;
            bytes(
                repo,
                home,
                &["update-ref", "-m", "Mochiba commit", "HEAD", &commit, head],
            )
            .await?;
            Ok(GitResult::Updated)
        }
        GitOperation::History | GitOperation::Files { .. } | GitOperation::Patch { .. } => {
            crate::review::run(repo, home, &request.path, operation).await
        }
        GitOperation::Export { .. } => {
            Err(io::Error::other("Export requires managed session storage"))
        }
    }
}
