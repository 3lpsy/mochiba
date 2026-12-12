use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use gatehouse_wire::ProfileId;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, IsCa, KeyPair, PublicKeyData, SanType,
};
use rustls::pki_types::{CertificateSigningRequestDer, pem::PemObject};
use uuid::Uuid;
use x509_parser::{certification_request::X509CertificationRequest, prelude::FromDer};

use mochiba_private_files::FileCheck;

use crate::{IdentityAuthority, IdentityError, MachineIdentity, generate_csr};

const NOW: u64 = 1_900_000_000;

fn binding() -> MachineIdentity {
    MachineIdentity {
        orchestrator_id: Uuid::now_v7(),
        profile_id: ProfileId::new(),
    }
}

#[test]
fn authority_reload_preserves_identity_and_leaf_expiry_is_enforced() {
    let directory = tempfile::TempDir::new().unwrap();
    let authority =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).unwrap();
    let ca_pem = authority.ca_certificate_pem().to_owned();
    assert!(matches!(
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW),
        Err(IdentityError::File(refusal)) if refusal.check == FileCheck::LockHeld
    ));
    let request = generate_csr().unwrap();
    assert!(!format!("{request:?}").contains(request.private_key_pem.expose_secret()));
    let identity = binding();
    let certificate = authority
        .issue_client(
            &request.certificate_request_pem,
            identity,
            NOW,
            Duration::from_mins(1),
        )
        .unwrap();
    assert_eq!(certificate.identity.binding, identity);
    assert_eq!(certificate.identity.fingerprint_sha256.len(), 64);
    assert!(matches!(
        authority.verify_peer(&certificate.certificate_der, NOW + 60),
        Err(IdentityError::Expired)
    ));
    assert!(matches!(
        authority.verify_peer(&certificate.certificate_der, NOW - 61),
        Err(IdentityError::Expired)
    ));
    drop(authority);
    let reloaded =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW + 1).unwrap();
    assert_eq!(reloaded.ca_certificate_pem(), ca_pem);
    assert_eq!(
        reloaded
            .verify_peer(&certificate.certificate_der, NOW + 1)
            .unwrap()
            .binding,
        identity
    );
    assert!(
        reloaded
            .issue_client(
                &request.certificate_request_pem,
                identity,
                NOW,
                Duration::from_secs(1)
            )
            .is_err()
    );
}

#[test]
fn requests_cannot_choose_sans_ca_constraints_or_subject_identity() {
    let directory = tempfile::TempDir::new().unwrap();
    let authority =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).unwrap();
    let key = KeyPair::generate().unwrap();
    for kind in 0..3 {
        let mut params = CertificateParams::default();
        params.distinguished_name = DistinguishedName::new();
        match kind {
            0 => params
                .subject_alt_names
                .push(SanType::URI("spiffe://other/identity".try_into().unwrap())),
            1 => params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained),
            _ => params
                .distinguished_name
                .push(rcgen::DnType::CommonName, "forged identity"),
        }
        let request = params.serialize_request(&key).unwrap().pem().unwrap();
        assert!(
            authority
                .issue_client(&request, binding(), NOW, Duration::from_mins(1))
                .is_err()
        );
    }
    assert!(
        authority
            .issue_client("not a csr", binding(), NOW, Duration::from_mins(1))
            .is_err()
    );
}

#[test]
fn csr_proof_of_possession_and_peer_authority_are_checked() {
    let directory = tempfile::TempDir::new().unwrap();
    let authority =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).unwrap();
    let request = generate_csr().unwrap();
    let mut der =
        CertificateSigningRequestDer::from_pem_slice(request.certificate_request_pem.as_bytes())
            .unwrap()
            .to_vec();
    let (_, parsed) = X509CertificationRequest::from_der(&der).unwrap();
    let original = parsed.certification_request_info.subject_pki.raw.to_vec();
    let replacement = KeyPair::generate().unwrap().subject_public_key_info();
    assert_eq!(original.len(), replacement.len());
    let offset = der
        .windows(original.len())
        .position(|bytes| bytes == original)
        .unwrap();
    der[offset..offset + original.len()].copy_from_slice(&replacement);
    let tampered = format!(
        "-----BEGIN CERTIFICATE REQUEST-----\n{}\n-----END CERTIFICATE REQUEST-----\n",
        STANDARD.encode(der)
    );
    assert!(
        authority
            .issue_client(&tampered, binding(), NOW, Duration::from_mins(1))
            .is_err()
    );
    let certificate = authority
        .issue_client(
            &request.certificate_request_pem,
            binding(),
            NOW,
            Duration::from_mins(1),
        )
        .unwrap();
    let other_directory = tempfile::TempDir::new().unwrap();
    let other_authority =
        IdentityAuthority::load_or_create(other_directory.path().join("identity"), NOW).unwrap();
    assert!(
        other_authority
            .verify_peer(&certificate.certificate_der, NOW)
            .is_err()
    );
    assert!(authority.verify_peer(b"malformed", NOW).is_err());
}

#[test]
fn mismatched_persisted_private_key_is_rejected() {
    let directory = tempfile::TempDir::new().unwrap();
    let authority =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).unwrap();
    let pem = authority.ca_certificate_pem().to_owned();
    drop(authority);
    let other_key = KeyPair::generate().unwrap();
    std::fs::write(
        directory.path().join("identity/authority.pem"),
        format!("{}{pem}", other_key.serialize_pem()),
    )
    .unwrap();
    assert!(IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).is_err());
}

#[test]
fn peer_binding_rejects_foreign_or_multiple_san_identities() {
    let directory = tempfile::TempDir::new().unwrap();
    let authority =
        IdentityAuthority::load_or_create(directory.path().join("identity"), NOW).unwrap();
    let key = KeyPair::generate().unwrap();
    let identity = binding();
    for sans in [
        vec!["spiffe://other/identity".to_owned()],
        vec![identity.san_uri().unwrap(), identity.san_uri().unwrap()],
    ] {
        let mut params = CertificateParams::default();
        params.not_before = super::model::timestamp(NOW - 1).unwrap();
        params.not_after = super::model::timestamp(NOW + 60).unwrap();
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
        params.subject_alt_names = sans
            .into_iter()
            .map(|uri| SanType::URI(uri.try_into().unwrap()))
            .collect();
        let certificate = params.signed_by(&key, &authority.issuer).unwrap();
        assert!(authority.verify_peer(certificate.der(), NOW).is_err());
    }
}

#[cfg(unix)]
#[test]
fn a_group_accessible_store_is_refused_with_its_path_and_mode() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::TempDir::new().unwrap();
    let store = directory.path().join("identity");
    drop(IdentityAuthority::load_or_create(&store, NOW).unwrap());
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o2770)).unwrap();
    let Err(IdentityError::File(refusal)) = IdentityAuthority::load_or_create(&store, NOW) else {
        panic!("a group-accessible identity store was accepted");
    };
    assert_eq!(refusal.path, store);
    // Group-writable is refused first, as a directory others could swap.
    assert_eq!(
        refusal.check,
        FileCheck::Mode {
            mode: 0o2770,
            offending: 0o020
        }
    );
    let message = IdentityError::File(refusal).to_string();
    assert!(message.contains(store.to_str().unwrap()) && message.contains("2770"));

    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        IdentityAuthority::load_or_create(&store, NOW),
        Err(IdentityError::File(refusal)) if refusal.path == store
            && refusal.check == FileCheck::Mode { mode: 0o750, offending: 0o050 }
    ));

    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bundle = store.join("authority.pem");
    std::fs::set_permissions(&bundle, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        IdentityAuthority::load_or_create(&store, NOW),
        Err(IdentityError::File(refusal))
            if refusal.path == bundle && matches!(refusal.check, FileCheck::Mode { .. })
    ));
}
