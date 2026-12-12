use gatehouse_wire::{HarnessCapabilities, HarnessEvent, ProviderSessionId};
use orch_claude_wire::ClaudeOutput;
use orch_driver::DriverError;

use super::common::{NormalizeResult, opaque};
use super::{control, message, result, subscription, system};
use crate::session::state::SessionState;
use crate::version::ensure_supported_text;

pub(crate) fn normalize_output(
    state: &mut SessionState,
    output: &ClaudeOutput,
) -> Result<NormalizeResult, DriverError> {
    match output {
        ClaudeOutput::Init(init) => normalize_init(state, init),
        ClaudeOutput::Assistant(message) => {
            state.ensure_provider_session(message.session_id())?;
            message::normalize_assistant(state, message)
        }
        ClaudeOutput::User(message) => {
            state.ensure_provider_session(message.session_id())?;
            message::normalize_user(state, message)
        }
        ClaudeOutput::StreamEvent(event) => {
            state.ensure_provider_session(event.session_id())?;
            Ok(message::normalize_stream(state, event))
        }
        ClaudeOutput::Result(result) => {
            state.ensure_provider_session(result.session_id())?;
            Ok(result::normalize(state, result))
        }
        ClaudeOutput::ControlRequest(request) => control::normalize(state, request),
        ClaudeOutput::System(event) => Ok(system::normalize(event)),
        ClaudeOutput::Unknown(event) if event.provider_type() == "rate_limit_event" => {
            subscription::normalize(state, event.raw())
        }
        ClaudeOutput::Unknown(event) => Ok(NormalizeResult::events(vec![opaque(
            event.provider_type(),
            event.raw().clone(),
        )])),
    }
}

fn normalize_init(
    state: &mut SessionState,
    init: &orch_claude_wire::ClaudeInit,
) -> Result<NormalizeResult, DriverError> {
    ensure_supported_text(init.claude_code_version())?;
    let provider_session_id = ProviderSessionId::parse(init.session_id().to_owned())?;
    if !state.initialize(provider_session_id.clone(), init.capabilities())? {
        return Ok(NormalizeResult::events(Vec::new()));
    }
    let models = if init.model() == "unknown" {
        Vec::new()
    } else {
        vec![init.model().to_owned()]
    };
    let mut events = vec![HarnessEvent::Ready {
        provider_session_id,
        capabilities: HarnessCapabilities {
            planning_method: Some(gatehouse_wire::PlanningMethod::PermissionMode),
            is_resume_supported: true,
            is_steering_supported: true,
            is_resize_supported: false,
            models,
        },
    }];
    if state.is_plan {
        events.push(HarnessEvent::PlanModeChanged { enabled: true });
    }
    Ok(NormalizeResult::events(events))
}
