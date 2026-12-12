use super::store::IdentityStore;
use super::{EnrollmentOptions, load_identity};
use crate::{ControlError, Enrollment};
use gatehouse_identity::{EnrollmentToken, IdentityAuthority, MachineIdentity};
use gatehouse_wire::ProfileId;
use std::time::Duration;

#[test]
fn pending_identity_reopens_same_request_without_token_and_binds_origin() {
    let temp = tempfile::tempdir().unwrap();
    let mut options = options(temp.path().join("identity"));
    let first = IdentityStore::open(&options).unwrap();
    let csr = first.record.certificate_request_pem.clone();
    assert!(matches!(
        IdentityStore::open(&options),
        Err(ControlError::Unavailable)
    ));
    drop(first);
    let second = IdentityStore::open(&options).unwrap();
    assert_eq!(second.record.certificate_request_pem, csr);
    let json = std::fs::read_to_string(options.identity_directory.join("identity.json")).unwrap();
    assert!(!json.contains(options.bootstrap_token.expose_secret()));
    drop(second);
    options.machine_name = "other-machine".into();
    assert!(matches!(
        IdentityStore::open(&options),
        Err(ControlError::Unauthorized)
    ));
}

#[test]
fn install_rejects_wrong_key_binding_and_nonextending_renewal() {
    let temp = tempfile::tempdir().unwrap();
    let now = super::run::now().unwrap();
    let ca = IdentityAuthority::load_or_create(temp.path().join("ca"), now).unwrap();
    let options = options(temp.path().join("identity"));
    let mut store = IdentityStore::open(&options).unwrap();
    let binding = MachineIdentity {
        orchestrator_id: uuid::Uuid::now_v7(),
        profile_id: ProfileId::new(),
    };
    let wrong = gatehouse_identity::generate_csr().unwrap();
    let certificate = ca
        .issue_client(
            &wrong.certificate_request_pem,
            binding,
            now,
            Duration::from_mins(10),
        )
        .unwrap();
    assert!(
        store
            .install(response(&ca, certificate.certificate_pem), now)
            .is_err()
    );
    let certificate = ca
        .issue_client(
            &store.record.certificate_request_pem,
            binding,
            now,
            Duration::from_mins(10),
        )
        .unwrap();
    let installed = store
        .install(response(&ca, certificate.certificate_pem.clone()), now)
        .unwrap();
    assert_eq!(installed.identity.binding, binding);
    assert!(
        store
            .install(response(&ca, certificate.certificate_pem), now)
            .is_err()
    );
    let other = MachineIdentity {
        orchestrator_id: uuid::Uuid::now_v7(),
        profile_id: binding.profile_id,
    };
    let certificate = ca
        .issue_client(
            &store.record.certificate_request_pem,
            other,
            now,
            Duration::from_mins(20),
        )
        .unwrap();
    assert!(
        store
            .install(response(&ca, certificate.certificate_pem), now)
            .is_err()
    );
    let certificate = ca
        .issue_client(
            &store.record.certificate_request_pem,
            binding,
            now,
            Duration::from_mins(20),
        )
        .unwrap();
    store
        .install(response(&ca, certificate.certificate_pem), now)
        .unwrap();
    drop(store);
    assert_eq!(
        load_identity(options.identity_directory)
            .unwrap()
            .identity
            .binding,
        binding
    );
}

fn options(identity_directory: std::path::PathBuf) -> EnrollmentOptions {
    EnrollmentOptions {
        endpoint: "https://localhost:8443".into(),
        trusted_server_ca_pem: "test trust".into(),
        machine_name: "worker-1".into(),
        bootstrap_token: EnrollmentToken::mint().unwrap(),
        identity_directory,
        timeout: Duration::from_secs(5),
        poll_interval: Duration::from_millis(100),
    }
}
fn response(ca: &IdentityAuthority, certificate_pem: String) -> Enrollment {
    Enrollment {
        enrollment_id: "test".into(),
        is_approved: true,
        certificate_pem: certificate_pem.into_bytes(),
        ca_certificate_pem: ca.ca_certificate_pem().as_bytes().to_vec(),
    }
}
