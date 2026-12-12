use gatehouse_wire::{
    AgentSpawnedChildView, AgentToolAuditPage, AgentToolPolicy, CreateCrossSessionGrant,
    CrossSessionAccessGrant, CrossSessionGrantPage, SessionAgentToolOverride,
    SessionAgentToolsView, SessionId,
};
use serde::Deserialize;

use crate::{ApiError, Client, request::after};

#[derive(Deserialize)]
struct RevokedResponse {
    #[allow(dead_code)]
    revoked: bool,
}

impl Client {
    /// Returns the effective agent-tool policy, ceiling, override, and spawn lineage for a session.
    pub async fn session_agent_tools(
        &self,
        session_id: SessionId,
    ) -> Result<SessionAgentToolsView, ApiError> {
        self.get(&format!("/api/v1/sessions/{session_id}/agent-tools"))
            .await
    }

    /// Applies a narrowing-only per-session override to a running session's agent-tool policy.
    pub async fn update_session_agent_tools(
        &self,
        session_id: SessionId,
        patch: &SessionAgentToolOverride,
    ) -> Result<AgentToolPolicy, ApiError> {
        self.patch(&format!("/api/v1/sessions/{session_id}/agent-tools"), patch)
            .await
    }

    /// Lists explicit cross-session access grants issued for `source`.
    pub async fn session_cross_session_grants(
        &self,
        source: SessionId,
    ) -> Result<Vec<CrossSessionAccessGrant>, ApiError> {
        self.get(&format!("/api/v1/sessions/{source}/agent-tools/grants"))
            .await
    }

    /// Grants `source` explicit cross-session access to another session owned by the same user.
    pub async fn grant_cross_session_access(
        &self,
        source: SessionId,
        request: &CreateCrossSessionGrant,
    ) -> Result<CrossSessionAccessGrant, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{source}/agent-tools/grants"),
            request,
        )
        .await
    }

    /// Revokes a cross-session access grant from `source` to `target`.
    pub async fn revoke_cross_session_access(
        &self,
        source: SessionId,
        target: SessionId,
    ) -> Result<(), ApiError> {
        let _: RevokedResponse = self
            .delete(&format!(
                "/api/v1/sessions/{source}/agent-tools/grants/{target}"
            ))
            .await?;
        Ok(())
    }

    /// Lists child sessions and JIT orchestrator leases spawned by `session_id`.
    pub async fn session_agent_tool_children(
        &self,
        session_id: SessionId,
    ) -> Result<Vec<AgentSpawnedChildView>, ApiError> {
        self.get(&format!(
            "/api/v1/sessions/{session_id}/agent-tools/children"
        ))
        .await
    }

    /// Lists newest-first metadata-only agent-tool invocation audit records for `session_id`.
    pub async fn session_agent_tool_audit(
        &self,
        session_id: SessionId,
        cursor: Option<&str>,
    ) -> Result<AgentToolAuditPage, ApiError> {
        self.get(&after(
            &format!("/api/v1/sessions/{session_id}/agent-tools/audit"),
            cursor,
        ))
        .await
    }

    /// Lists active cross-session access grants visible to the authenticated user.
    pub async fn active_agent_tool_grants(
        &self,
        cursor: Option<&str>,
    ) -> Result<CrossSessionGrantPage, ApiError> {
        self.get(&after("/api/v1/agent-tools/grants", cursor)).await
    }
}
