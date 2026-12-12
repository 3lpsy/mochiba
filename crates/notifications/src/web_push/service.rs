use crate::web_push::{
    VapidKeyPair, encrypt_aes128gcm, endpoint_fingerprint, resolve_and_pin_client,
    resolve_public_addrs, validate_endpoint_url, validate_keys,
};
use gatehouse_trace_context::{Operation, Unit, note_host, note_status};
use gatehouse_wire::{
    ActorId, MAX_PUSH_LABEL_LEN, MAX_PUSH_PAYLOAD_BYTES, RequestId, WebPushPayload,
    WebPushSubscriptionSummary,
};
use mochiba_private_files::FileRefusal;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

const DEFAULT_PUSH_TIMEOUT: Duration = Duration::from_secs(5);
const VAPID_JWT_TTL_SECS: u64 = 12 * 3600;
const MAX_SESSION_TITLE_CHARS: usize = 120;

#[derive(Debug, thiserror::Error)]
pub enum WebPushError {
    #[error("invalid VAPID subject")]
    InvalidSubject,
    #[error("VAPID key file refused: {0}")]
    KeyFile(#[from] FileRefusal),
    #[error("invalid VAPID PKCS#8 key file")]
    InvalidKeyFile,
    #[error("invalid push subscription keys")]
    InvalidKeys,
    #[error("invalid push endpoint URL")]
    InvalidEndpoint,
    #[error("push endpoint DNS resolution timed out")]
    DnsTimeout,
    #[error("push endpoint DNS resolution failed")]
    DnsFailed,
    #[error("push payload exceeds maximum size")]
    PayloadTooLarge,
    #[error("push cryptography failed")]
    Crypto,
    #[error("push HTTP client failed")]
    Client,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Delivered,
    Expired,
    PermanentFailure,
    TransientFailure,
}

/// What a push unit's closing line says about an undelivered notification.
impl std::fmt::Display for DeliveryOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Delivered => "delivered",
            Self::Expired => "subscription expired",
            Self::PermanentFailure => "permanent failure",
            Self::TransientFailure => "transient failure",
        })
    }
}

/// Persisted browser Web Push subscription stored in `"web_push_subscriptions"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushSubscriptionRecord {
    pub id: RequestId,
    pub owner: ActorId,
    pub endpoint: String,
    pub endpoint_hash: String,
    pub endpoint_host: String,
    pub p256dh: String,
    pub auth: String,
    pub label: String,
    pub created_at: u64,
    #[serde(default)]
    pub last_used_at: Option<u64>,
}

impl WebPushSubscriptionRecord {
    /// Return a redacted summary safe for browser API responses (no raw endpoint or keys).
    pub fn summary(&self) -> WebPushSubscriptionSummary {
        WebPushSubscriptionSummary {
            id: self.id,
            endpoint_host: self.endpoint_host.clone(),
            endpoint_fingerprint: endpoint_fingerprint(&self.endpoint_hash),
            label: self.label.clone(),
            created_at: self.created_at,
            last_used_at: self.last_used_at,
        }
    }
}

/// Runtime VAPID signer and SSRF-safe RFC 8291 Web Push delivery client.
pub struct WebPushService {
    keys: VapidKeyPair,
    timeout: Duration,
    allow_private_for_test: bool,
}

impl WebPushService {
    pub fn load_or_create(path: &Path, subject: String) -> Result<Self, WebPushError> {
        let keys = VapidKeyPair::load_or_create(path, subject)?;
        Ok(Self {
            keys,
            timeout: DEFAULT_PUSH_TIMEOUT,
            allow_private_for_test: false,
        })
    }

    /// Test-only helper allowing loopback/HTTP push endpoints in offline test fixtures.
    #[must_use]
    pub fn with_allow_private_for_test(mut self) -> Self {
        self.allow_private_for_test = true;
        self
    }

    pub fn vapid_public_key(&self) -> &str {
        self.keys.public_key_b64()
    }

    pub fn vapid_subject(&self) -> &str {
        self.keys.subject()
    }

    /// Validate a push endpoint URL and verify its DNS resolution contains only public IPs.
    pub async fn validate_and_resolve_endpoint(&self, raw: &str) -> Result<Url, WebPushError> {
        let url = validate_endpoint_url(raw, self.allow_private_for_test)?;
        let _ = resolve_public_addrs(&url, self.allow_private_for_test).await?;
        Ok(url)
    }

    /// Encrypt and deliver a single Web Push notification with RFC 8292 VAPID auth.
    pub async fn send(
        &self,
        subscription: &WebPushSubscriptionRecord,
        payload: &WebPushPayload,
        ttl_secs: u32,
        urgency: &str,
    ) -> DeliveryOutcome {
        let sent = Unit::new(Operation::PushSend).run_result(async {
            match self
                .send_traced(subscription, payload, ttl_secs, urgency)
                .await
            {
                DeliveryOutcome::Delivered => Ok(()),
                failed => Err(failed),
            }
        });
        sent.await
            .map_or_else(|failed| failed, |()| DeliveryOutcome::Delivered)
    }

    async fn send_traced(
        &self,
        subscription: &WebPushSubscriptionRecord,
        payload: &WebPushPayload,
        ttl_secs: u32,
        urgency: &str,
    ) -> DeliveryOutcome {
        let Ok(url) = validate_endpoint_url(&subscription.endpoint, self.allow_private_for_test)
        else {
            return DeliveryOutcome::PermanentFailure;
        };
        let Ok(keys) = validate_keys(&subscription.p256dh, &subscription.auth) else {
            return DeliveryOutcome::PermanentFailure;
        };
        let Ok(plaintext) = serde_json::to_vec(payload) else {
            return DeliveryOutcome::PermanentFailure;
        };
        if plaintext.len() > MAX_PUSH_PAYLOAD_BYTES {
            return DeliveryOutcome::PermanentFailure;
        }
        let Ok(ciphertext) = encrypt_aes128gcm(&plaintext, &keys.p256dh, &keys.auth) else {
            return DeliveryOutcome::PermanentFailure;
        };
        let audience = url.origin().ascii_serialization();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let Ok(authorization) = self
            .keys
            .authorization_header(&audience, now, VAPID_JWT_TTL_SECS)
        else {
            return DeliveryOutcome::PermanentFailure;
        };

        note_host(&url);
        let client = match resolve_and_pin_client(&url, self.timeout, self.allow_private_for_test)
            .await
        {
            Ok(client) => client,
            Err(WebPushError::InvalidEndpoint) => return DeliveryOutcome::PermanentFailure,
            Err(error) => {
                tracing::debug!(target: "gatehouse_notifications::web_push", %error, "push endpoint client setup deferred");
                return DeliveryOutcome::TransientFailure;
            }
        };

        let response = match client
            .post(url)
            .header(http::header::AUTHORIZATION, authorization)
            .header(http::header::CONTENT_TYPE, "application/octet-stream")
            .header(http::header::CONTENT_ENCODING, "aes128gcm")
            .header("TTL", ttl_secs.to_string())
            .header("Urgency", urgency)
            .body(ciphertext)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::debug!(target: "gatehouse_notifications::web_push", %error, "push HTTP delivery error");
                return DeliveryOutcome::TransientFailure;
            }
        };

        note_status(response.status().as_u16());
        match response.status().as_u16() {
            200..=299 => DeliveryOutcome::Delivered,
            404 | 410 => DeliveryOutcome::Expired,
            400 | 401 | 403 | 413 => DeliveryOutcome::PermanentFailure,
            _ => DeliveryOutcome::TransientFailure,
        }
    }
}

/// Sanitize a user-supplied device label (trim, strip control chars, cap at 120 chars).
pub fn sanitize_label(raw: Option<&str>, fallback_host: &str) -> String {
    let cleaned: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return fallback_host.chars().take(MAX_PUSH_LABEL_LEN).collect();
    }
    trimmed.chars().take(MAX_PUSH_LABEL_LEN).collect()
}

/// Sanitize a session title for inclusion in push payload bodies.
pub fn sanitize_session_title(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Gatehouse session".to_owned();
    }
    trimmed.chars().take(MAX_SESSION_TITLE_CHARS).collect()
}
