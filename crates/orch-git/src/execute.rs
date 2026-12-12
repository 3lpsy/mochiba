use gatehouse_wire::{EnsureValid, FilesystemOperation, FilesystemRequest, FilesystemResponse};
use std::{io, path::Path};

use crate::{process, status};

pub async fn execute(
    workspace: &Path,
    request: &FilesystemRequest,
) -> io::Result<FilesystemResponse> {
    request
        .ensure_valid()
        .map_err(|_| io::Error::other("invalid Git request"))?;
    if request.root_id != "workspace" || !request.operation.is_git() {
        return Err(io::Error::other("invalid Git operation"));
    }
    let home = tempfile::tempdir()?;
    let root = process::run(workspace, home.path(), &["rev-parse", "--show-toplevel"]).await?;
    if !root.is_success {
        return match request.operation {
            FilesystemOperation::Changes => Ok(FilesystemResponse::ChangedFiles {
                is_repository: false,
                branch: None,
                files: vec![],
                is_truncated: false,
            }),
            _ => Err(io::Error::other("workspace is not a Git repository")),
        };
    }
    let root = std::str::from_utf8(&root.bytes)
        .map_err(|_| io::Error::other("invalid Git root"))?
        .trim_end_matches('\n');
    if std::fs::canonicalize(root)? != std::fs::canonicalize(workspace)? {
        return Err(io::Error::other(
            "repository root differs from authorized workspace",
        ));
    }
    match &request.operation {
        FilesystemOperation::Git { operation } => {
            crate::operations::run(workspace, home.path(), request, operation)
                .await
                .map(|result| FilesystemResponse::Git { result })
        }
        FilesystemOperation::Changes => {
            let status = working_tree(workspace, home.path()).await?;
            Ok(FilesystemResponse::ChangedFiles {
                is_repository: true,
                branch: status.branch,
                files: status.files,
                is_truncated: status.is_truncated,
            })
        }
        FilesystemOperation::Diff { is_staged } => {
            if !status::is_visible(&request.path) {
                return Err(io::Error::other("path is protected"));
            }
            let files = working_tree(workspace, home.path()).await?.files;
            if !files.iter().any(|file| file.path == request.path) {
                return Err(io::Error::other("diff requires a visible changed file"));
            }
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=all",
                "--no-color",
                "--no-renames",
            ];
            if *is_staged {
                args.push("--cached");
            }
            args.extend(["--", request.path.as_str()]);
            let output = process::run(workspace, home.path(), &args).await?;
            if !output.is_success {
                return Err(io::Error::other("Git diff failed"));
            }
            let mut patch = String::from_utf8_lossy(&output.bytes).into_owned();
            let mut end = patch.len().min(65536);
            while !patch.is_char_boundary(end) {
                end -= 1;
            }
            let truncated = output.is_truncated || end < patch.len();
            patch.truncate(end);
            Ok(FilesystemResponse::Diff {
                patch,
                is_truncated: truncated,
            })
        }
        _ => Err(io::Error::other("unsupported Git operation")),
    }
}

pub(super) struct WorkingTree {
    branch: Option<String>,
    pub(super) files: Vec<gatehouse_wire::ChangedFile>,
    is_truncated: bool,
}
pub(super) async fn working_tree(workspace: &Path, home: &Path) -> io::Result<WorkingTree> {
    let output = process::run(
        workspace,
        home,
        &[
            "status",
            "--porcelain=v1",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
    )
    .await?;
    if !output.is_success {
        return Err(io::Error::other("Git status failed"));
    }
    let end = output
        .bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| io::Error::other("Missing Git branch header"))?;
    let branch = status::branch(&output.bytes[..end]);
    let (files, truncated) = status::parse(&output.bytes[end + 1..])?;
    Ok(WorkingTree {
        branch,
        files,
        is_truncated: truncated || output.is_truncated,
    })
}
