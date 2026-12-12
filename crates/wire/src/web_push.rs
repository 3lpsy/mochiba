//! Wire contracts and bounds for browser Web Push notifications.

use crate::{RequestId, SessionId};
use serde::{Deserialize, Serialize};

pub const MAX_PUSH_SUBSCRIPTIONS_PER_USER: usize = 16;
pub const MAX_PUSH_ENDPOINT_LEN: usize = 2048;
pub const MAX_PUSH_LABEL_LEN: usize = 120;
pub const PUSH_P256DH_BYTES: usize = 65;
pub const PUSH_AUTH_BYTES: usize = 16;
pub const MAX_PUSH_PAYLOAD_BYTES: usize = 3072;

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebPushEventKind {
    ApprovalRequested,
    NetworkPrompt,
    InputRequested,
    TurnCompleted,
    TurnFailed,
    SessionFailed,
    Test,
}

impl WebPushEventKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ApprovalRequested => "Approval needed",
            Self::NetworkPrompt => "Network prompt",
            Self::InputRequested => "Input requested",
            Self::TurnCompleted => "Turn finished",
            Self::TurnFailed => "Turn failed",
            Self::SessionFailed => "Session failed",
            Self::Test => "Test notification",
        }
    }
}

/// Strictly minimal metadata encrypted into a Web Push message body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushPayload {
    pub title: String,
    pub body: String,
    pub event_type: WebPushEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushConfigResponse {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vapid_public_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWebPushSubscriptionRequest {
    pub endpoint: String,
    pub keys: WebPushSubscriptionKeys,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushSubscriptionSummary {
    pub id: RequestId,
    pub endpoint_host: String,
    pub endpoint_fingerprint: String,
    pub label: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushSubscriptionListResponse {
    pub subscriptions: Vec<WebPushSubscriptionSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushTestResponse {
    pub sent: usize,
    pub failed: usize,
    pub pruned: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_kind_labels_and_serde_round_trip() {
        let cases = [
            (
                WebPushEventKind::ApprovalRequested,
                "approval_requested",
                "Approval needed",
            ),
            (
                WebPushEventKind::NetworkPrompt,
                "network_prompt",
                "Network prompt",
            ),
            (
                WebPushEventKind::InputRequested,
                "input_requested",
                "Input requested",
            ),
            (
                WebPushEventKind::TurnCompleted,
                "turn_completed",
                "Turn finished",
            ),
            (WebPushEventKind::TurnFailed, "turn_failed", "Turn failed"),
            (
                WebPushEventKind::SessionFailed,
                "session_failed",
                "Session failed",
            ),
            (WebPushEventKind::Test, "test", "Test notification"),
        ];
        for (kind, wire, label) in cases {
            assert_eq!(kind.label(), label);
            let encoded = serde_json::to_string(&kind).unwrap();
            assert_eq!(encoded, format!("\"{wire}\""));
            let decoded: WebPushEventKind = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, kind);
        }
    }

    #[test]
    fn dtos_deny_unknown_fields() {
        let raw =
            r#"{"endpoint":"https://push.example/x","keys":{"p256dh":"a","auth":"b"},"extra":1}"#;
        assert!(serde_json::from_str::<CreateWebPushSubscriptionRequest>(raw).is_err());
        let raw_cfg = r#"{"enabled":true,"vapid_public_key":"abc","unknown":true}"#;
        assert!(serde_json::from_str::<WebPushConfigResponse>(raw_cfg).is_err());
    }
}
