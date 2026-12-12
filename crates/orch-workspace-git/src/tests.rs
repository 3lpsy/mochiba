use crate::*;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Anonymous;
#[async_trait::async_trait]
impl CredentialSource for Anonymous {
    async fn resolve(&self, _repository: &Repository) -> Result<GitCredentials, GitError> {
        Ok(GitCredentials::Anonymous)
    }
}
struct Denied;
#[async_trait::async_trait]
impl CredentialSource for Denied {
    async fn resolve(&self, _repository: &Repository) -> Result<GitCredentials, GitError> {
        Err(GitError::CredentialDenied)
    }
}
fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", directory)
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
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
fn fixture(root: &Path) -> PathBuf {
    let repo = root.join("origin");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("hello.txt"), "first\n").unwrap();
    git(&repo, &["add", "hello.txt"]);
    git(&repo, &["commit", "-m", "first"]);
    repo
}
fn request() -> AcquisitionRequest {
    AcquisitionRequest {
        repository: Repository::parse("https://git.example.invalid/team/project.git").unwrap(),
        reference: GitReference::Branch("main".into()),
        ca_pem: None,
        ssh_known_hosts: None,
    }
}
fn policy(limits: Limits) -> AcquisitionPolicy {
    AcquisitionPolicy {
        trusted_origins: vec![TrustedOrigin {
            origin: request().repository.origin(),
            ca_pem: None,
            ssh_known_hosts: None,
        }],
        limits,
    }
}

#[test]
fn validates_repository_references_and_limits() {
    for url in [
        "file:///tmp/repo",
        "http://example.invalid/repo",
        "https://token@example.invalid/repo",
        "https://example.invalid/repo?token=secret",
        "ssh://git:secret@example.invalid/repo",
        "https://example.invalid/",
    ] {
        assert!(Repository::parse(url).is_err(), "{url}");
    }
    assert_eq!(
        Repository::parse("ssh://git@example.invalid:2222/repo")
            .unwrap()
            .origin(),
        "ssh://example.invalid:2222"
    );
    for name in [
        "--upload-pack=evil",
        "a..b",
        "a/.git",
        "a.lock",
        "a b",
        "a:other",
        "a@{b",
    ] {
        assert!(
            GitReference::Branch(name.into()).refspec().is_err(),
            "{name}"
        );
    }
    assert!(GitReference::Tag("release/v1".into()).refspec().is_ok());
    assert!(GitReference::Commit("abc".into()).refspec().is_err());
}
#[tokio::test]
async fn pins_branch_snapshot_and_publishes_independent_checkout() {
    let cache = temporary();
    let repo = fixture(cache.path());
    let acquirer = GitAcquirer::new(cache.path(), policy(Limits::default())).unwrap();
    let snapshot = acquirer
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await
        .unwrap();
    let first = snapshot.manifest().commit.clone();
    fs::write(repo.join("hello.txt"), "second\n").unwrap();
    git(&repo, &["commit", "-am", "second"]);
    let second = acquirer
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await
        .unwrap();
    assert_ne!(first, second.manifest().commit);
    let placements = temporary();
    let result = materialize(
        &snapshot,
        placements.path(),
        "project",
        Some("work/task"),
        &Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(result.path.join("hello.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(git(&result.path, &["rev-parse", "HEAD"]), first);
    assert_eq!(
        git(&result.path, &["branch", "--show-current"]),
        "work/task"
    );
    assert_eq!(
        git(&result.path, &["remote", "get-url", "origin"]),
        request().repository.as_str()
    );
    assert!(!result.path.join(".git/objects/info/alternates").exists());
    assert!(matches!(
        materialize(
            &second,
            placements.path(),
            "project",
            None,
            &Limits::default()
        )
        .await,
        Err(GitError::DestinationConflict)
    ));
    drop(snapshot);
    assert_eq!(git(&result.path, &["show", "HEAD:hello.txt"]), "first");
}
#[tokio::test]
async fn denied_scope_and_oversized_checkout_leave_no_snapshot() {
    let cache = temporary();
    let repo = fixture(cache.path());
    let acquirer = GitAcquirer::new(cache.path(), policy(Limits::default())).unwrap();
    assert!(matches!(
        acquirer.acquire(&request(), &Denied).await,
        Err(GitError::CredentialDenied)
    ));
    let mut wrong = request();
    wrong.repository = Repository::parse("https://other.example.invalid/repo").unwrap();
    assert!(matches!(
        acquirer.acquire(&wrong, &Denied).await,
        Err(GitError::OriginDenied)
    ));
    let limits = Limits {
        max_checkout_bytes: 2,
        ..Limits::default()
    };
    let acquirer = GitAcquirer::new(cache.path(), policy(limits)).unwrap();
    assert!(matches!(
        acquirer
            .acquire_fixture(&request(), &Anonymous, &repo)
            .await,
        Err(GitError::Limit)
    ));
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 1);
}
#[tokio::test]
async fn import_verifies_digest_commit_and_tree_manifest() {
    let cache = temporary();
    let repo = fixture(cache.path());
    let limits = Limits::default();
    let snapshot = GitAcquirer::new(cache.path(), policy(limits.clone()))
        .unwrap()
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await
        .unwrap();
    let destination = temporary();
    let imported = import_snapshot(
        destination.path(),
        snapshot.manifest(),
        &snapshot.bundle_path(),
        &limits,
    )
    .await
    .unwrap();
    assert_eq!(imported.manifest().commit, snapshot.manifest().commit);
    let mut altered = snapshot.manifest().clone();
    altered.sha256 = "0".repeat(64);
    assert!(matches!(
        import_snapshot(
            destination.path(),
            &altered,
            &snapshot.bundle_path(),
            &limits
        )
        .await,
        Err(GitError::SnapshotMismatch)
    ));
    altered = snapshot.manifest().clone();
    altered.file_count += 1;
    assert!(matches!(
        import_snapshot(
            destination.path(),
            &altered,
            &snapshot.bundle_path(),
            &limits
        )
        .await,
        Err(GitError::SnapshotMismatch)
    ));
    altered = snapshot.manifest().clone();
    altered.commit = "1".repeat(40);
    assert!(matches!(
        import_snapshot(
            destination.path(),
            &altered,
            &snapshot.bundle_path(),
            &limits
        )
        .await,
        Err(GitError::SnapshotMismatch)
    ));
}
#[tokio::test]
async fn gitlinks_are_rejected_without_fetching_submodules() {
    let cache = temporary();
    let repo = fixture(cache.path());
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{commit},vendor"),
        ],
    );
    git(&repo, &["commit", "-m", "gitlink"]);
    let result = GitAcquirer::new(cache.path(), policy(Limits::default()))
        .unwrap()
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await;
    assert!(matches!(result, Err(GitError::SubmodulesUnsupported)));
}
#[test]
fn authentication_material_is_private_repository_scoped_and_ephemeral() {
    use std::os::unix::fs::PermissionsExt;
    let home = temporary();
    let request = request();
    let trust = policy(Limits::default()).trusted_origins.remove(0);
    let files = auth::prepare(
        home.path(),
        &request.repository,
        &trust,
        GitCredentials::HttpsToken {
            username: "fixture".to_owned().into(),
            token: "synthetic-test-token".to_owned().into(),
        },
        None,
    )
    .unwrap();
    let config = fs::read_to_string(&files.config).unwrap();
    assert!(config.contains("[http \"https://git.example.invalid/team/project.git\"]"));
    assert!(!config.contains("synthetic-test-token"));
    assert_eq!(
        fs::metadata(&files.config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let path = files.config;
    drop(home);
    assert!(!path.exists());
}

fn temporary() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[test]
fn ssh_never_inherits_user_identities_and_requires_pinned_hosts() {
    let repo = Repository::parse("ssh://git@git.example.invalid/team/project.git").unwrap();
    let mut trust = TrustedOrigin {
        origin: repo.origin(),
        ca_pem: None,
        ssh_known_hosts: None,
    };
    let home = temporary();
    assert!(auth::prepare(home.path(), &repo, &trust, GitCredentials::Anonymous, None).is_err());
    trust.ssh_known_hosts = Some(
        "git.example.invalid ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n"
            .into(),
    );
    let home = temporary();
    let auth = auth::prepare(home.path(), &repo, &trust, GitCredentials::Anonymous, None).unwrap();
    let command = auth.ssh_command.unwrap();
    assert!(command.contains("IdentityFile=none"));
    assert!(command.contains("IdentityAgent=none"));
    assert!(!command.contains(" -i "));
    assert!(command.contains("StrictHostKeyChecking=yes"));

    let home = temporary();
    let auth = auth::prepare(
        home.path(),
        &repo,
        &trust,
        GitCredentials::SshKey {
            private_key: format!(
                "-----BEGIN {label}-----\nAAAA\n-----END {label}-----",
                label = "OPENSSH PRIVATE KEY"
            )
            .into(),
        },
        None,
    )
    .unwrap();
    let command = auth.ssh_command.unwrap();
    assert!(command.contains(" -i "));
    assert!(command.contains("StrictHostKeyChecking=yes"));
    assert!(
        fs::read_to_string(home.path().join("identity"))
            .unwrap()
            .ends_with('\n')
    );

    trust.ssh_known_hosts = Some(
        "* ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd".into(),
    );
    let home = temporary();
    assert!(auth::prepare(home.path(), &repo, &trust, GitCredentials::Anonymous, None).is_err());
}

#[test]
fn custom_https_ca_and_origin_trust_policy_enforce_strict_validation() {
    let valid_cert = b"-----BEGIN CERTIFICATE-----\nMCACAwEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ==\n-----END CERTIFICATE-----\n";
    let repo = Repository::parse("https://git.example.invalid/team/project.git").unwrap();
    let trust = TrustedOrigin {
        origin: repo.origin(),
        ca_pem: Some(valid_cert.to_vec()),
        ssh_known_hosts: None,
    };
    let home = temporary();
    let auth = auth::prepare(home.path(), &repo, &trust, GitCredentials::Anonymous, None).unwrap();
    let config = fs::read_to_string(&auth.config).unwrap();
    assert!(config.contains("sslCAInfo"));

    let bad_trust = TrustedOrigin {
        origin: repo.origin(),
        ca_pem: Some(
            format!(
                "-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n",
                label = "PRIVATE KEY"
            )
            .into_bytes(),
        ),
        ssh_known_hosts: None,
    };
    let home = temporary();
    assert!(
        auth::prepare(
            home.path(),
            &repo,
            &bad_trust,
            GitCredentials::Anonymous,
            None
        )
        .is_err()
    );

    let cache = temporary();
    assert!(
        GitAcquirer::new(
            cache.path(),
            AcquisitionPolicy {
                trusted_origins: vec![TrustedOrigin {
                    origin: "ssh://git.example.invalid".into(),
                    ca_pem: Some(valid_cert.to_vec()),
                    ssh_known_hosts: None,
                }],
                limits: Limits::default(),
            }
        )
        .is_err()
    );
    assert!(
        GitAcquirer::new(
            cache.path(),
            AcquisitionPolicy {
                trusted_origins: vec![TrustedOrigin {
                    origin: "https://git.example.invalid".into(),
                    ca_pem: None,
                    ssh_known_hosts: Some(
                        "git.example.invalid ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n"
                            .into()
                    ),
                }],
                limits: Limits::default(),
            }
        )
        .is_err()
    );
    assert!(
        GitAcquirer::new(
            cache.path(),
            AcquisitionPolicy {
                trusted_origins: vec![TrustedOrigin {
                    origin: "ssh://git.example.invalid".into(),
                    ca_pem: None,
                    ssh_known_hosts: Some(
                        "git.example.invalid ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n"
                            .into()
                    ),
                }],
                limits: Limits::default(),
            }
        )
        .is_ok()
    );
}
#[test]
fn credential_header_matches_repository_boundary_only() {
    let home = temporary();
    let request = request();
    let trust = policy(Limits::default()).trusted_origins.remove(0);
    let auth = auth::prepare(
        home.path(),
        &request.repository,
        &trust,
        GitCredentials::HttpsToken {
            username: "fixture".to_owned().into(),
            token: "synthetic-test-token".to_owned().into(),
        },
        None,
    )
    .unwrap();
    let lookup = |url: &str| {
        Command::new("/usr/bin/git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "config",
                "--file",
                auth.config.to_str().unwrap(),
                "--get-urlmatch",
                "http.extraHeader",
                url,
            ])
            .output()
            .unwrap()
    };
    assert!(lookup(request.repository.as_str()).status.success());
    assert!(
        lookup("https://git.example.invalid/team/project.git/info/refs")
            .status
            .success()
    );
    for url in [
        "https://git.example.invalid/team/other.git",
        "https://git.example.invalid/team/project.git-evil",
        "https://other.example.invalid/team/project.git",
    ] {
        let response = lookup(url);
        assert!(!response.status.success());
        assert!(
            response.stdout.is_empty(),
            "not empty: {:?}",
            response.stdout
        );
    }
}
#[tokio::test]
async fn untrusted_parent_and_symlink_import_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let cache = temporary();
    let repo = fixture(cache.path());
    let limits = Limits::default();
    let snapshot = GitAcquirer::new(cache.path(), policy(limits.clone()))
        .unwrap()
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await
        .unwrap();
    let parent = temporary();
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        materialize(&snapshot, parent.path(), "project", None, &limits).await,
        Err(GitError::Invalid(_))
    ));
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let link = parent.path().join("linked.bundle");
    symlink(snapshot.bundle_path(), &link).unwrap();
    assert!(
        import_snapshot(cache.path(), snapshot.manifest(), &link, &limits)
            .await
            .is_err()
    );
    let link = parent.path().join("linked-parent");
    symlink(cache.path(), &link).unwrap();
    assert!(
        materialize(&snapshot, &link, "project", None, &limits)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn global_configuration_and_templates_are_not_loaded() {
    let root = temporary();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let hook = root.path().join("hook");
    fs::create_dir(&hook).unwrap();
    fs::write(hook.join("sentinel"), "unexpected template").unwrap();
    fs::write(
        home.join(".gitconfig"),
        format!(
            "[init]\n templateDir = {}\n[core]\n hooksPath = {}\n",
            hook.display(),
            hook.display()
        ),
    )
    .unwrap();
    process::run(
        &repo,
        &home,
        None,
        &Limits::default(),
        "fixture init",
        &["init", "--bare"],
    )
    .await
    .unwrap();
    assert!(!repo.join("hooks").exists());
    assert!(!repo.join("sentinel").exists());
    assert!(!git(&repo, &["config", "--list"]).contains("hooksPath"));
}

#[tokio::test]
async fn thread_worktrees_share_objects_and_keep_distinct_files_and_branches() {
    let cache = temporary();
    let repo = fixture(cache.path());
    let snapshot = GitAcquirer::new(cache.path(), policy(Limits::default()))
        .unwrap()
        .acquire_fixture(&request(), &Anonymous, &repo)
        .await
        .unwrap();
    let limits = Limits::default();
    let mut spec = gatehouse_wire::GitWorktree {
        branch: "thread/first".into(),
        pool: "a".repeat(64),
    };
    let first = materialize_worktree(&snapshot, cache.path(), "one", cache.path(), &spec, &limits)
        .await
        .unwrap();
    fs::write(first.path.join("hello.txt"), "local edit").unwrap();
    spec.branch = "thread/second".into();
    let second = materialize_worktree(&snapshot, cache.path(), "two", cache.path(), &spec, &limits)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(second.path.join("hello.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(
        git(&first.path, &["rev-parse", "--git-common-dir"]),
        git(&second.path, &["rev-parse", "--git-common-dir"])
    );
    assert_eq!(
        git(&second.path, &["branch", "--show-current"]),
        "thread/second"
    );
    assert!(
        materialize_worktree(
            &snapshot,
            cache.path(),
            "three",
            cache.path(),
            &spec,
            &limits
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn publishing_verifies_the_bundle_head_before_asking_the_remote_for_access() {
    let root = tempfile::tempdir().unwrap();
    let repo = fixture(root.path());
    let bundle = root.path().join("publish.bundle");
    git(
        &repo,
        &["bundle", "create", bundle.to_str().unwrap(), "HEAD"],
    );
    let url = Repository::parse("https://git.example.invalid/team/project.git").unwrap();
    let result = push_bundle(
        &bundle,
        &url,
        "reviewed-topic",
        &"f".repeat(40),
        GitCredentials::HttpsToken {
            username: "fixture".to_owned().into(),
            token: "fixture".to_owned().into(),
        },
    )
    .await;
    assert!(matches!(result, Err(GitError::SnapshotMismatch)));
}

#[tokio::test]
async fn stage_bundle_from_checkout_produces_verified_bounded_bundle() {
    let root = temporary();
    let repo = fixture(root.path());
    let expected_commit = git(&repo, &["rev-parse", "HEAD"]);
    let staging = root.path().join("staged");
    let limits = Limits::default();

    let staged = stage_bundle_from_checkout(
        &repo,
        "https://git.example.invalid/team/project.git",
        &staging,
        "reused.bundle",
        limits.max_bundle_bytes,
        &limits,
    )
    .await
    .unwrap();
    assert_eq!(staged.commit, expected_commit);
    assert_eq!(
        staged.canonical_url,
        "https://git.example.invalid/team/project.git"
    );
    assert_eq!(staged.sha256.len(), 64);
    assert!(staged.path.exists());
    assert!(staged.bundle_bytes > 0);

    // Oversized bundle relative to max_bytes fails closed without leaving partial files.
    let too_small = stage_bundle_from_checkout(
        &repo,
        "https://git.example.invalid/team/project.git",
        &staging,
        "tiny.bundle",
        16,
        &limits,
    )
    .await;
    assert!(matches!(too_small, Err(GitError::Limit)));
    assert!(!staging.join("tiny.bundle").exists());
    assert!(!staging.join("tiny.bundle.partial").exists());
}
