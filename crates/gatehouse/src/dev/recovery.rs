use super::{
    config::Error,
    setup::{Setup, now},
};
use gatehouse_identity::verify_issued_certificate;
use mochiba_enrollment::{EnrollmentService as _, MintEnrollment};
use mochiba_state::{Gatehouse, Machine, Principal};
use orch_control::{EnrollmentOptions, InstalledIdentity};
use serde::Deserialize;
use std::{io::Read, os::unix::fs::PermissionsExt, path::Path, time::Duration};

#[derive(Deserialize)]
struct Record {
    endpoint: String,
    server_ca_pem: String,
    certificate_pem: String,
    issuer_ca_pem: String,
    private_key_pem: String,
}
impl Drop for Record {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.private_key_pem.zeroize();
    }
}

pub(super) async fn load_or_reenroll(
    server: &Gatehouse,
    admin: &Principal,
    setup: &Setup,
    directory: &Path,
    endpoint: &str,
    trust: &str,
) -> Result<InstalledIdentity, Error> {
    let identity_path = directory.join("worker-identity");
    match orch_control::load_identity(&identity_path) {
        Ok(identity) => return Ok(identity),
        Err(orch_control::ControlError::Unauthorized) => {}
        Err(error) => return Err(error.into()),
    }
    let previous = expired(&identity_path.join("identity.json"), endpoint, trust, now())?;
    if previous.binding.profile_id != setup.profile_id {
        return Err("expired development identity has a different profile".into());
    }
    let old_id = previous.binding.orchestrator_id.to_string();
    let machine = server
        .store
        .get("machines", &old_id)
        .await?
        .ok_or("expired development machine missing")?;
    let machine: Machine = serde_json::from_value(machine.value)?;
    if machine.is_revoked
        || machine.is_draining
        || machine.profile_id != setup.profile_id
        || machine.fingerprint != previous.fingerprint_sha256
    {
        return Err(
            "development identity was revoked or replaced; automatic restoration refused".into(),
        );
    }
    let token = server
        .mint_enrollment(
            admin,
            MintEnrollment {
                machine_name: "development-worker".into(),
                profile_id: setup.profile_id,
                requires_approval: false,
            },
        )
        .await?;
    let staging = tempfile::Builder::new()
        .prefix("worker-enrolling-")
        .tempdir_in(directory)?;
    std::fs::set_permissions(staging.path(), std::fs::Permissions::from_mode(0o700))?;
    let identity = orch_control::enroll_identity(EnrollmentOptions {
        endpoint: endpoint.into(),
        trusted_server_ca_pem: trust.into(),
        machine_name: "development-worker".into(),
        bootstrap_token: gatehouse_identity::EnrollmentToken::parse(token)?,
        identity_directory: staging.path().to_path_buf(),
        timeout: Duration::from_secs(30),
        poll_interval: Duration::from_millis(100),
    })
    .await
    .map_err(|error| format!("replacement development enrollment failed: {error}"))?;
    if identity.identity.binding.profile_id != setup.profile_id {
        return Err("replacement development identity has a different profile".into());
    }
    super::rotation::prepare(server, old_id, &identity, staging.path())
        .await
        .map_err(|error| format!("development rotation preparation failed: {error}"))?;
    let _stage = staging.keep();
    super::rotation::resume(server, admin, setup, directory, endpoint)
        .await
        .map_err(|error| format!("development rotation completion failed: {error}"))?
        .ok_or_else(|| "development rotation record missing".into())
}

fn expired(
    path: &Path,
    endpoint: &str,
    trust: &str,
    now: u64,
) -> Result<gatehouse_identity::VerifiedIdentity, Error> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err("development identity must be a private regular file".into());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(262_145).read_to_end(&mut bytes)?;
    if bytes.len() > 262_144 {
        return Err("development identity exceeds size limit".into());
    }
    let record: Record = serde_json::from_slice(&bytes)?;
    if record.endpoint != endpoint || record.server_ca_pem != trust {
        return Err("development identity trust or endpoint changed".into());
    }
    let certificates = rustls_pemfile::certs(&mut record.certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()?;
    if certificates.len() != 1 {
        return Err("development identity certificate invalid".into());
    }
    let (_, certificate) = x509_parser::parse_x509_certificate(&certificates[0])
        .map_err(|_| "development identity certificate invalid")?;
    let expiry = u64::try_from(certificate.validity().not_after.timestamp())?;
    if now < expiry {
        return Err("development identity failure is not certificate expiry".into());
    }
    Ok(verify_issued_certificate(
        &record.certificate_pem,
        &record.issuer_ca_pem,
        &record.private_key_pem,
        expiry
            .checked_sub(1)
            .ok_or("invalid development certificate expiry")?,
    )?)
}
