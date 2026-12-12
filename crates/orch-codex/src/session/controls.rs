use std::collections::BTreeMap;

use gatehouse_wire::{ApprovalPolicy, Effort, HarnessEvent, HarnessOptions};
use orch_codex_wire::{ModelListResponse, SandboxPolicy};

pub(crate) struct ControlState {
    pub plan_mode: Option<bool>,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub is_effort_applied: bool,
    pub policy: ApprovalPolicy,
    pub model_efforts: BTreeMap<String, Vec<Effort>>,
    defaults: BTreeMap<String, Effort>,
    pub policies: Vec<ApprovalPolicy>,
    writable_roots: Vec<String>,
}

impl ControlState {
    pub(crate) fn new(catalog: &ModelListResponse, options: &HarnessOptions, cwd: &str) -> Self {
        let mut model_efforts = BTreeMap::new();
        let mut defaults = BTreeMap::new();
        // A gateway's model names do not establish Codex model capabilities.
        if options.provider_endpoint.is_none() {
            for model in &catalog.data {
                let efforts: Vec<_> = model
                    .supported_reasoning_efforts
                    .iter()
                    .filter_map(|item| parse_effort(&item.reasoning_effort))
                    .collect();
                if let Some(default) = model
                    .default_reasoning_effort
                    .as_deref()
                    .and_then(parse_effort)
                    && efforts.contains(&default)
                {
                    defaults.insert(model.model.clone(), default);
                    model_efforts.insert(model.model.clone(), efforts);
                }
            }
        }
        let model = options.model.clone().or_else(|| {
            catalog
                .data
                .iter()
                .find(|model| model.is_default)
                .map(|model| model.model.clone())
        });
        let policies = [
            ApprovalPolicy::Untrusted,
            ApprovalPolicy::OnRequest,
            ApprovalPolicy::OnFailure,
            ApprovalPolicy::Never,
            ApprovalPolicy::FullAccess,
        ]
        .into_iter()
        .filter(|policy| {
            *policy == options.approval_policy || options.allowed_approval_policies.contains(policy)
        })
        .collect();
        let mut writable_roots = vec![cwd.to_owned()];
        writable_roots.extend(options.additional_directories.clone());
        Self {
            plan_mode: options.is_plan_requested.then_some(true),
            model,
            effort: None,
            is_effort_applied: false,
            policy: options.approval_policy,
            model_efforts,
            defaults,
            policies,
            writable_roots,
        }
    }

    pub(super) fn available(&self) -> HarnessEvent {
        HarnessEvent::ControlsAvailable {
            model_efforts: self.model_efforts.clone(),
            approval_policies: self.policies.clone(),
        }
    }

    pub(super) fn is_model_switch_supported(&self, model: &str) -> bool {
        !self.is_effort_applied || self.defaults.contains_key(model)
    }

    pub(super) fn is_effort_supported(&self, effort: Option<Effort>) -> bool {
        self.model
            .as_ref()
            .and_then(|model| self.model_efforts.get(model))
            .is_some_and(|efforts| effort.is_none_or(|effort| efforts.contains(&effort)))
    }

    pub(super) fn effective_effort(&self) -> Option<Effort> {
        self.effort.or_else(|| {
            if self.is_effort_applied {
                self.model
                    .as_ref()
                    .and_then(|model| self.defaults.get(model))
                    .copied()
            } else {
                None
            }
        })
    }

    pub(super) fn sandbox(&self) -> SandboxPolicy {
        if self.plan_mode == Some(true) {
            SandboxPolicy::ReadOnly
        } else if self.policy == ApprovalPolicy::FullAccess {
            SandboxPolicy::DangerFullAccess
        } else {
            SandboxPolicy::WorkspaceWrite {
                writable_roots: self.writable_roots.clone(),
                network_access: false,
            }
        }
    }
}

fn parse_effort(value: &str) -> Option<Effort> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).ok()
}

impl super::CodexSession {
    pub(super) async fn select_plan(&self, enabled: bool) -> Result<(), orch_driver::DriverError> {
        let mut events = self.events.lock().await;
        let mut state = self.state.lock().await;
        if state.is_turn_active() || state.controls.model.is_none() || events.len() >= 127 {
            return Err(orch_driver::DriverError::context(
                "plan",
                "choose a model and wait for the active turn to finish",
            ));
        }
        state.controls.plan_mode = Some(enabled);
        events.push_back(HarnessEvent::PlanModeChanged { enabled });
        self.events_changed.notify_one();
        Ok(())
    }

    pub(super) async fn select_effort(
        &self,
        effort: Option<Effort>,
    ) -> Result<(), orch_driver::DriverError> {
        let mut events = self.events.lock().await;
        let mut state = self.state.lock().await;
        if events.len() >= 127 || !state.controls.is_effort_supported(effort) {
            return Err(orch_driver::DriverError::context(
                "effort",
                "effort is unavailable for this model",
            ));
        }
        state.controls.effort = effort;
        events.push_back(HarnessEvent::EffortChanged { effort });
        self.events_changed.notify_one();
        Ok(())
    }

    pub(super) async fn select_policy(
        &self,
        policy: ApprovalPolicy,
    ) -> Result<(), orch_driver::DriverError> {
        let mut events = self.events.lock().await;
        let mut state = self.state.lock().await;
        if events.len() >= 127 || !state.controls.policies.contains(&policy) {
            return Err(orch_driver::DriverError::context(
                "approval_policy",
                "policy was not granted to this session",
            ));
        }
        state.controls.policy = policy;
        events.push_back(HarnessEvent::ApprovalPolicyChanged { policy });
        self.events_changed.notify_one();
        Ok(())
    }
}
