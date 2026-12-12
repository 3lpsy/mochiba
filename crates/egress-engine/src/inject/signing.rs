use std::sync::{Arc, OnceLock};

use gatehouse_wire::{InjectionPlacement, InjectionSpec};
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use ring::hmac;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::sigv4::sign_aws_sigv4;
use crate::{EgressError, ResolvedSecret};

pub const MAX_SIGNED_BODY_BYTES: usize = 16 * 1024 * 1024;
const GLOBAL_SIGNING_BUFFER_BYTES: usize = 256 * 1024 * 1024;

fn signing_semaphore() -> Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(SEM.get_or_init(|| Arc::new(Semaphore::new(GLOBAL_SIGNING_BUFFER_BYTES))))
}

/// Acquires bounded memory permits from the global 256 MiB signing budget.
pub async fn acquire_signing_budget(bytes: usize) -> Result<OwnedSemaphorePermit, EgressError> {
    if bytes > MAX_SIGNED_BODY_BYTES {
        return Err(EgressError::InvalidRequest(
            "signed request body exceeds 16 MiB limit".into(),
        ));
    }
    let permits = u32::try_from(bytes.max(1)).unwrap_or(u32::MAX);
    signing_semaphore()
        .acquire_many_owned(permits)
        .await
        .map_err(|_| EgressError::Upstream("signing buffer semaphore closed".into()))
}

/// Incremental signing budget guard that caps a single body at 16 MiB before allocation.
#[derive(Default)]
pub struct SigningBudgetGuard {
    permits: Vec<OwnedSemaphorePermit>,
    total_bytes: usize,
}

impl SigningBudgetGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn reserve(&mut self, chunk_bytes: usize) -> Result<(), EgressError> {
        let next_total = self.total_bytes.saturating_add(chunk_bytes);
        if next_total > MAX_SIGNED_BODY_BYTES {
            return Err(EgressError::InvalidRequest(
                "signed request body exceeds 16 MiB limit".into(),
            ));
        }
        if chunk_bytes > 0 {
            let permit = acquire_signing_budget(chunk_bytes).await?;
            self.permits.push(permit);
            self.total_bytes = next_total;
        }
        Ok(())
    }
}

/// Applies `HmacSha256` or `AwsSigV4` signatures over a buffered request body.
pub fn apply_body_signatures(
    method: &Method,
    host: &str,
    canonical_path: &str,
    query: Option<&str>,
    headers: &mut HeaderMap,
    body: &[u8],
    signers: &[(InjectionSpec, ResolvedSecret)],
) -> Result<(), EgressError> {
    let now = OffsetDateTime::now_utc();
    for (spec, secret) in signers {
        match &spec.placement {
            InjectionPlacement::HmacSha256 {
                header,
                timestamp_header,
            } => {
                sign_hmac_sha256(
                    method,
                    canonical_path,
                    query,
                    headers,
                    body,
                    secret.as_bytes(),
                    header,
                    timestamp_header.as_deref(),
                    now,
                )?;
            }
            InjectionPlacement::AwsSigV4 { service, region } => {
                sign_aws_sigv4(
                    method,
                    host,
                    canonical_path,
                    query,
                    headers,
                    body,
                    secret.as_str()?,
                    service,
                    region,
                    now,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn sign_hmac_sha256(
    method: &Method,
    canonical_path: &str,
    query: Option<&str>,
    headers: &mut HeaderMap,
    body: &[u8],
    secret_key: &[u8],
    header: &str,
    timestamp_header: Option<&str>,
    now: OffsetDateTime,
) -> Result<(), EgressError> {
    let ts = now.unix_timestamp().to_string();
    let body_hash = sha256_hex(body);
    let path_query = match query {
        Some(q) if !q.is_empty() => format!("{canonical_path}?{q}"),
        _ => canonical_path.to_owned(),
    };
    let signing_string = format!("{}\n{path_query}\n{ts}\n{body_hash}", method.as_str());
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret_key);
    let tag = hmac::sign(&key, signing_string.as_bytes());
    let sig_hex = hex::encode(tag.as_ref());

    let ts_name =
        HeaderName::from_bytes(timestamp_header.unwrap_or("x-mochiba-date").as_bytes())
            .map_err(|_| EgressError::InvalidPolicy("invalid timestamp header name".into()))?;
    headers.insert(
        ts_name,
        HeaderValue::from_str(&ts)
            .map_err(|_| EgressError::Upstream("invalid timestamp".into()))?,
    );

    let sig_name = HeaderName::from_bytes(header.as_bytes())
        .map_err(|_| EgressError::InvalidPolicy("invalid HMAC header name".into()))?;
    let mut sig_val = HeaderValue::from_str(&sig_hex)
        .map_err(|_| EgressError::Upstream("invalid signature header".into()))?;
    sig_val.set_sensitive(true);
    headers.insert(sig_name, sig_val);
    Ok(())
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}
