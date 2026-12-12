use super::*;
use gatehouse_wire::{
    HarnessEvent, WorkspaceGitArtifact, WorkspaceGitManifest, WorkspaceGitSource,
};
use orch_workspace_git::{GitError, Limits, Manifest, Snapshot, WorkspaceArtifactSource};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

struct LocalArtifact {
    path: PathBuf,
    downloads: AtomicUsize,
}
#[async_trait]
impl WorkspaceArtifactSource for LocalArtifact {
    async fn download(
        &self,
        artifact: &WorkspaceGitArtifact,
        cache: &Path,
        limits: &Limits,
    ) -> Result<Snapshot, GitError> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let m = &artifact.manifest;
        orch_workspace_git::import_snapshot(
            cache,
            &Manifest {
                repository: m.repository.clone(),
                commit: m.commit.clone(),
                sha256: m.sha256.clone(),
                bundle_bytes: m.bundle_bytes,
                file_count: m.file_count,
                checkout_bytes: m.checkout_bytes,
            },
            &self.path,
            limits,
        )
        .await
    }
}
fn git(path: &Path, args: &[&str]) -> String {
    let result = std::process::Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "init.templateDir=",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().into()
}
fn artifact(
    fixture: &Fixture,
    binding: &gatehouse_wire::WorkspaceBinding,
) -> (WorkspaceGitArtifact, LocalArtifact) {
    let source = fixture.temporary.path().join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-b", "workspace"]);
    fs::write(source.join("hello.txt"), "hello\n").unwrap();
    git(&source, &["add", "hello.txt"]);
    git(&source, &["commit", "-m", "fixture"]);
    let commit = git(&source, &["rev-parse", "HEAD"]);
    let path = fixture.temporary.path().join("source.bundle");
    git(
        &source,
        &[
            "bundle",
            "create",
            path.to_str().unwrap(),
            "refs/heads/workspace",
        ],
    );
    let bytes = fs::read(&path).unwrap();
    (
        WorkspaceGitArtifact {
            artifact_id: RequestId::new(),
            manifest: WorkspaceGitManifest {
                repository: "https://git.example.invalid/team/project.git".into(),
                commit,
                sha256: format!("{:x}", Sha256::digest(&bytes)),
                bundle_bytes: bytes.len() as u64,
                file_count: 1,
                checkout_bytes: 6,
            },
            workspace_id: binding.workspace_id.clone(),
            workspace_revision: 1,
            profile_id: binding.profile_id,
            actor_id: binding.actor_id,
            session_id: binding.session_id,
            conversation_id: binding.conversation_id,
            placement_id: binding.placement_id.clone(),
            generation: binding.generation,
            orchestrator_id: "test-machine".into(),
            connection_id: RequestId::new(),
            expires_at_unix_seconds: u64::MAX,
        },
        LocalArtifact {
            path,
            downloads: AtomicUsize::new(0),
        },
    )
}
#[tokio::test]
async fn imported_git_workspace_publishes_commit_before_ready_and_reuse_preserves_user_edits() {
    let fixture = Fixture::new(4);
    let (start, mut binding) = super::workspaces::managed(&fixture);
    let (artifact, source) = artifact(&fixture, &binding);
    let source = Arc::new(source);
    let commit = artifact.manifest.commit.clone();
    binding.git = Some(Box::new(WorkspaceGitSource {
        worktree: None,
        credential: None,
        repository: artifact.manifest.repository.clone(),
        reference: "main".into(),
        expected_commit: None,
        ssh_known_hosts: None,
        ca_pem: None,
        artifact: Some(artifact),
    }));
    fixture
        .manager
        .start_with_services(
            start.clone(),
            crate::SessionServices {
                workspace: Some(binding.clone()),
                workspace_artifacts: Some(source.clone()),
                ..crate::SessionServices::default()
            },
        )
        .await
        .unwrap();
    let first = fixture
        .manager
        .next_event(fixture.actor_id, start.request.session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(first.event,HarnessEvent::WorkspacePrepared{workspace} if workspace.commit==commit)
    );
    assert_eq!(
        fs::read_to_string(Path::new(&binding.path).join("hello.txt")).unwrap(),
        "hello\n"
    );
    fs::write(Path::new(&binding.path).join("hello.txt"), "user edit").unwrap();
    let mut next = fixture.start();
    next.request.workspace = binding.path.clone();
    binding.session_id = next.request.session_id;
    binding.is_create = false;
    let git = binding.git.as_mut().unwrap();
    git.artifact = None;
    git.expected_commit = Some(commit);
    fixture
        .manager
        .start_with_services(
            next,
            crate::SessionServices {
                workspace: Some(binding),
                ..crate::SessionServices::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(source.downloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        fs::read_to_string(Path::new(&start.request.workspace).join("hello.txt")).unwrap(),
        "user edit"
    );
}
#[tokio::test]
async fn artifact_scope_mismatch_is_rejected_before_download() {
    let fixture = Fixture::new(2);
    let (start, mut binding) = super::workspaces::managed(&fixture);
    let (mut artifact, source) = artifact(&fixture, &binding);
    artifact.actor_id = ActorId::new();
    let source = Arc::new(source);
    binding.git = Some(Box::new(WorkspaceGitSource {
        worktree: None,
        credential: None,
        repository: artifact.manifest.repository.clone(),
        reference: "main".into(),
        expected_commit: None,
        ssh_known_hosts: None,
        ca_pem: None,
        artifact: Some(artifact),
    }));
    assert!(
        fixture
            .manager
            .start_with_services(
                start,
                crate::SessionServices {
                    workspace: Some(binding),
                    workspace_artifacts: Some(source.clone()),
                    ..crate::SessionServices::default()
                }
            )
            .await
            .is_err()
    );
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

struct CredentialProbe(AtomicUsize);
#[async_trait]
impl orch_workspace_git::WorkspaceCredentialSource for CredentialProbe {
    async fn resolve(
        &self,
        _: &gatehouse_wire::WorkspaceBinding,
        _: &orch_workspace_git::Repository,
    ) -> Result<orch_workspace_git::GitCredentials, GitError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(GitError::CredentialDenied)
    }
}
#[tokio::test]
async fn untrusted_git_origin_never_redeems_private_credentials_or_launches_harness() {
    let fixture = Fixture::new(1);
    let (start, mut binding) = super::workspaces::managed(&fixture);
    let probe = Arc::new(CredentialProbe(AtomicUsize::new(0)));
    binding.git = Some(Box::new(WorkspaceGitSource {
        worktree: None,
        repository: "https://untrusted.example.invalid/private.git".into(),
        reference: "main".into(),
        expected_commit: None,
        ssh_known_hosts: None,
        ca_pem: None,
        artifact: None,
        credential: Some(gatehouse_wire::WorkspaceGitCredential {
            credential_id: "private-key".into(),
            connection_id: RequestId::new(),
            expires_at_unix_seconds: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 300,
        }),
    }));
    assert!(
        fixture
            .manager
            .start_with_services(
                start,
                crate::SessionServices {
                    workspace: Some(binding),
                    workspace_credentials: Some(probe.clone()),
                    ..crate::SessionServices::default()
                }
            )
            .await
            .is_err()
    );
    assert_eq!(probe.0.load(Ordering::SeqCst), 0);
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}
