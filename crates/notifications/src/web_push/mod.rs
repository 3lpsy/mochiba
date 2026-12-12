//! Self-hosted RFC 8292 VAPID + RFC 8291 `aes128gcm` Web Push engine.

mod crypto;
mod endpoint;
mod keys;
mod service;

pub use crypto::{
    ValidatedPushKeys, encrypt_aes128gcm, encrypt_with_inputs, endpoint_fingerprint,
    endpoint_hash_hex, validate_keys,
};
pub use endpoint::{
    ensure_all_public_addrs, is_public, resolve_and_pin_client, resolve_public_addrs,
    validate_endpoint_url,
};
pub use keys::{VapidKeyPair, validate_vapid_subject};
pub use service::{
    DeliveryOutcome, WebPushError, WebPushService, WebPushSubscriptionRecord, sanitize_label,
    sanitize_session_title,
};

#[cfg(test)]
mod tests;
