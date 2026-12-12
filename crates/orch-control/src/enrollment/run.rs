use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use orch_runtime::SecretString;

use super::model::{EnrollmentOptions, InstalledIdentity};
use super::store::{IdentityStore, read_record};
use crate::{ControlError, EnrollmentRequest, GrpcConnector};

pub async fn enroll_identity(
    options: EnrollmentOptions,
) -> Result<InstalledIdentity, ControlError> {
    options.ensure_valid()?;
    tracing::info!("orchestrator enrollment starting");
    let mut store = IdentityStore::open(&options)?;
    match store.installed(now()?) {
        Ok(identity) => {
            tracing::info!("using installed orchestrator identity");
            return Ok(identity);
        }
        Err(ControlError::EnrollmentPending) => {}
        Err(error) => {
            tracing::error!(%error, "orchestrator enrollment failed");
            return Err(error);
        }
    }
    let deadline = tokio::time::Instant::now() + options.timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(ControlError::EnrollmentPending);
        }
        let request = EnrollmentRequest {
            machine_name: options.machine_name.clone(),
            certificate_request_pem: store.record.certificate_request_pem.as_bytes().to_vec(),
            bootstrap_token: SecretString::new(options.bootstrap_token.expose_secret()),
        };
        match tokio::time::timeout(
            remaining,
            GrpcConnector::enroll(
                &options.endpoint,
                options.trusted_server_ca_pem.as_bytes(),
                request,
            ),
        )
        .await
        {
            Ok(Ok(response)) if response.is_approved => {
                tracing::info!("orchestrator enrollment approved");
                return store.install(response, now()?);
            }
            Ok(Ok(_) | Err(ControlError::Unavailable)) => {
                tracing::debug!("enrollment pending or unavailable; retrying");
            }
            Ok(Err(error)) => {
                tracing::error!(%error, "orchestrator enrollment rejected");
                return Err(error);
            }
            Err(_) => return Err(ControlError::EnrollmentPending),
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(options.poll_interval.min(remaining)).await;
    }
}

pub fn load_identity(directory: impl AsRef<Path>) -> Result<InstalledIdentity, ControlError> {
    crate::spool::files::ensure_directory(directory.as_ref())?;
    read_record(&directory.as_ref().join("identity.json"))?.installed(now()?)
}

pub(super) fn now() -> Result<u64, ControlError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| ControlError::Invalid)
}
