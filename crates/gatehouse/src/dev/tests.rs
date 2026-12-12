use mochiba_accounts::UserAccounts as _;
use mochiba_enrollment::EnrollmentService as _;
use mochiba_sessions::SessionPolicy as _;
#[tokio::test]
async fn development_bootstrap_preserves_identity_and_does_not_reset_password() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let workspace = dir.path().join("workspace");
    let (server, admin, state) =
        super::setup::initialize(&data, &workspace, "dev-admin", "mock-password-long")
            .await
            .unwrap();
    let actor = state.actor_id;
    let profile = state.profile_id;
    assert!(
        server
            .login(mochiba_accounts::Login {
                username: "dev-admin".into(),
                password: "mock-password-long".into()
            })
            .await
            .is_ok()
    );
    let original_user = server
        .store
        .get("users", &actor.to_string())
        .await
        .unwrap()
        .unwrap();
    drop(server);
    drop(admin);
    let (server, _, state) =
        super::setup::initialize(&data, &workspace, "dev-admin", "different-password")
            .await
            .unwrap();
    assert_eq!(state.actor_id, actor);
    assert_eq!(state.profile_id, profile);
    let user = server
        .store
        .get("users", &actor.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        user.value["password_hash"],
        original_user.value["password_hash"]
    );
    assert!(!user.value.to_string().contains("mock-password-long"));
}

#[tokio::test]
async fn expired_worker_reenrolls_and_archives_old_identity_without_restoring_revocation() {
    let fixture = recovery_fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!(
        "https://localhost:{}",
        listener.local_addr().unwrap().port()
    );
    write_expired_identity(&fixture, &endpoint);
    let tls = tonic::transport::ServerTlsConfig::new()
        .identity(tonic::transport::Identity::from_pem(
            &fixture.trust,
            &fixture.tls_key,
        ))
        .client_ca_root(tonic::transport::Certificate::from_pem(
            fixture.server.authority.ca_certificate_pem(),
        ))
        .client_auth_optional(true);
    let gateway = mochiba_gateway::Gateway(fixture.server.clone());
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(async move {
        tonic::transport::Server::builder()
            .tls_config(tls)
            .unwrap()
            .add_service(gateway)
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await
            .unwrap();
    });
    let identity = super::recovery::load_or_reenroll(
        &fixture.server,
        &fixture.admin,
        &fixture.setup,
        &fixture.data,
        &endpoint,
        &fixture.trust,
    )
    .await
    .unwrap();
    assert_ne!(
        identity.identity.binding.orchestrator_id.to_string(),
        fixture.old_id
    );
    assert_eq!(
        identity.identity.binding.profile_id,
        fixture.setup.profile_id
    );
    assert!(fixture.data.join("worker-identity/identity.json").is_file());
    let archive = std::fs::read_dir(fixture.data.join("retired-workers"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(archive.join("identity/identity.json").is_file());
    let old = fixture
        .server
        .store
        .get("machines", &fixture.old_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.value["is_revoked"], true);
    let journal = fixture
        .server
        .store
        .get("dev_rotation", "local")
        .await
        .unwrap()
        .unwrap();
    assert!(journal.value.is_null());
    tasks.abort_all();
}

#[tokio::test]
async fn revoked_expired_development_worker_is_not_automatically_restored() {
    let fixture = recovery_fixture().await;
    let endpoint = "https://localhost:8443";
    write_expired_identity(&fixture, endpoint);
    fixture
        .server
        .revoke_machine(&fixture.admin, &fixture.old_id)
        .await
        .unwrap();
    assert!(
        super::recovery::load_or_reenroll(
            &fixture.server,
            &fixture.admin,
            &fixture.setup,
            &fixture.data,
            endpoint,
            &fixture.trust
        )
        .await
        .is_err()
    );
    assert!(!fixture.data.join("retired-workers").exists());
    assert!(fixture.data.join("worker-identity/identity.json").is_file());
}

struct RecoveryFixture {
    _directory: tempfile::TempDir,
    data: std::path::PathBuf,
    server: mochiba_state::Gatehouse,
    admin: mochiba_state::Principal,
    setup: super::setup::Setup,
    request: gatehouse_identity::CertificateRequest,
    expired: gatehouse_identity::IssuedCertificate,
    old_id: String,
    trust: String,
    tls_key: String,
}
async fn recovery_fixture() -> RecoveryFixture {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("data");
    super::setup::ensure_private(&data).unwrap();
    let now = super::setup::now();
    let authority =
        gatehouse_identity::IdentityAuthority::load_or_create(data.join("identity"), now - 7200)
            .unwrap();
    drop(authority);
    let (server, admin, setup) = super::setup::initialize(
        &data,
        &directory.path().join("workspace"),
        "dev-admin",
        "mock-password-long",
    )
    .await
    .unwrap();
    let token = server
        .mint_enrollment(
            &admin,
            mochiba_enrollment::MintEnrollment {
                machine_name: "development-worker".into(),
                profile_id: setup.profile_id,
                requires_approval: false,
            },
        )
        .await
        .unwrap();
    let request = gatehouse_identity::generate_csr().unwrap();
    let issued = server
        .enroll(&orch_control::EnrollmentRpcRequest {
            machine_name: "development-worker".into(),
            bootstrap_token: token,
            certificate_request_pem: request.certificate_request_pem.as_bytes().to_vec(),
        })
        .await
        .unwrap();
    let old_id = gatehouse_identity::verify_issued_certificate(
        std::str::from_utf8(&issued.certificate_pem).unwrap(),
        server.authority.ca_certificate_pem(),
        request.private_key_pem.expose_secret(),
        now,
    )
    .unwrap()
    .binding
    .orchestrator_id
    .to_string();
    let expired = server
        .authority
        .issue_client(
            &request.certificate_request_pem,
            gatehouse_identity::MachineIdentity {
                orchestrator_id: old_id.parse().unwrap(),
                profile_id: setup.profile_id,
            },
            now - 3600,
            std::time::Duration::from_mins(10),
        )
        .unwrap();
    let mut machine = server
        .store
        .get("machines", &old_id)
        .await
        .unwrap()
        .unwrap();
    machine.value["fingerprint"] = serde_json::json!(expired.identity.fingerprint_sha256);
    machine.value["expires_at"] = serde_json::json!(expired.identity.expires_at_unix_seconds);
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "machines".into(),
            id: old_id.clone(),
            expected_revision: Some(machine.revision),
            value: Some(machine.value),
        }])
        .await
        .unwrap();
    let tls = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    RecoveryFixture {
        _directory: directory,
        data,
        server,
        admin,
        setup,
        request,
        expired,
        old_id,
        trust: tls.cert.pem(),
        tls_key: tls.signing_key.serialize_pem(),
    }
}
fn write_expired_identity(fixture: &RecoveryFixture, endpoint: &str) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let path = fixture.data.join("worker-identity");
    super::setup::ensure_private(&path).unwrap();
    let record = serde_json::json!({"version":1,"endpoint":endpoint,"machine_name":"development-worker","server_ca_pem":fixture.trust,"private_key_pem":fixture.request.private_key_pem.expose_secret(),"certificate_request_pem":fixture.request.certificate_request_pem,"certificate_pem":fixture.expired.certificate_pem,"issuer_ca_pem":fixture.server.authority.ca_certificate_pem()});
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path.join("identity.json"))
        .unwrap();
    file.write_all(&serde_json::to_vec(&record).unwrap())
        .unwrap();
}

#[tokio::test]
async fn development_permissions_default_to_full_access_without_replacing_saved_policy() {
    use gatehouse_wire::ApprovalPolicy;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let workspace = dir.path().join("workspace");
    let (server, admin, setup) =
        super::setup::initialize(&data, &workspace, "dev-admin", "mock-password-long")
            .await
            .unwrap();
    let document = server
        .store
        .get("profiles", &setup.profile_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut profile: mochiba_state::Profile = serde_json::from_value(document.value).unwrap();
    assert!(
        profile
            .approval_policies
            .contains(&ApprovalPolicy::FullAccess)
    );
    profile.approval_policies = [ApprovalPolicy::OnRequest].into();
    server
        .put_profile(&admin, Some(document.revision), profile)
        .await
        .unwrap();
    drop(server);
    let (server, _, setup) =
        super::setup::initialize(&data, &workspace, "dev-admin", "mock-password-long")
            .await
            .unwrap();
    let document = server
        .store
        .get("profiles", &setup.profile_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let profile: mochiba_state::Profile = serde_json::from_value(document.value).unwrap();
    assert_eq!(
        profile.approval_policies,
        [ApprovalPolicy::OnRequest].into()
    );
}
