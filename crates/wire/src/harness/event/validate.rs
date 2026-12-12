use serde_json::Value;

use super::HarnessEvent;
use super::validate_network::ensure_network_prompt_event;
use crate::validation::{MAX_OPAQUE_BYTES, MAX_TEXT_BYTES, ValidationBuilder};
use crate::{
    EnsureValid, HarnessCapabilities, ProviderSessionId, RequestId, TurnId, ValidationErrors,
};

impl EnsureValid for HarnessEvent {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        match self {
            Self::WorkspacePrepared { workspace } => {
                validation.merge(workspace.ensure_valid(), "workspace");
            }
            Self::ModelsAvailable { models } => ensure_models(&mut validation, models),
            Self::ModelChanged { model } => validation.text(model, "model", 256),
            Self::ControlsAvailable {
                model_efforts,
                approval_policies,
            } => ensure_controls(&mut validation, model_efforts, approval_policies),
            Self::Ready {
                provider_session_id,
                capabilities,
            } => ensure_ready(&mut validation, provider_session_id, capabilities),
            Self::PlanProposed { turn_id, text }
            | Self::TextDelta { turn_id, text }
            | Self::ReasoningDelta { turn_id, text } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.bounded_text(text, "text", MAX_TEXT_BYTES);
            }
            Self::ToolStarted {
                turn_id,
                tool_id,
                name,
                summary,
                ..
            } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.text(tool_id, "tool_id", 512);
                validation.text(name, "name", 512);
                if let Some(summary) = summary {
                    validation.text(summary, "summary", 16_384);
                }
            }
            Self::ToolCompleted {
                turn_id,
                tool_id,
                output,
                ..
            } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.text(tool_id, "tool_id", 512);
                if let Some(output) = output {
                    validation.text(output, "output", MAX_TEXT_BYTES);
                }
            }
            Self::ApprovalRequested {
                request_id,
                turn_id,
                summary,
                details,
            } => ensure_approval(&mut validation, *request_id, *turn_id, summary, details),
            Self::UserInputRequested {
                request_id,
                turn_id,
                prompt,
            } => ensure_input(&mut validation, *request_id, *turn_id, prompt),
            Self::NetworkPromptRequested { .. } | Self::NetworkPromptResolved { .. } => {
                ensure_network_prompt_event(&mut validation, self);
            }
            Self::AccountUsageObserved { observation } => {
                validation.merge(observation.ensure_valid(), "observation");
            }
            Self::UsageObserved {
                turn_id,
                observation,
            } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.merge(observation.ensure_valid(), "observation");
            }
            Self::Usage { turn_id, .. } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
            }
            Self::TurnCompleted {
                turn_id, summary, ..
            } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                if let Some(summary) = summary {
                    validation.text(summary, "summary", MAX_TEXT_BYTES);
                }
            }
            Self::Error { code, message, .. } => ensure_error(&mut validation, code, message),
            Self::Opaque {
                provider_type,
                payload,
            } => {
                validation.text(provider_type, "provider_type", 256);
                ensure_json_size(&mut validation, payload, "payload");
            }
            Self::PlanModeChanged { .. }
            | Self::Status { .. }
            | Self::EffortChanged { .. }
            | Self::ApprovalPolicyChanged { .. } => {}
        }
        validation.finish()
    }
}

fn ensure_json_size(validation: &mut ValidationBuilder, value: &Value, field: &str) {
    let is_within_limit =
        serde_json::to_vec(value).is_ok_and(|encoded| encoded.len() <= MAX_OPAQUE_BYTES);
    validation.require(
        is_within_limit,
        field,
        "too_large",
        "encoded JSON exceeds the maximum size",
    );
}

fn ensure_capabilities(validation: &mut ValidationBuilder, capabilities: &HarnessCapabilities) {
    validation.require(
        capabilities.models.len() <= 1_000,
        "capabilities.models",
        "too_many",
        "must contain at most 1000 models",
    );
    for (index, model) in capabilities.models.iter().enumerate() {
        validation.text(model, &format!("capabilities.models[{index}]"), 256);
    }
}

fn ensure_models(validation: &mut ValidationBuilder, models: &[String]) {
    validation.require(
        models.len() <= 1000,
        "models",
        "too_large",
        "must contain at most 1000 models",
    );
    for (index, model) in models.iter().enumerate() {
        validation.text(model, &format!("models[{index}]"), 256);
    }
}

fn ensure_error(validation: &mut ValidationBuilder, code: &str, message: &str) {
    validation.text(code, "code", 128);
    validation.text(message, "message", 16_384);
}

fn ensure_controls(
    validation: &mut ValidationBuilder,
    models: &std::collections::BTreeMap<String, Vec<crate::Effort>>,
    policies: &[crate::ApprovalPolicy],
) {
    validation.require(
        models.len() <= 1000,
        "model_efforts",
        "too_many",
        "at most 1000 models allowed",
    );
    validation.require(
        policies.len() <= 6,
        "approval_policies",
        "too_many",
        "at most 6 policies allowed",
    );
    for (model, efforts) in models {
        validation.text(model, "model_efforts.model", 256);
        validation.require(
            efforts.len() <= 7,
            "model_efforts.values",
            "too_many",
            "at most 7 effort values allowed",
        );
    }
}

fn ensure_ready(
    validation: &mut ValidationBuilder,
    id: &ProviderSessionId,
    capabilities: &HarnessCapabilities,
) {
    validation.merge(id.ensure_valid(), "ready");
    ensure_capabilities(validation, capabilities);
}

fn ensure_approval(
    validation: &mut ValidationBuilder,
    request_id: RequestId,
    turn_id: Option<TurnId>,
    summary: &str,
    details: &Value,
) {
    validation.merge(request_id.ensure_valid(), "request_id");
    if let Some(turn_id) = turn_id {
        validation.merge(turn_id.ensure_valid(), "turn_id");
    }
    validation.text(summary, "summary", 16_384);
    ensure_json_size(validation, details, "details");
}

fn ensure_input(
    validation: &mut ValidationBuilder,
    request: RequestId,
    turn: Option<TurnId>,
    prompt: &str,
) {
    validation.merge(request.ensure_valid(), "request_id");
    if let Some(turn) = turn {
        validation.merge(turn.ensure_valid(), "turn_id");
    }
    validation.text(prompt, "prompt", 16384);
}
