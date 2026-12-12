use super::OpenCodeSession;
use crate::error;
use orch_driver::DriverError;
use std::sync::atomic::Ordering;

impl OpenCodeSession {
    pub(super) async fn select_plan(&self, enabled: bool) -> Result<(), DriverError> {
        let mut events = self.model_events.lock().await;
        let mut mapping = self.mapping.lock().await;
        if !self.is_plan_supported || mapping.current_turn().is_some() || events.len() >= 128 {
            return Err(error::protocol(
                "plan mode requires an idle session with a primary plan agent",
            ));
        }
        mapping.is_plan = enabled;
        events.push_back(gatehouse_wire::HarnessEvent::PlanModeChanged { enabled });
        self.model_changed.notify_one();
        Ok(())
    }

    pub(super) async fn select_model(&self, model: String) -> Result<(), DriverError> {
        if self.effort.lock().await.is_some_and(|effort| {
            !self
                .efforts
                .get(&model)
                .is_some_and(|values| values.contains(&effort))
        }) {
            return Err(error::protocol(
                "Reset effort to Agent default before choosing this model",
            ));
        }
        let mut events = self.model_events.lock().await;
        if events.len() >= 128 {
            return Err(error::protocol("model event queue is full"));
        }
        if self
            .registered_models
            .as_ref()
            .is_some_and(|models| !models.contains(&model))
        {
            let message = "Model is not configured for this session. Start a new session to use a custom model.";
            events.push_back(gatehouse_wire::HarnessEvent::Error {
                code: "model_rejected".into(),
                message: message.into(),
                is_retryable: false,
            });
            self.model_changed.notify_one();
            return Err(error::protocol(message));
        }
        *self.model.lock().await =
            Some(orch_opencode_wire::ModelRef::parse(&model).map_err(error::wire)?);
        self.is_model_requested.store(false, Ordering::SeqCst);
        events.push_back(gatehouse_wire::HarnessEvent::ModelChanged { model });
        self.model_changed.notify_one();
        Ok(())
    }
    pub(super) async fn select_effort(
        &self,
        effort: Option<gatehouse_wire::Effort>,
    ) -> Result<(), DriverError> {
        let model = self
            .model
            .lock()
            .await
            .as_ref()
            .map(|model| format!("{}/{}", model.provider_id, model.model_id));
        if effort.is_some_and(|effort| {
            !model
                .as_ref()
                .and_then(|model| self.efforts.get(model))
                .is_some_and(|values| values.contains(&effort))
        }) {
            return Err(error::protocol("This model does not advertise that effort"));
        }
        *self.effort.lock().await = effort;
        self.model_events
            .lock()
            .await
            .push_back(gatehouse_wire::HarnessEvent::EffortChanged { effort });
        self.model_changed.notify_one();
        Ok(())
    }
    pub(super) async fn select_policy(
        &self,
        policy: gatehouse_wire::ApprovalPolicy,
    ) -> Result<(), DriverError> {
        if !self.allowed_policies.contains(&policy) {
            return Err(error::protocol(
                "This session was not granted that permission mode",
            ));
        }
        self.http
            .set_permissions(&self.directory, self.provider_id.as_str(), policy)
            .await?;
        self.model_events
            .lock()
            .await
            .push_back(gatehouse_wire::HarnessEvent::ApprovalPolicyChanged { policy });
        self.model_changed.notify_one();
        Ok(())
    }
}
