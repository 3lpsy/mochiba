use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{HarnessCapabilities, ProviderSessionId, RequestId, TurnId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Starting,
    Ready,
    Running,
    WaitingForApproval,
    Stopping,
    Completed,
    Failed,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    WorkspacePrepared {
        workspace: crate::WorkspacePrepared,
    },
    Ready {
        provider_session_id: ProviderSessionId,
        capabilities: HarnessCapabilities,
    },
    ModelsAvailable {
        models: Vec<String>,
    },
    ModelChanged {
        model: String,
    },
    ControlsAvailable {
        model_efforts: std::collections::BTreeMap<String, Vec<crate::Effort>>,
        approval_policies: Vec<crate::ApprovalPolicy>,
    },
    EffortChanged {
        effort: Option<crate::Effort>,
    },
    PlanModeChanged {
        enabled: bool,
    },
    PlanProposed {
        turn_id: TurnId,
        text: String,
    },
    ApprovalPolicyChanged {
        policy: crate::ApprovalPolicy,
    },
    Status {
        status: SessionStatus,
    },
    TextDelta {
        turn_id: TurnId,
        text: String,
    },
    ReasoningDelta {
        turn_id: TurnId,
        text: String,
    },
    ToolStarted {
        turn_id: TurnId,
        tool_id: String,
        name: String,
        summary: Option<String>,
    },
    ToolCompleted {
        turn_id: TurnId,
        tool_id: String,
        is_success: bool,
        output: Option<String>,
    },
    ApprovalRequested {
        request_id: RequestId,
        turn_id: Option<TurnId>,
        summary: String,
        details: Value,
    },
    UserInputRequested {
        request_id: RequestId,
        turn_id: Option<TurnId>,
        prompt: String,
    },
    NetworkPromptRequested {
        request_id: RequestId,
        turn_id: Option<TurnId>,
        host: String,
        port: u16,
        protocol: crate::ServiceProtocol,
        resolved_addresses: Vec<String>,
        policy_id: String,
        policy_revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy_label: Option<String>,
        expires_at_unix_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        method: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_host_alias: Option<String>,
    },
    NetworkPromptResolved {
        request_id: RequestId,
        turn_id: Option<TurnId>,
        host: String,
        port: u16,
        protocol: crate::ServiceProtocol,
        decision: crate::NetworkPromptOutcome,
    },
    AccountUsageObserved {
        observation: crate::AccountUsageObservation,
    },
    UsageObserved {
        turn_id: TurnId,
        observation: crate::UsageObservation,
    },
    Usage {
        turn_id: TurnId,
        input_tokens: u64,
        output_tokens: u64,
    },
    TurnCompleted {
        turn_id: TurnId,
        is_success: bool,
        summary: Option<String>,
    },
    Error {
        code: String,
        message: String,
        is_retryable: bool,
    },
    Opaque {
        provider_type: String,
        payload: Value,
    },
}
