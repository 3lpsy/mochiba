use base64::Engine;
use std::path::Path;

use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};

use crate::{execute, status};

fn request(operation: FilesystemOperation, path: &str) -> FilesystemRequest {
    FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: ActorId::new(),
        session_id: SessionId::new(),
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    }
}
fn git(path: &Path, args: &[&str]) {
    assert!(
        std::process::Command::new("/usr/bin/git")
            .args(args)
            .current_dir(path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn staged_and_unstaged_changes_are_separate_and_protected_files_are_hidden() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "work/session"]);
    std::fs::write(dir.path().join("hello.txt"), "staged\n").unwrap();
    std::fs::write(dir.path().join(".env"), "private\n").unwrap();
    git(dir.path(), &["add", "hello.txt", ".env"]);
    std::fs::write(dir.path().join("hello.txt"), "working\n").unwrap();
    let result = execute(dir.path(), &request(FilesystemOperation::Changes, ""))
        .await
        .unwrap();
    let FilesystemResponse::ChangedFiles {
        files,
        is_repository,
        branch,
        ..
    } = result
    else {
        panic!()
    };
    assert!(is_repository);
    assert_eq!(branch.as_deref(), Some("work/session"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "hello.txt");
    assert_eq!(files[0].index_status, "A");
    assert_eq!(files[0].worktree_status, "M");
    for staged in [true, false] {
        let FilesystemResponse::Diff { patch, .. } = execute(
            dir.path(),
            &request(FilesystemOperation::Diff { is_staged: staged }, "hello.txt"),
        )
        .await
        .unwrap() else {
            panic!()
        };
        assert!(patch.contains(if staged { "+staged" } else { "+working" }));
    }
    assert!(
        execute(
            dir.path(),
            &request(FilesystemOperation::Diff { is_staged: true }, ".env")
        )
        .await
        .is_err()
    );
    let nested = dir.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert!(
        execute(&nested, &request(FilesystemOperation::Changes, ""))
            .await
            .is_err()
    );
}

#[test]
fn branch_summary_excludes_upstream_and_handles_detached_head() {
    assert_eq!(
        status::branch(b"## topic...origin/topic [ahead 2]").as_deref(),
        Some("topic")
    );
    assert_eq!(
        status::branch(b"## HEAD (no branch)").as_deref(),
        Some("HEAD")
    );
}

#[test]
fn nul_delimited_rename_preserves_spaces_and_truncation_never_invents_a_path() {
    let (files, truncated) = status::parse(b"R  new name.rs\0old name.rs\0 M unfinished").unwrap();
    assert!(truncated);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].previous_path.as_deref(), Some("old name.rs"));
    assert_eq!(files[0].path, "new name.rs");
    assert!(!status::is_visible("../secret"));
    assert!(!status::is_visible("nested/.env.test"));
}

#[tokio::test]
async fn workspace_without_git_is_an_empty_state() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        execute(dir.path(), &request(FilesystemOperation::Changes, ""))
            .await
            .unwrap(),
        FilesystemResponse::ChangedFiles {
            is_repository: false,
            ..
        }
    ));
}

#[tokio::test]
async fn read_only_inspection_never_executes_repository_clean_filters() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init"]);
    std::fs::write(dir.path().join("hello.txt"), "initial\n").unwrap();
    git(dir.path(), &["add", "hello.txt"]);
    std::fs::write(dir.path().join(".gitattributes"), "*.txt filter=fixture\n").unwrap();
    git(
        dir.path(),
        &["config", "filter.fixture.clean", "touch filter-ran; cat"],
    );
    git(dir.path(), &["config", "filter.fixture.required", "true"]);
    std::fs::write(dir.path().join("hello.txt"), "changed\n").unwrap();
    execute(dir.path(), &request(FilesystemOperation::Changes, ""))
        .await
        .unwrap();
    execute(
        dir.path(),
        &request(FilesystemOperation::Diff { is_staged: false }, "hello.txt"),
    )
    .await
    .unwrap();
    assert!(!dir.path().join("filter-ran").exists());
}

#[tokio::test]
async fn directory_diff_cannot_include_nested_protected_files() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init"]);
    std::fs::create_dir(dir.path().join("config")).unwrap();
    std::fs::write(dir.path().join("config/public.txt"), "public\n").unwrap();
    std::fs::write(dir.path().join("config/.env"), "secret-marker\n").unwrap();
    git(dir.path(), &["add", "config"]);
    assert!(
        execute(
            dir.path(),
            &request(FilesystemOperation::Diff { is_staged: true }, "config")
        )
        .await
        .is_err()
    );
    assert!(
        execute(
            dir.path(),
            &request(FilesystemOperation::Diff { is_staged: true }, "config/.env")
        )
        .await
        .is_err()
    );
    let FilesystemResponse::Diff { patch, .. } = execute(
        dir.path(),
        &request(
            FilesystemOperation::Diff { is_staged: true },
            "config/public.txt",
        ),
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert!(patch.contains("+public"));
    assert!(!patch.contains("secret-marker"));
}

#[tokio::test]
async fn reviewed_index_and_head_control_what_is_committed() {
    use gatehouse_wire::{GitOperation, GitResult};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    git(dir, &["init"]);
    git(dir, &["config", "user.name", "Fixture"]);
    git(dir, &["config", "user.email", "fixture@example.invalid"]);
    std::fs::write(dir.join("one"), "before").unwrap();
    git(dir, &["add", "one"]);
    git(dir, &["commit", "-m", "Initial"]);
    std::fs::write(dir.join("one"), "after").unwrap();
    std::fs::create_dir(dir.join("nested")).unwrap();
    std::fs::write(dir.join("nested/other"), "new").unwrap();
    let command = async |op: GitOperation, path: &str| {
        execute(
            dir,
            &request(FilesystemOperation::Git { operation: op }, path),
        )
        .await
    };
    assert!(command(GitOperation::Stage, "nested").await.is_err());
    command(GitOperation::Stage, "one").await.unwrap();
    let FilesystemResponse::Git {
        result: GitResult::Head { head, index, .. },
    } = command(GitOperation::Head, "").await.unwrap()
    else {
        panic!()
    };
    let reviewed = GitOperation::Commit {
        head: head.clone(),
        index: index.clone(),
        message: "Track one change".into(),
    };
    command(GitOperation::Stage, "nested/other").await.unwrap();
    assert!(command(reviewed.clone(), "").await.is_err());
    command(GitOperation::Unstage, "nested/other")
        .await
        .unwrap();
    command(reviewed.clone(), "").await.unwrap();
    assert!(command(reviewed, "").await.is_err());
    let FilesystemResponse::Git {
        result: GitResult::Head { head: updated, .. },
    } = command(GitOperation::Head, "").await.unwrap()
    else {
        panic!()
    };
    let mut slot = None;
    let GitResult::Export { data, total } = crate::Export::chunk(&mut slot, dir, &updated, 0)
        .await
        .unwrap()
    else {
        panic!()
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    assert_eq!(bytes.len() as u64, total);
    let bundle = root.path().join("export.bundle");
    std::fs::write(&bundle, bytes).unwrap();
    git(dir, &["bundle", "verify", bundle.to_str().unwrap()]);
}
