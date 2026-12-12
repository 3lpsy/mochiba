use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gatehouse_vault::{SealedEnvelope, Vault};
use gatehouse_wire::{ActorId, RequestId};
use mochiba_state::{Gatehouse, ServerError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub(crate) const WEBHOOK_KIND: &str = "workflow_webhooks";
pub(crate) const DELIVERY_KIND: &str = "workflow_webhook_deliveries";
pub(crate) const DEDUP_KIND: &str = "workflow_webhook_dedup";

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredWebhook {
    pub owner_id: ActorId,
    pub enabled: bool,
    pub secret_hash: String,
    pub secret_prefix: String,
    pub secret_sealed: Option<SealedEnvelope>,
    pub version: u64,
    pub created_at: u64,
    pub rotated_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredDedup {
    pub received_at: u64,
    pub run_id: RequestId,
}

#[derive(Debug, Default, Clone)]
pub struct WebhookAuthHeaders {
    pub bearer_token: Option<String>,
    pub gitlab_token: Option<String>,
    pub signature_256: Option<String>,
}

pub(super) fn webhook_aad(owner_id: ActorId, workflow_id: RequestId, version: u64) -> Vec<u8> {
    format!("workflow_webhook:{owner_id}:{workflow_id}:{version}").into_bytes()
}

pub(super) fn generate_secret(
    vault: &Vault,
    owner_id: ActorId,
    workflow_id: RequestId,
    version: u64,
) -> Result<(Zeroizing<String>, String, String, SealedEnvelope), ServerError> {
    let mut raw = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *raw).map_err(|_| ServerError::Unavailable)?;
    let secret = Zeroizing::new(format!("mch_whsec_{}", URL_SAFE_NO_PAD.encode(*raw)));
    let prefix = secret.chars().take(12).collect::<String>();
    let hash = hex::encode(Sha256::digest(secret.as_bytes()));
    let aad = webhook_aad(owner_id, workflow_id, version);
    let sealed = vault.seal_bytes(&aad, secret.as_bytes())?;
    Ok((secret, prefix, hash, sealed))
}

/// Constant-time authentication supporting HMAC-SHA256 (`sha256=<hex>`) and Bearer/GitLab tokens.
pub(super) fn verify_webhook_auth(
    server: &Gatehouse,
    workflow_id: RequestId,
    stored: &StoredWebhook,
    headers: &WebhookAuthHeaders,
    body: &[u8],
) -> bool {
    if !stored.enabled {
        return false;
    }
    if let Some(sig_header) = headers.signature_256.as_deref() {
        let Some(hex_sig) = sig_header.strip_prefix("sha256=") else {
            return false;
        };
        let Ok(sig_bytes) = hex::decode(hex_sig) else {
            return false;
        };
        if sig_bytes.len() != 32 {
            return false;
        }
        let Some(sealed) = &stored.secret_sealed else {
            return false;
        };
        let Ok(vault) = server.vault() else {
            return false;
        };
        let aad = webhook_aad(stored.owner_id, workflow_id, stored.version);
        let Ok(secret) = vault.unseal_bytes(&aad, sealed) else {
            return false;
        };
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret);
        return ring::hmac::verify(&key, body, &sig_bytes).is_ok();
    }
    let token = headers
        .bearer_token
        .as_deref()
        .or(headers.gitlab_token.as_deref());
    let Some(token) = token else {
        return false;
    };
    let Ok(expected) = hex::decode(&stored.secret_hash) else {
        return false;
    };
    let actual = Sha256::digest(token.as_bytes());
    expected.len() == actual.len() && bool::from(actual.as_slice().ct_eq(&expected))
}

pub(super) fn delivery_key(owner: ActorId, workflow: RequestId, receipt: RequestId) -> String {
    format!("{owner}-{workflow}-{receipt}")
}

pub(super) fn delivery_prefix(owner: ActorId, workflow: RequestId) -> String {
    format!("{owner}-{workflow}-")
}

pub(super) fn dedup_key(owner: ActorId, workflow: RequestId, delivery_id: &str) -> String {
    let hash = mochiba_state::service::digest(delivery_id.as_bytes());
    format!("{owner}-{workflow}-{}", &hash[..32])
}
