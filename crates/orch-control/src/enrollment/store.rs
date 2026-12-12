use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use gatehouse_identity::{ensure_request_key, generate_csr, verify_issued_certificate};
use orch_runtime::SecretString;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::model::{EnrollmentOptions, InstalledIdentity, ensure_origin};
use crate::spool::files::{ensure_directory, open_private};
use crate::{ControlError, Enrollment};

#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    version: u32,
    endpoint: String,
    machine_name: String,
    server_ca_pem: String,
    private_key_pem: String,
    pub(super) certificate_request_pem: String,
    certificate_pem: Option<String>,
    issuer_ca_pem: Option<String>,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.private_key_pem.zeroize();
    }
}

pub(super) struct IdentityStore {
    path: PathBuf,
    pub(super) record: Record,
    _lock: File,
}

impl IdentityStore {
    pub(super) fn open(options: &EnrollmentOptions) -> Result<Self, ControlError> {
        let lock = lock_directory(&options.identity_directory)?;
        let path = options.identity_directory.join("identity.json");
        let record = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let request = generate_csr().map_err(|_| ControlError::Invalid)?;
                Record {
                    version: 1,
                    endpoint: options.endpoint.clone(),
                    machine_name: options.machine_name.clone(),
                    server_ca_pem: options.trusted_server_ca_pem.clone(),
                    private_key_pem: request.private_key_pem.expose_secret().to_owned(),
                    certificate_request_pem: request.certificate_request_pem,
                    certificate_pem: None,
                    issuer_ca_pem: None,
                }
            }
            Err(_) => return Err(ControlError::Unavailable),
            Ok(_) => read_record(&path)?,
        };
        if record.endpoint != options.endpoint
            || record.machine_name != options.machine_name
            || record.server_ca_pem != options.trusted_server_ca_pem
        {
            return Err(ControlError::Unauthorized);
        }
        let store = Self {
            path,
            record,
            _lock: lock,
        };
        store.save()?;
        Ok(store)
    }

    pub(super) fn existing(directory: &Path) -> Result<Self, ControlError> {
        let lock = lock_directory(directory)?;
        let path = directory.join("identity.json");
        let record = read_record(&path)?;
        Ok(Self {
            path,
            record,
            _lock: lock,
        })
    }

    pub(super) fn installed(&self, now: u64) -> Result<InstalledIdentity, ControlError> {
        self.record.installed(now)
    }

    pub(super) fn install(
        &mut self,
        response: Enrollment,
        now: u64,
    ) -> Result<InstalledIdentity, ControlError> {
        let certificate =
            String::from_utf8(response.certificate_pem).map_err(|_| ControlError::Invalid)?;
        let issuer =
            String::from_utf8(response.ca_certificate_pem).map_err(|_| ControlError::Invalid)?;
        let verified =
            verify_issued_certificate(&certificate, &issuer, &self.record.private_key_pem, now)
                .map_err(|_| ControlError::Unauthorized)?;
        if self.record.certificate_pem.is_some() {
            let previous = self.installed(now)?;
            if previous.identity.binding != verified.binding
                || verified.expires_at_unix_seconds <= previous.identity.expires_at_unix_seconds
            {
                return Err(ControlError::Unauthorized);
            }
        }
        self.record.certificate_pem = Some(certificate);
        self.record.issuer_ca_pem = Some(issuer);
        self.save()?;
        self.installed(now)
    }

    fn save(&self) -> Result<(), ControlError> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(&self.record).map_err(|_| ControlError::Invalid)?);
        if bytes.len() > 262_144 {
            return Err(ControlError::Invalid);
        }
        let parent = self.path.parent().ok_or(ControlError::Invalid)?;
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|_| ControlError::Persistence)?;
        file.write_all(&bytes)
            .map_err(|_| ControlError::Persistence)?;
        file.as_file()
            .sync_all()
            .map_err(|_| ControlError::Persistence)?;
        file.persist(&self.path)
            .map_err(|_| ControlError::Persistence)?;
        File::open(parent)
            .and_then(|file| file.sync_all())
            .map_err(|_| ControlError::Persistence)
    }
}

impl Record {
    pub(super) fn installed(&self, now: u64) -> Result<InstalledIdentity, ControlError> {
        let certificate = self
            .certificate_pem
            .as_ref()
            .ok_or(ControlError::EnrollmentPending)?;
        let issuer = self.issuer_ca_pem.as_ref().ok_or(ControlError::Invalid)?;
        let identity = verify_issued_certificate(certificate, issuer, &self.private_key_pem, now)
            .map_err(|_| ControlError::Unauthorized)?;
        Ok(InstalledIdentity {
            endpoint: self.endpoint.clone(),
            machine_name: self.machine_name.clone(),
            server_ca_pem: self.server_ca_pem.clone(),
            certificate_pem: certificate.clone(),
            issuer_ca_pem: issuer.clone(),
            private_key_pem: SecretString::new(&self.private_key_pem),
            identity,
        })
    }
}

pub(super) fn read_record(path: &Path) -> Result<Record, ControlError> {
    let file = open_private(path, false)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(262_145)
        .read_to_end(&mut bytes)
        .map_err(|_| ControlError::Unavailable)?;
    if bytes.len() > 262_144 {
        return Err(ControlError::Invalid);
    }
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| ControlError::Invalid)?;
    if record.version != 1 || record.certificate_pem.is_some() != record.issuer_ca_pem.is_some() {
        return Err(ControlError::Invalid);
    }
    ensure_origin(
        &record.endpoint,
        &record.machine_name,
        &record.server_ca_pem,
    )?;
    ensure_request_key(&record.certificate_request_pem, &record.private_key_pem)
        .map_err(|_| ControlError::Invalid)?;
    Ok(record)
}

fn lock_directory(path: &Path) -> Result<File, ControlError> {
    ensure_directory(path)?;
    let lock = open_private(&path.join("identity.lock"), true)?;
    lock.try_lock().map_err(|_| ControlError::Unavailable)?;
    Ok(lock)
}
