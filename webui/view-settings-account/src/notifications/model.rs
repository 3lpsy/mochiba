use std::collections::BTreeMap;

use gatehouse_webui_api::CredentialRecord;
use gatehouse_wire::{CredentialPurpose, NotificationAuthMode, NotificationDestinationKind};

pub(super) fn kind_label(kind: NotificationDestinationKind) -> &'static str {
    match kind {
        NotificationDestinationKind::Ntfy => "ntfy",
        NotificationDestinationKind::Webhook => "Webhook",
    }
}

pub(super) fn is_notification_credential(record: &CredentialRecord) -> bool {
    let meta = &record.metadata;
    meta.is_active
        && meta.git.is_none()
        && meta.ai.is_none()
        && meta
            .allowed_deliveries
            .iter()
            .any(|d| d.purpose == CredentialPurpose::Notification)
}

pub(super) fn parse_headers(value: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for line in value.lines().filter(|s| !s.trim().is_empty()) {
        let Some((name, val)) = line.split_once(':') else {
            return Err("Enter one X-Header: value per line.".into());
        };
        let key = name.trim();
        let val = val.trim();
        if !key.to_ascii_lowercase().starts_with("x-") || val.is_empty() {
            return Err("Custom headers must start with X- and have a value.".into());
        }
        map.insert(key.to_owned(), val.to_owned());
    }
    Ok(map)
}

pub(super) fn build_auth_mode(kind: &str, header: &str) -> Result<NotificationAuthMode, String> {
    let trimmed = header.trim();
    match kind {
        "bearer" => Ok(NotificationAuthMode::Bearer),
        "custom_header" => {
            if !trimmed.to_ascii_lowercase().starts_with("x-") {
                return Err("Custom auth header must start with X-.".into());
            }
            Ok(NotificationAuthMode::CustomHeader {
                header: trimmed.to_owned(),
            })
        }
        "hmac_sha256" => {
            if !trimmed.to_ascii_lowercase().starts_with("x-") {
                return Err("HMAC signature header must start with X-.".into());
            }
            Ok(NotificationAuthMode::HmacSha256 {
                header: trimmed.to_owned(),
            })
        }
        _ => Ok(NotificationAuthMode::None),
    }
}

pub(super) fn validate_destination_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(
            "Destination ID must use 1 to 128 letters, digits, hyphens, or underscores.".into(),
        );
    }
    Ok(trimmed.to_owned())
}
