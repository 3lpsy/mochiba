//! Named HTTPS notification targets, bounded user-defined requests, and browser Web Push.
mod dynamic;
pub mod requests;
pub mod ssrf;
mod static_config;
pub mod web_push;

pub use dynamic::{DynamicDeliveryResult, DynamicSendParams, send_dynamic};
pub use gatehouse_wire::is_public_ip;
pub use requests::{
    RenderedRequest, auth_header_name, render, validate, validate_auth_mode,
    validate_custom_header, validate_default_headers, validate_for_auth,
};
pub use ssrf::{NotificationHttpPolicy, build_pinned_client, validate_destination_url};
pub use static_config::{Error, Notifications, redact_url_path};
pub use web_push::{
    DeliveryOutcome, VapidKeyPair, WebPushError, WebPushService, WebPushSubscriptionRecord,
    endpoint_fingerprint, endpoint_hash_hex, sanitize_label, sanitize_session_title, validate_keys,
    validate_vapid_subject,
};
