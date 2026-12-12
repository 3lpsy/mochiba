use gatehouse_wire::HarnessEvent;
use orch_claude_wire::ClaudeInput;
use orch_driver::DriverError;
use serde_json::Value;

pub(super) const MAX_SUMMARY_BYTES: usize = 16_384;
pub(super) const MAX_EVENT_TEXT_BYTES: usize = 1_048_576;

pub(crate) struct NormalizeResult {
    pub(crate) events: Vec<HarnessEvent>,
    pub(crate) response: Option<ClaudeInput>,
}

impl NormalizeResult {
    pub fn events(events: Vec<HarnessEvent>) -> Self {
        Self {
            events,
            response: None,
        }
    }

    pub fn response(events: Vec<HarnessEvent>, response: ClaudeInput) -> Self {
        Self {
            events,
            response: Some(response),
        }
    }
}

pub(super) fn opaque(provider_type: impl Into<String>, payload: Value) -> HarnessEvent {
    HarnessEvent::Opaque {
        provider_type: provider_type.into(),
        payload,
    }
}

pub(super) fn render_json(value: &Value, limit: usize) -> Result<String, DriverError> {
    serde_json::to_string(value)
        .map(|text| truncate(text, limit))
        .map_err(|_| {
            DriverError::protocol(
                gatehouse_wire::HarnessKind::Claude,
                "could not normalize provider JSON",
            )
        })
}

pub(super) fn truncate(mut value: String, limit: usize) -> String {
    if value.len() <= limit {
        return value;
    }
    let marker = "…";
    let mut end = limit.saturating_sub(marker.len());
    while !value.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    value.truncate(end);
    value.push_str(marker);
    value
}

pub(super) fn wire_error(error: &orch_claude_wire::ClaudeWireError) -> DriverError {
    DriverError::protocol(
        gatehouse_wire::HarnessKind::Claude,
        format!("could not encode control response: {error}"),
    )
}
