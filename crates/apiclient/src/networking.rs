use gatehouse_wire::{
    EgressPresetSummary, EgressSimulateResult, EnsureValid, PromoteTrafficRuleRequest, SessionId,
    SimulatePolicyRequest,
};
use serde::de::DeserializeOwned;

use crate::{ApiClient, ApiClientError, Method, Transport};

fn validate_segment(value: &str) -> Result<&str, ApiClientError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        || matches!(value, "." | "..")
    {
        return Err(ApiClientError::Request("invalid API path segment"));
    }
    Ok(value)
}

impl<T: Transport> ApiClient<T> {
    /// Simulates an egress policy request against `/api/v1/network/policies/simulate`.
    pub async fn simulate_network_policy(
        &self,
        payload: &SimulatePolicyRequest,
        csrf_token: Option<&str>,
    ) -> Result<EgressSimulateResult, ApiClientError> {
        payload
            .request
            .ensure_valid()
            .map_err(|_| ApiClientError::Request("invalid egress simulation request"))?;
        self.mutate_json(
            Method::Post,
            "/api/v1/network/policies/simulate",
            payload,
            csrf_token,
        )
        .await
    }

    /// Promotes an observed traffic event into a persistent network policy rule.
    pub async fn promote_policy_rule_from_event<R: DeserializeOwned>(
        &self,
        policy_id: &str,
        request: &PromoteTrafficRuleRequest,
        csrf_token: Option<&str>,
    ) -> Result<R, ApiClientError> {
        let id = validate_segment(policy_id)?;
        request
            .ensure_valid()
            .map_err(|_| ApiClientError::Request("invalid promoted egress rule"))?;
        self.mutate_json(
            Method::Post,
            &format!("/api/v1/network/policies/{id}/rules/from-event"),
            request,
            csrf_token,
        )
        .await
    }

    /// Applies an ephemeral one-click egress rule to an active session.
    pub async fn session_quick_rule(
        &self,
        session_id: SessionId,
        request: &PromoteTrafficRuleRequest,
        csrf_token: Option<&str>,
    ) -> Result<(), ApiClientError> {
        request
            .ensure_valid()
            .map_err(|_| ApiClientError::Request("invalid session quick rule"))?;
        let _: serde_json::Value = self
            .mutate_json(
                Method::Post,
                &format!("/api/v1/sessions/{session_id}/network/quick-rule"),
                request,
                csrf_token,
            )
            .await?;
        Ok(())
    }

    /// Fetches curated egress policy presets from `/api/v1/network/presets`.
    pub async fn network_presets(&self) -> Result<Vec<EgressPresetSummary>, ApiClientError> {
        self.get_json("/api/v1/network/presets").await
    }
}
