use crate::operations::{bytes, one};
use gatehouse_wire::{GitCommit, GitOperation, GitRange, GitResult};
use std::{io, path::Path};

pub(super) async fn run(
    repo: &Path,
    home: &Path,
    filename: &str,
    op: &GitOperation,
) -> io::Result<GitResult> {
    let range = match op {
        GitOperation::History => {
            let output = bytes(
                repo,
                home,
                &[
                    "log",
                    "-100",
                    "--no-show-signature",
                    "--format=%H %s",
                    "HEAD",
                    "--",
                ],
            )
            .await?;
            let commits = String::from_utf8_lossy(&output.bytes)
                .lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(id, _)| gatehouse_wire::is_git_oid(id))
                .map(|(id, subject)| GitCommit {
                    id: id.into(),
                    subject: subject.chars().take(240).collect(),
                })
                .collect();
            return Ok(GitResult::History { commits });
        }
        GitOperation::Files { range } | GitOperation::Patch { range } => range,
        _ => return Err(io::Error::other("Invalid comparison")),
    };
    let (command, revisions) = match range {
        GitRange::Commit { id } => {
            let parents = one(repo, home, &["rev-list", "--parents", "-n", "1", id, "--"]).await?;
            if let Some(parent) = parents.split_whitespace().nth(1) {
                ("diff", vec![parent.to_owned(), id.clone()])
            } else {
                (
                    "diff-tree",
                    vec![
                        "--root".into(),
                        "-r".into(),
                        "--no-commit-id".into(),
                        id.clone(),
                    ],
                )
            }
        }
        GitRange::Branch { base } => {
            let mut base_id = None;
            for name in [
                format!("refs/heads/{base}^{{commit}}"),
                format!("refs/remotes/origin/{base}^{{commit}}"),
            ] {
                if let Ok(id) = one(repo, home, &["rev-parse", "--verify", &name]).await {
                    base_id = Some(id);
                    break;
                }
            }
            let base = base_id
                .or_else(|| gatehouse_wire::is_git_oid(base).then(|| base.clone()))
                .ok_or_else(|| io::Error::other("Unknown base branch"))?;
            ("diff", vec![format!("{base}...HEAD")])
        }
    };
    let mut args = vec![
        command,
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=all",
        "--no-color",
    ];
    let files = matches!(op, GitOperation::Files { .. });
    if files {
        args.extend(["--name-only", "-z"]);
    } else {
        args.push("-p");
    }
    args.extend(revisions.iter().map(String::as_str));
    args.push("--");
    if !files {
        args.push(filename);
    }
    let output = bytes(repo, home, &args).await?;
    Ok(decode(&output, files))
}

fn decode(output: &crate::process::Output, files: bool) -> GitResult {
    if !files {
        let mut patch = String::from_utf8_lossy(&output.bytes).into_owned();
        let limit = patch.floor_char_boundary(65_536);
        let is_truncated = output.is_truncated || patch.len() > limit;
        patch.truncate(limit);
        return GitResult::Patch {
            patch,
            is_truncated,
        };
    }
    let mut paths = output
        .bytes
        .split_inclusive(|b| *b == 0)
        .filter_map(|v| v.strip_suffix(&[0]))
        .filter_map(|v| std::str::from_utf8(v).ok())
        .filter(|p| crate::status::is_visible(p))
        .take(257)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let is_truncated = output.is_truncated || paths.len() > 256;
    paths.truncate(256);
    GitResult::Files {
        paths,
        is_truncated,
        stats: Vec::new(),
    }
}
