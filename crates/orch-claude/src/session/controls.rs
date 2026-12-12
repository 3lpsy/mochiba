use super::api::{ClaudeSession, protocol_error};
use gatehouse_wire::{ApprovalPolicy, Effort, HarnessCommand, HarnessEvent, RequestId};
use orch_claude_wire::{ClaudeInput, ClaudeOutput};
use orch_driver::DriverError;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Controls {
    pub model: Option<String>,
    pub efforts: BTreeMap<String, Vec<Effort>>,
    pub auto_models: BTreeSet<String>,
    pub allowed_policies: BTreeSet<ApprovalPolicy>,
    is_plan: bool,
    effort: Option<Effort>,
    policy: Option<ApprovalPolicy>,
    pending: BTreeMap<String, HarnessCommand>,
}

impl Controls {
    pub fn is_plan_pending(&self) -> bool {
        self.pending
            .values()
            .any(|command| matches!(command, HarnessCommand::SetPlanMode { .. }))
    }

    pub fn capabilities(&self) -> HarnessEvent {
        let mut policies = vec![
            ApprovalPolicy::OnRequest,
            ApprovalPolicy::OnFailure,
            ApprovalPolicy::Untrusted,
            ApprovalPolicy::Never,
            ApprovalPolicy::FullAccess,
        ];
        if self
            .model
            .as_ref()
            .is_some_and(|model| self.auto_models.contains(model))
        {
            policies.push(ApprovalPolicy::Auto);
        }
        policies.retain(|policy| self.allowed_policies.contains(policy));
        HarnessEvent::ControlsAvailable {
            model_efforts: self.efforts.clone(),
            approval_policies: policies,
        }
    }

    pub fn is_model_allowed(&self, model: &str) -> bool {
        (self.policy != Some(ApprovalPolicy::Auto) || self.auto_models.contains(model))
            && self.effort.is_none_or(|effort| {
                self.efforts
                    .get(model)
                    .is_some_and(|values| values.contains(&effort))
            })
    }
}

impl ClaudeSession {
    pub(crate) async fn configure_controls(&self, options: &gatehouse_wire::HarnessOptions) {
        let mut controls = self.controls.lock().await;
        controls.model.clone_from(&options.model);
        controls.policy = Some(options.approval_policy);
        controls.is_plan = options.is_plan_requested;
        self.state.lock().await.is_plan = options.is_plan_requested;
        controls
            .allowed_policies
            .clone_from(&options.allowed_approval_policies);
        controls.allowed_policies.insert(options.approval_policy);
    }

    pub(super) async fn set_controls(&self, command: HarnessCommand) -> Result<(), DriverError> {
        let mut controls = self.controls.lock().await;
        if !controls.pending.is_empty() {
            return Err(DriverError::context(
                "controls",
                "another settings change is pending",
            ));
        }
        let request = RequestId::new().to_string();
        let input = match command {
            HarnessCommand::SelectEffort { effort } => {
                if effort.is_some_and(|value| {
                    !controls
                        .model
                        .as_ref()
                        .and_then(|model| controls.efforts.get(model))
                        .is_some_and(|values| values.contains(&value))
                }) {
                    return Err(DriverError::context(
                        "effort",
                        "this model does not advertise that effort",
                    ));
                }
                ClaudeInput::set_effort(&request, effort)
            }
            HarnessCommand::SetPlanMode { enabled } => {
                if self.state.lock().await.current_turn().is_some() {
                    return Err(DriverError::context(
                        "plan",
                        "wait for the active turn to finish",
                    ));
                }
                let policy = controls.policy.ok_or_else(|| {
                    DriverError::context("plan", "session permissions are unavailable")
                })?;
                let mode = if enabled {
                    crate::launch::plan_permission_mode(policy)?
                } else {
                    crate::launch::permission_mode(policy)
                };
                ClaudeInput::set_permission_mode(&request, mode)
            }
            HarnessCommand::SetApprovalPolicy { policy } => {
                if controls.is_plan {
                    return Err(DriverError::context(
                        "policy",
                        "leave plan mode before changing permissions",
                    ));
                }
                if !controls.allowed_policies.contains(&policy) {
                    return Err(DriverError::context(
                        "policy",
                        "This session was not granted that permission mode",
                    ));
                }
                if policy == ApprovalPolicy::Auto
                    && !controls
                        .model
                        .as_ref()
                        .is_some_and(|model| controls.auto_models.contains(model))
                {
                    return Err(DriverError::context(
                        "policy",
                        "this model does not support Auto",
                    ));
                }
                ClaudeInput::set_permission_mode(&request, crate::launch::permission_mode(policy))
            }
            _ => {
                return Err(DriverError::context(
                    "controls",
                    "unsupported settings command",
                ));
            }
        }
        .map_err(|error| protocol_error(&error))?;
        controls.pending.insert(request.clone(), command);
        if let Err(error) = self.write(input).await {
            controls.pending.remove(&request);
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn controls_response(&self, output: &ClaudeOutput) -> Option<HarnessEvent> {
        let ClaudeOutput::Unknown(event) = output else {
            return None;
        };
        if event.provider_type() != "control_response" {
            return None;
        }
        let response = &event.raw()["response"];
        let id = response["request_id"].as_str()?;
        let mut controls = self.controls.lock().await;
        let command = controls.pending.remove(id)?;
        if response["subtype"] != "success" {
            return Some(HarnessEvent::Error {
                code: "controls_rejected".into(),
                message: "The agent rejected the settings change. Previous settings remain active."
                    .into(),
                is_retryable: false,
            });
        }
        match command {
            HarnessCommand::SelectEffort { effort } => {
                controls.effort = effort;
                Some(HarnessEvent::EffortChanged { effort })
            }
            HarnessCommand::SetPlanMode { enabled } => {
                controls.is_plan = enabled;
                self.state.lock().await.is_plan = enabled;
                Some(HarnessEvent::PlanModeChanged { enabled })
            }
            HarnessCommand::SetApprovalPolicy { policy } => {
                controls.policy = Some(policy);
                Some(HarnessEvent::ApprovalPolicyChanged { policy })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "controls/tests.rs"]
mod tests;
