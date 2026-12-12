use gatehouse_wire::{
    EgressPresetSummary, EgressSimulateResult, EgressTrafficDecision, EnsureValid,
    NetworkPolicyDefinition, PromoteTrafficRuleRequest, ServiceProtocol, SessionId,
    SshHostKeyProbeRequest, SshHostKeyProbeResult, TunnelDefinition,
};

use crate::{ApiError, Client, Revision, Versioned};

#[derive(Clone, Debug, serde::Serialize)]
pub struct NetworkPreview {
    pub expected_revision: u64,
    pub host: String,
    pub addresses: Vec<std::net::IpAddr>,
    pub port: u16,
    pub protocol: ServiceProtocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPreviewDecision {
    Allow,
    Deny,
    Prompt,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct NetworkPreviewResult {
    pub allowed: bool,
    #[serde(default)]
    pub decision: Option<NetworkPreviewDecision>,
    pub reason: String,
}

impl NetworkPreviewResult {
    /// Resolves the preview decision, falling back to `allowed` for older server payloads.
    pub fn effective_decision(&self) -> NetworkPreviewDecision {
        self.decision.unwrap_or(if self.allowed {
            NetworkPreviewDecision::Allow
        } else {
            NetworkPreviewDecision::Deny
        })
    }
}

/// Optional server-side filters for the global admin egress traffic SSE stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalTrafficFilter {
    pub after_event_id: Option<String>,
    pub session_id: Option<SessionId>,
    pub machine_id: Option<String>,
    pub host: Option<String>,
    pub decision: Option<EgressTrafficDecision>,
}

impl Client {
    pub async fn network_policies(
        &self,
    ) -> Result<Vec<Versioned<NetworkPolicyDefinition>>, ApiError> {
        self.get("/api/v1/network/policies").await
    }

    pub async fn tunnels(&self) -> Result<Vec<Versioned<TunnelDefinition>>, ApiError> {
        self.get("/api/v1/network/tunnels").await
    }

    pub async fn put_network_policy(
        &self,
        request: &Revision<NetworkPolicyDefinition>,
    ) -> Result<Versioned<NetworkPolicyDefinition>, ApiError> {
        self.put(
            &format!(
                "/api/v1/network/policies/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }

    pub async fn put_tunnel(
        &self,
        request: &Revision<TunnelDefinition>,
    ) -> Result<Versioned<TunnelDefinition>, ApiError> {
        self.put(
            &format!(
                "/api/v1/network/tunnels/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }

    pub async fn preview_network_policy(
        &self,
        id: &str,
        request: &NetworkPreview,
    ) -> Result<NetworkPreviewResult, ApiError> {
        self.post(
            &format!(
                "/api/v1/network/policies/{}/preview",
                crate::request::segment(id)?
            ),
            request,
        )
        .await
    }

    /// Evaluates a dry-run egress request against `/api/v1/network/policies/simulate`.
    pub async fn simulate_network_policy(
        &self,
        payload: &gatehouse_wire::SimulatePolicyRequest,
    ) -> Result<EgressSimulateResult, ApiError> {
        payload
            .request
            .ensure_valid()
            .map_err(|_| ApiError::Invalid)?;
        self.post("/api/v1/network/policies/simulate", payload)
            .await
    }

    /// Promotes an observed traffic row into a persistent rule on `policy_id`.
    pub async fn promote_policy_rule_from_event(
        &self,
        policy_id: &str,
        request: &PromoteTrafficRuleRequest,
    ) -> Result<Versioned<NetworkPolicyDefinition>, ApiError> {
        request.ensure_valid().map_err(|_| ApiError::Invalid)?;
        self.post(
            &format!(
                "/api/v1/network/policies/{}/rules/from-event",
                crate::request::segment(policy_id)?
            ),
            request,
        )
        .await
    }

    /// Applies a session-scoped quick rule from the live egress monitor.
    pub async fn session_quick_rule(
        &self,
        session_id: SessionId,
        request: &PromoteTrafficRuleRequest,
    ) -> Result<(), ApiError> {
        request.ensure_valid().map_err(|_| ApiError::Invalid)?;
        let _: serde_json::Value = self
            .post(
                &format!("/api/v1/sessions/{session_id}/network/quick-rule"),
                request,
            )
            .await?;
        Ok(())
    }

    /// Lists curated service egress presets from `/api/v1/network/presets`.
    pub async fn network_presets(&self) -> Result<Vec<EgressPresetSummary>, ApiError> {
        self.get("/api/v1/network/presets").await
    }

    /// Probes an SSH server for its public host key and SHA-256 fingerprint (TOFU).
    pub async fn probe_ssh_host_key(
        &self,
        request: &SshHostKeyProbeRequest,
    ) -> Result<SshHostKeyProbeResult, ApiError> {
        request.ensure_valid().map_err(|_| ApiError::Invalid)?;
        self.post("/api/v1/network/ssh/probe", request).await
    }
}
