use gatehouse_wire::SessionId;
use mochiba_state::ServerError;
use serde_json::Value;

pub(super) struct ToolCallOutput {
    pub content: Value,
    pub target_session_id: Option<SessionId>,
    pub target_template_id: Option<String>,
    pub target_path: Option<String>,
}

pub(super) struct ToolCallError {
    pub code: &'static str,
    pub message: String,
    pub is_denied: bool,
    pub target_session_id: Option<SessionId>,
    pub target_template_id: Option<String>,
    pub target_path: Option<String>,
}

impl ToolCallError {
    pub(super) fn denied(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_denied: true,
            target_session_id: None,
            target_template_id: None,
            target_path: None,
        }
    }

    pub(super) fn failed(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_denied: false,
            target_session_id: None,
            target_template_id: None,
            target_path: None,
        }
    }

    pub(super) fn with_target(
        mut self,
        session_id: Option<SessionId>,
        path: Option<String>,
    ) -> Self {
        self.target_session_id = session_id;
        self.target_path = path;
        self
    }

    pub(super) fn with_template(mut self, template_id: Option<String>) -> Self {
        self.target_template_id = template_id;
        self
    }

    pub(super) fn from_server(error: ServerError) -> Self {
        match error {
            ServerError::Forbidden | ServerError::Unauthenticated => {
                Self::denied("forbidden", "access denied by policy")
            }
            ServerError::Invalid => Self::failed("invalid_argument", "invalid tool arguments"),
            ServerError::NotFound => Self::failed("not_found", "requested resource was not found"),
            ServerError::Conflict | ServerError::UsernameTaken => {
                Self::failed("conflict", "operation conflicted with current state")
            }
            ServerError::RuntimeUnavailable => {
                Self::failed("runtime_unavailable", "target runtime is unavailable")
            }
            ServerError::Unsupported => {
                Self::failed("unsupported", "operation is unsupported on this runtime")
            }
            ServerError::AssetRefreshFailed => {
                Self::failed("asset_refresh_failed", "remote asset refresh failed")
            }
            ServerError::TooManyRequests | ServerError::RateLimited => {
                Self::failed("rate_limited", "rate limit exceeded")
            }
            ServerError::PayloadTooLarge => {
                Self::failed("payload_too_large", "request payload too large")
            }
            ServerError::Unavailable => {
                Self::failed("unavailable", "service temporarily unavailable")
            }
        }
    }
}
