use gatehouse_wire::*;
use gatehouse_workspace::*;
use mochiba_accounts::UserAccounts;
use mochiba_gateway::MachineStream;
use mochiba_sessions::{SessionAdmission, SessionPolicy};
use mochiba_state::workspace_artifacts::Entry;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};
use mochiba_workspaces::{
    WorkspaceArtifactsAcquire, WorkspaceArtifactsCache, WorkspaceArtifactsConfiguration,
    WorkspaceArtifactsDownload, WorkspaceArtifactsSupport, WorkspaceBindings, WorkspaceService,
};
use orch_workspace_git::{Limits, Manifest, Snapshot};
use std::{path::Path, process::Command, sync::Arc};

fn git(path: &Path, arguments: &[&str]) -> String {
    let result = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .current_dir(path)
        .args(arguments)
        .output()
        .unwrap();
    assert!(result.status.success(), "offline Git fixture failed");
    String::from_utf8(result.stdout).unwrap().trim().into()
}
async fn snapshot(root: &Path) -> Snapshot {
    let repo = tempfile::tempdir_in(root).unwrap();
    git(repo.path(), &["init", "--initial-branch=workspace"]);
    let mut contents = vec![0; 600_000];
    let mut seed = 42_u64;
    for byte in &mut contents {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *byte = seed.to_le_bytes()[0];
    }
    std::fs::write(repo.path().join("source.txt"), &contents).unwrap();
    git(repo.path(), &["add", "source.txt"]);
    git(repo.path(), &["commit", "-m", "fixture"]);
    let commit = git(repo.path(), &["rev-parse", "HEAD"]);
    git(
        repo.path(),
        &[
            "bundle",
            "create",
            "snapshot.bundle",
            "refs/heads/workspace",
        ],
    );
    let bytes = std::fs::read(repo.path().join("snapshot.bundle")).unwrap();
    let manifest = Manifest {
        repository: "https://git.example.invalid/repository.git".into(),
        commit,
        sha256: mochiba_state::digest(&bytes),
        bundle_bytes: bytes.len() as u64,
        file_count: 1,
        checkout_bytes: contents.len() as u64,
    };
    orch_workspace_git::import_snapshot(
        root,
        &manifest,
        &repo.path().join("snapshot.bundle"),
        &Limits::default(),
    )
    .await
    .unwrap()
}
async fn fixture() -> (
    tempfile::TempDir,
    Gatehouse,
    Principal,
    Profile,
    Workspace,
    Machine,
    StartSessionEnvelope,
) {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let server = server
        .with_workspace_git(directory.path(), &["https://git.example.invalid".into()])
        .unwrap();
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&actor, None, profile.clone())
        .await
        .unwrap();
    let machine = Machine {
        id: RequestId::new().to_string(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fixture".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(RequestId::new()),
        capacity: 8,
        capabilities: std::collections::BTreeSet::default(),
        acp_agents: Vec::new(),
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: std::collections::BTreeMap::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", &machine.id, None, &machine)
        .await
        .unwrap();
    server
        .connections
        .lock()
        .await
        .insert(machine.id.clone(), machine.connection_id.unwrap());
    let workspace = Workspace {
        id: "artifact-workspace".into(),
        label: "Artifact workspace".into(),
        owner_id: actor.actor_id,
        enabled: true,
        allowed_profiles: [profile.id].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Git {
            repository: "https://git.example.invalid/repository.git".into(),
            reference: "HEAD".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Gatehouse,
            ssh_known_hosts: None,
            ca_pem: None,
        },
        durability: Durability::Persistent,
        placement: PlacementPolicy::Orchestrator {
            machine_id: machine.id.clone(),
        },
        transfer: TransferPolicy::default(),
    };
    server
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();
    let envelope = StartSessionEnvelope {
        actor_id: actor.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace".into(),
            execution: profile.execution.clone(),
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::Untrusted,
                allowed_approval_policies: profile.approval_policies.clone(),
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    (
        directory, server, actor, profile, workspace, machine, envelope,
    )
}
async fn stage(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    workspace: &Workspace,
    envelope: &StartSessionEnvelope,
    snapshot: Snapshot,
) {
    server
        .workspace_artifacts
        .as_ref()
        .unwrap()
        .insert(
            envelope.request.session_id,
            Entry {
                actor: actor.actor_id,
                profile: profile.id,
                workspace: workspace.id.clone(),
                revision: 1,
                snapshot: Arc::new(snapshot),
                expires: mochiba_state::now() + 300,
                descriptor: None,
                served_bytes: 0,
            },
        )
        .await
        .unwrap();
}
async fn launch(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    envelope: StartSessionEnvelope,
) -> WorkspaceGitArtifact {
    server
        .start_configured(
            actor,
            "",
            envelope.clone(),
            vec![],
            None,
            Some(mochiba_workspaces::WorkspaceStart {
                id: workspace.id.clone(),
                revision: 1,
            }),
        )
        .await
        .unwrap();
    server
        .workspace_session_binding(envelope.request.session_id)
        .await
        .unwrap()
        .unwrap()
        .git
        .unwrap()
        .artifact
        .unwrap()
}
#[tokio::test]
async fn artifact_scope_rechecks_connection_revision_actor_and_exact_manifest() {
    let (dir, server, actor, profile, workspace, machine, envelope) = fixture().await;
    stage(
        &server,
        &actor,
        &profile,
        &workspace,
        &envelope,
        snapshot(dir.path()).await,
    )
    .await;
    let descriptor = launch(&server, &actor, &workspace, envelope).await;
    let bytes = server
        .workspace_artifact_chunk(&machine.id, &descriptor, 0)
        .await
        .unwrap();
    assert_eq!(bytes.len(), WORKSPACE_ARTIFACT_CHUNK_BYTES);
    let mut transferred = bytes;
    while transferred.len() < usize::try_from(descriptor.manifest.bundle_bytes).unwrap() {
        transferred.extend(
            server
                .workspace_artifact_chunk(&machine.id, &descriptor, transferred.len() as u64)
                .await
                .unwrap(),
        );
    }
    assert_eq!(
        mochiba_state::digest(&transferred),
        descriptor.manifest.sha256
    );
    assert!(matches!(
        server
            .workspace_artifact_chunk("another-machine", &descriptor, 0)
            .await,
        Err(ServerError::Forbidden)
    ));
    for field in [
        "actor",
        "session",
        "connection",
        "digest",
        "placement",
        "generation",
        "revision",
    ] {
        let mut forged = descriptor.clone();
        match field {
            "actor" => forged.actor_id = ActorId::new(),
            "session" => forged.session_id = SessionId::new(),
            "connection" => forged.connection_id = RequestId::new(),
            "digest" => forged.manifest.sha256 = "f".repeat(64),
            "placement" => forged.placement_id = "other-placement".into(),
            "generation" => forged.generation += 1,
            "revision" => forged.workspace_revision += 1,
            _ => unreachable!(),
        }
        assert!(
            server
                .workspace_artifact_chunk(&machine.id, &forged, 0)
                .await
                .is_err(),
            "{field}"
        );
    }
    assert!(
        server
            .workspace_artifact_chunk(&machine.id, &descriptor, 1)
            .await
            .is_err()
    );
    let mut updated = workspace.clone();
    updated.label = "Renamed".into();
    server
        .put_workspace(&actor, Some(1), updated)
        .await
        .unwrap();
    assert!(matches!(
        server
            .workspace_artifact_chunk(&machine.id, &descriptor, 0)
            .await,
        Err(ServerError::Conflict)
    ));
}
#[tokio::test]
async fn artifact_revocation_expiry_and_assignment_ack_remove_transfer_access() {
    let (dir, server, actor, profile, workspace, machine, envelope) = fixture().await;
    stage(
        &server,
        &actor,
        &profile,
        &workspace,
        &envelope,
        snapshot(dir.path()).await,
    )
    .await;
    let descriptor = launch(&server, &actor, &workspace, envelope).await;
    let mut expired = descriptor.clone();
    expired.expires_at_unix_seconds = mochiba_state::now();
    assert!(
        server
            .workspace_artifact_chunk(&machine.id, &expired, 0)
            .await
            .is_err()
    );
    let mut changed = machine.clone();
    changed.connection_id = Some(RequestId::new());
    changed.next_assignment = 1;
    server
        .save("machines", &machine.id, Some(2), &changed)
        .await
        .unwrap();
    assert!(
        server
            .workspace_artifact_chunk(&machine.id, &descriptor, 0)
            .await
            .is_err()
    );
    changed.connection_id = machine.connection_id;
    server
        .save("machines", &machine.id, Some(3), &changed)
        .await
        .unwrap();
    server
        .assignment_result(
            &machine.id,
            machine.connection_id.unwrap(),
            1,
            false,
            Some(orch_control::AssignmentFailure::Failed),
        )
        .await
        .unwrap();
    assert!(
        server
            .workspace_artifacts
            .as_ref()
            .unwrap()
            .entries
            .lock()
            .await
            .is_empty()
    );
    assert!(
        server
            .workspace_artifact_chunk(&machine.id, &descriptor, 0)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn untrusted_repository_never_fetches_and_cache_is_private() {
    let (dir, server, actor, profile, mut workspace, _, envelope) = fixture().await;
    assert!(
        server
            .clone()
            .with_workspace_git(dir.path(), &["http://localhost".into()])
            .is_err()
    );
    workspace.id = "untrusted-workspace".into();
    workspace.source = WorkspaceSource::Git {
        repository: "https://untrusted.invalid/repo.git".into(),
        reference: "HEAD".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Gatehouse,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    server
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();
    assert!(
        server
            .prepare_gatehouse_git(&actor, &workspace.id, 1, &envelope)
            .await
            .is_err()
    );
    assert!(
        server
            .workspace_artifacts
            .as_ref()
            .unwrap()
            .entries
            .lock()
            .await
            .is_empty()
    );
    let _ = profile;
}

#[tokio::test]
async fn mtls_download_verifies_bundle_before_materializing_files() {
    let (dir, server, actor, profile, workspace, mut machine, envelope) = fixture().await;
    stage(
        &server,
        &actor,
        &profile,
        &workspace,
        &envelope,
        snapshot(dir.path()).await,
    )
    .await;
    let csr = gatehouse_identity::generate_csr().unwrap();
    let certificate = server
        .authority
        .issue_client(
            &csr.certificate_request_pem,
            gatehouse_identity::MachineIdentity {
                orchestrator_id: machine.id.parse().unwrap(),
                profile_id: profile.id,
            },
            mochiba_state::now(),
            std::time::Duration::from_mins(10),
        )
        .unwrap();
    machine.fingerprint = certificate.identity.fingerprint_sha256;
    machine.expires_at = certificate.identity.expires_at_unix_seconds;
    server
        .save("machines", &machine.id, Some(1), &machine)
        .await
        .unwrap();
    let descriptor = launch(&server, &actor, &workspace, envelope).await;
    let (endpoint, ca, task) = serve(server.clone()).await;
    let task = AbortOnDrop(task);
    let connector = orch_control::GrpcConnector::new(orch_control::TlsConfig {
        endpoint: endpoint.clone(),
        server_ca_pem: ca.clone(),
        client_certificate_pem: certificate.certificate_pem.into_bytes(),
        client_private_key_pem: orch_runtime::SecretString::new(
            csr.private_key_pem.expose_secret(),
        ),
    })
    .unwrap();
    let receiver = tempfile::tempdir_in(dir.path()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(receiver.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let result = connector
        .download_artifact(&descriptor, receiver.path(), &Limits::default())
        .await
        .unwrap();
    assert_eq!(result.manifest().sha256, descriptor.manifest.sha256);
    let placed = orch_workspace_git::materialize(
        &result,
        receiver.path(),
        "checked-out",
        None,
        &Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::metadata(placed.path.join("source.txt"))
            .unwrap()
            .len(),
        600_000
    );
    assert!(
        orch_workspace_git::materialize(
            &result,
            receiver.path(),
            "checked-out",
            None,
            &Limits::default()
        )
        .await
        .is_err()
    );
    let mut corrupted = descriptor.clone();
    corrupted.manifest.sha256 = "f".repeat(64);
    assert!(
        connector
            .download_artifact(&corrupted, receiver.path(), &Limits::default())
            .await
            .is_err()
    );
    server
        .release_workspace_artifact(descriptor.session_id, Some(descriptor.artifact_id))
        .await;
    assert!(
        connector
            .download_artifact(&descriptor, receiver.path(), &Limits::default())
            .await
            .is_err()
    );
    drop(task);
}
struct AbortOnDrop(tokio::task::JoinHandle<Result<(), tonic::transport::Error>>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(
    server: Gatehouse,
) -> (
    String,
    Vec<u8>,
    tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
    let mut params = CertificateParams::new(vec!["test-ca".into()]).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = CertifiedIssuer::self_signed(params, ca_key).unwrap();
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = Server::builder()
        .tls_config(
            ServerTlsConfig::new()
                .identity(Identity::from_pem(certificate.pem(), key.serialize_pem()))
                .client_ca_root(Certificate::from_pem(server.authority.ca_certificate_pem()))
                .client_auth_optional(true),
        )
        .unwrap()
        .add_service(mochiba_gateway::Gateway(server));
    let task = tokio::spawn(
        service.serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    (
        format!("https://localhost:{port}"),
        ca.pem().into_bytes(),
        task,
    )
}

#[tokio::test]
async fn artifact_read_budget_and_cache_release_are_bounded() {
    let (dir, server, actor, profile, workspace, machine, envelope) = fixture().await;
    let artifact = snapshot(dir.path()).await;
    let cached_path = artifact.bundle_path();
    stage(&server, &actor, &profile, &workspace, &envelope, artifact).await;
    let descriptor = launch(&server, &actor, &workspace, envelope).await;
    let mut supplied = 0_u64;
    while let Ok(chunk) = server
        .workspace_artifact_chunk(&machine.id, &descriptor, 0)
        .await
    {
        supplied += chunk.len() as u64;
    }
    assert!(supplied <= descriptor.manifest.bundle_bytes * 2);
    assert!(supplied >= descriptor.manifest.bundle_bytes);
    server
        .release_workspace_artifact(descriptor.session_id, Some(descriptor.artifact_id))
        .await;
    assert!(!cached_path.exists());
}
#[tokio::test]
async fn support_only_reports_the_visible_saved_repository() {
    let (_dir, server, actor, _profile, workspace, _machine, _envelope) = fixture().await;
    let supported = server
        .workspace_git_support(&actor, &workspace.id)
        .await
        .unwrap();
    assert!(supported.gatehouse);
    assert!(!supported.has_ready_placement);
    let stranger = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
    };
    assert!(
        server
            .workspace_git_support(&stranger, &workspace.id)
            .await
            .is_err()
    );
    let mut unavailable = server.clone();
    unavailable.workspace_artifacts = None;
    assert!(
        !unavailable
            .workspace_git_support(&actor, &workspace.id)
            .await
            .unwrap()
            .gatehouse
    );
}

#[tokio::test]
async fn private_git_rpc_authenticates_machine_and_rechecks_live_connection() {
    let (_dir, server, _actor, _profile, binding, mut machine) =
        crate::workspaces::credentials::fixture().await;
    let (endpoint, ca, task) = serve(server.clone()).await;
    let _task = AbortOnDrop(task);
    let revision = server
        .store
        .get("machines", &machine.id)
        .await
        .unwrap()
        .unwrap()
        .revision;
    let client = machine_client(&server, &endpoint, &ca, &mut machine, Some(revision)).await;
    match client.workspace_git_credentials(&binding).await.unwrap() {
        orch_workspace_git::GitCredentials::HttpsToken { username, token } => {
            assert_eq!(username.as_str(), "fixture");
            assert_eq!(token.as_str(), "synthetic-git-token");
        }
        _ => panic!("expected HTTPS credential"),
    }
    let mut other = machine.clone();
    other.id = RequestId::new().to_string();
    let other_client = machine_client(&server, &endpoint, &ca, &mut other, None).await;
    assert!(
        other_client
            .workspace_git_credentials(&binding)
            .await
            .is_err()
    );
    let mut expired = binding.clone();
    expired
        .git
        .as_mut()
        .unwrap()
        .credential
        .as_mut()
        .unwrap()
        .expires_at_unix_seconds = mochiba_state::now();
    assert!(client.workspace_git_credentials(&expired).await.is_err());
    server.connections.lock().await.remove(&machine.id);
    assert!(client.workspace_git_credentials(&binding).await.is_err());
}
async fn machine_client(
    server: &Gatehouse,
    endpoint: &str,
    ca: &[u8],
    machine: &mut Machine,
    revision: Option<u64>,
) -> orch_control::GrpcConnector {
    let csr = gatehouse_identity::generate_csr().unwrap();
    let certificate = server
        .authority
        .issue_client(
            &csr.certificate_request_pem,
            gatehouse_identity::MachineIdentity {
                orchestrator_id: machine.id.parse().unwrap(),
                profile_id: machine.profile_id,
            },
            mochiba_state::now(),
            std::time::Duration::from_mins(10),
        )
        .unwrap();
    machine.fingerprint = certificate.identity.fingerprint_sha256;
    machine.expires_at = certificate.identity.expires_at_unix_seconds;
    server
        .save("machines", &machine.id, revision, machine)
        .await
        .unwrap();
    orch_control::GrpcConnector::new(orch_control::TlsConfig {
        endpoint: endpoint.into(),
        server_ca_pem: ca.to_vec(),
        client_certificate_pem: certificate.certificate_pem.into_bytes(),
        client_private_key_pem: orch_runtime::SecretString::new(
            csr.private_key_pem.expose_secret(),
        ),
    })
    .unwrap()
}

#[tokio::test]
async fn support_distinguishes_admin_visibility_from_owner_direct_and_team_use() {
    let (dir, server, admin, profile, mut workspace, _, _) = fixture().await;
    let vault =
        gatehouse_vault::Vault::open(server.store.clone(), &dir.path().join("support-vault.key"))
            .await
            .unwrap();
    let server = server.with_vault(Arc::new(vault));
    let owner = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            mochiba_accounts::CreateUser {
                principal: owner.clone(),
                username: "workspace-owner".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    workspace.id = "personal-support".into();
    workspace.owner_id = owner.actor_id;
    workspace.source = WorkspaceSource::Empty;
    server
        .put_workspace(&admin, None, workspace.clone())
        .await
        .unwrap();
    assert!(server.workspace(&admin, &workspace.id).await.is_ok());
    assert!(!is_usable(&server, &admin, &workspace.id).await);
    assert!(is_usable(&server, &owner, &workspace.id).await);
    workspace.access.users.insert(admin.actor_id);
    server
        .put_workspace(&admin, Some(1), workspace.clone())
        .await
        .unwrap();
    assert!(is_usable(&server, &admin, &workspace.id).await);
    workspace.access.users.clear();
    let access = gatehouse_vault::Access {
        actor_id: admin.actor_id,
        is_admin: true,
    };
    let mut team = gatehouse_vault::Team {
        id: "support-team".into(),
        name: "Support team".into(),
        members: [admin.actor_id].into(),
        is_active: true,
    };
    server
        .vault()
        .unwrap()
        .create_team(access, team.clone())
        .await
        .unwrap();
    workspace.access.teams.insert(team.id.clone());
    server
        .put_workspace(&admin, Some(2), workspace.clone())
        .await
        .unwrap();
    assert!(is_usable(&server, &admin, &workspace.id).await);
    team.members.clear();
    server
        .vault()
        .unwrap()
        .update_team(access, team.clone(), 1)
        .await
        .unwrap();
    assert!(!is_usable(&server, &admin, &workspace.id).await);
    team.members.insert(admin.actor_id);
    team.is_active = false;
    server
        .vault()
        .unwrap()
        .update_team(access, team, 2)
        .await
        .unwrap();
    assert!(!is_usable(&server, &admin, &workspace.id).await);
    workspace.enabled = false;
    server
        .put_workspace(&admin, Some(3), workspace.clone())
        .await
        .unwrap();
    assert!(!is_usable(&server, &owner, &workspace.id).await);
}

async fn is_usable(server: &Gatehouse, actor: &Principal, workspace: &str) -> bool {
    server
        .workspace_git_support(actor, workspace)
        .await
        .unwrap()
        .can_use
}

#[tokio::test]
async fn support_projects_credential_profile_scope_and_skips_it_for_ready_files() {
    let (_dir, server, owner, profile, binding, _) =
        crate::workspaces::credentials::fixture().await;
    let mut workspace = server
        .workspace(&owner, &binding.workspace_id)
        .await
        .unwrap()
        .value;
    assert_eq!(
        server
            .workspace_git_support(&owner, &workspace.id)
            .await
            .unwrap()
            .git_credential_profiles,
        Some(vec![profile.id])
    );
    let reader = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &owner,
            mochiba_accounts::CreateUser {
                principal: reader.clone(),
                username: "workspace-reader".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    workspace.access.users.insert(reader.actor_id);
    server
        .put_workspace(&owner, Some(1), workspace.clone())
        .await
        .unwrap();
    let support = server
        .workspace_git_support(&reader, &workspace.id)
        .await
        .unwrap();
    assert!(support.can_use);
    assert_eq!(support.git_credential_profiles, Some(Vec::new()));
    let placement = server
        .store
        .get("workspace_placements", &workspace.id)
        .await
        .unwrap()
        .unwrap();
    let mut value = placement.value;
    value["is_ready"] = true.into();
    value["placement"]["checked_out_commit"] = "a".repeat(40).into();
    server
        .save(
            "workspace_placements",
            &workspace.id,
            Some(placement.revision),
            &value,
        )
        .await
        .unwrap();
    assert_eq!(
        server
            .workspace_git_support(&reader, &workspace.id)
            .await
            .unwrap()
            .git_credential_profiles,
        None
    );
}

const TEST_SSH_KNOWN_HOSTS: &str = "git.example.invalid ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n";
const TEST_CA_PEM: &str = "-----BEGIN CERTIFICATE-----\nMCACAwEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ==\n-----END CERTIFICATE-----\n";

fn ssh_git_source(acquisition: AcquisitionRoute, ssh_known_hosts: Option<&str>) -> WorkspaceSource {
    WorkspaceSource::Git {
        repository: "ssh://git@git.example.invalid/team/project.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition,
        ssh_known_hosts: ssh_known_hosts.map(str::to_owned),
        ca_pem: None,
    }
}

#[tokio::test]
async fn ssh_gatehouse_origins_and_custom_ca_require_pinned_trust() {
    use orch_workspace_git::TrustedOrigin;

    let (dir, server, actor, _, mut workspace, _, envelope) = fixture().await;
    for bad in [
        TrustedOrigin {
            origin: "https://git.example.invalid".into(),
            ca_pem: Some(
                format!(
                    "-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n",
                    label = "PRIVATE KEY"
                )
                .into_bytes(),
            ),
            ssh_known_hosts: None,
        },
        TrustedOrigin {
            origin: "ssh://git.example.invalid".into(),
            ca_pem: Some(TEST_CA_PEM.as_bytes().to_vec()),
            ssh_known_hosts: None,
        },
    ] {
        assert!(
            server
                .clone()
                .with_workspace_git_origins(dir.path(), vec![bad])
                .is_err()
        );
    }

    let server_unpinned = server
        .clone()
        .with_workspace_git_origins(
            dir.path(),
            vec![
                TrustedOrigin {
                    origin: "https://git.example.invalid".into(),
                    ca_pem: Some(TEST_CA_PEM.as_bytes().to_vec()),
                    ssh_known_hosts: None,
                },
                TrustedOrigin {
                    origin: "ssh://git.example.invalid".into(),
                    ca_pem: None,
                    ssh_known_hosts: None,
                },
            ],
        )
        .unwrap();

    workspace.id = "ssh-unpinned".into();
    workspace.source = ssh_git_source(AcquisitionRoute::Gatehouse, None);
    server_unpinned
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();

    assert!(
        !server_unpinned
            .workspace_git_support(&actor, &workspace.id)
            .await
            .unwrap()
            .gatehouse
    );
    assert!(matches!(
        server_unpinned
            .prepare_gatehouse_git(&actor, &workspace.id, 1, &envelope)
            .await,
        Err(ServerError::Unavailable)
    ));

    let mut workspace_pinned = workspace.clone();
    workspace_pinned.id = "ssh-pinned".into();
    workspace_pinned.source =
        ssh_git_source(AcquisitionRoute::Gatehouse, Some(TEST_SSH_KNOWN_HOSTS));
    server_unpinned
        .put_workspace(&actor, None, workspace_pinned.clone())
        .await
        .unwrap();
    assert!(
        server_unpinned
            .workspace_git_support(&actor, &workspace_pinned.id)
            .await
            .unwrap()
            .gatehouse
    );

    let server_pinned = server
        .with_workspace_git_origins(
            dir.path(),
            vec![TrustedOrigin {
                origin: "ssh://git.example.invalid".into(),
                ca_pem: None,
                ssh_known_hosts: Some(TEST_SSH_KNOWN_HOSTS.into()),
            }],
        )
        .unwrap();
    assert!(
        server_pinned
            .workspace_git_support(&actor, &workspace.id)
            .await
            .unwrap()
            .gatehouse
    );
}

#[tokio::test]
async fn ssh_orchestrator_origin_requires_pinned_known_hosts() {
    use mochiba_workspaces::WorkspaceAdmissionService;

    let (_dir, server, actor, profile, mut workspace, mut machine, mut envelope) = fixture().await;
    workspace.id = "ssh-orch".into();
    workspace.source = WorkspaceSource::Git {
        repository: "ssh://git@git.example.invalid/team/project.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    server
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();
    machine.workspace_git_origins = vec!["ssh://git.example.invalid".into()];
    let (doc, _): (_, Machine) = server.document("machines", &machine.id).await.unwrap();
    server
        .save("machines", &machine.id, Some(doc.revision), &machine)
        .await
        .unwrap();

    let start_spec = mochiba_workspaces::WorkspaceStart {
        id: workspace.id.clone(),
        revision: 1,
    };
    assert!(matches!(
        server
            .prepare_workspace_admission(
                &actor,
                &profile,
                &mut envelope,
                &machine.id,
                Some(&start_spec),
            )
            .await,
        Err(ServerError::Unavailable)
    ));

    machine.is_workspace_git_ssh_known_hosts_available = true;
    let (doc, _): (_, Machine) = server.document("machines", &machine.id).await.unwrap();
    server
        .save("machines", &machine.id, Some(doc.revision), &machine)
        .await
        .unwrap();
    let admission = server
        .prepare_workspace_admission(
            &actor,
            &profile,
            &mut envelope,
            &machine.id,
            Some(&start_spec),
        )
        .await
        .unwrap();
    assert_eq!(
        admission.binding.unwrap().git.unwrap().repository,
        "ssh://git@git.example.invalid/team/project.git"
    );
}
