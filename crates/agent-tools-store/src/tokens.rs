use std::future::Future;

use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, AgentToolPolicy, AgentToolTokenRefreshResponse, AgentToolsLaunchGrant, ProfileId,
    RequestId, SessionAgentToolOverride, SessionId,
};
use mochiba_accounts::User;
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError, SessionRecord,
    service::{change, now},
};
use serde::{Deserialize, Serialize};

use crate::policy::AgentToolPolicyService as _;
use crate::sweep::sweep_tokens;
use crate::tokens_auth::{authenticate_token, check_rate_limit, ensure_session_and_ancestors_live};
use crate::tokens_ops::{redeem_tool_token, refresh_tool_token_bearer, refresh_tool_token_mtls};
use crate::tokens_revoke::{revoke_machine_tokens, revoke_session_and_descendants};

pub(crate) const REDEEM_GRANT_KIND: &str = "agent_tool_grants_redeem";
pub(crate) const TOKEN_KIND: &str = "agent_tool_tokens";
pub(crate) const SESSION_TOKENS_KIND: &str = "agent_tool_session_tokens";
pub(crate) const GRANT_REDEEM_TTL_SECONDS: u64 = 300;
pub(crate) const REFRESH_OVERLAP_GRACE_SECONDS: u64 = 30;

#[derive(Debug, Clone)]
pub struct AgentToolContext {
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub owner_principal: Principal,
    pub auth_epoch: u64,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub effective_policy: AgentToolPolicy,
    pub token_hash: String,
    pub token_expires_at: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RedeemGrantRecord {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub auth_epoch: u64,
    pub expires_at: u64,
    pub redeemed: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct StoredAgentToolToken {
    pub hash: String,
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub auth_epoch: u64,
    pub expires_at: u64,
    pub revoked: bool,
}

pub trait AgentToolTokens {
    fn prepare_session_tool_grant(
        &self,
        session: &SessionRecord,
        profile: &Profile,
        initial_override: Option<&SessionAgentToolOverride>,
    ) -> impl Future<Output = Result<Option<(AgentToolsLaunchGrant, Change)>, ServerError>> + Send;

    fn redeem_session_tool_token(
        &self,
        machine_id: &str,
        grant_id: RequestId,
    ) -> impl Future<Output = Result<AgentToolTokenRefreshResponse, ServerError>> + Send;

    fn refresh_session_tool_token_mtls(
        &self,
        machine_id: &str,
        session_id: SessionId,
    ) -> impl Future<Output = Result<AgentToolTokenRefreshResponse, ServerError>> + Send;

    fn refresh_session_tool_token_bearer(
        &self,
        current: &AgentToolContext,
    ) -> impl Future<Output = Result<AgentToolTokenRefreshResponse, ServerError>> + Send;

    fn authenticate_agent_tool_token(
        &self,
        secret: &str,
        expected_machine_id: Option<&str>,
    ) -> impl Future<Output = Result<AgentToolContext, ServerError>> + Send;

    fn ensure_agent_tool_session_live(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn revoke_session_tool_tokens(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn revoke_machine_tool_tokens(
        &self,
        machine_id: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn check_agent_tool_rate_limit(
        &self,
        session_id: SessionId,
        max_per_minute: u16,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn sweep_expired_agent_tool_tokens(
        &self,
    ) -> impl Future<Output = Result<usize, ServerError>> + Send;
}

impl AgentToolTokens for Gatehouse {
    async fn prepare_session_tool_grant(
        &self,
        session: &SessionRecord,
        profile: &Profile,
        initial_override: Option<&SessionAgentToolOverride>,
    ) -> Result<Option<(AgentToolsLaunchGrant, Change)>, ServerError> {
        let stored_override = if initial_override.is_some() {
            None
        } else {
            self.session_agent_tool_override(session.id).await?
        };
        let effective = match initial_override.or(stored_override.as_ref()) {
            Some(patch) => profile.agent_tools.intersect(patch),
            None => profile.agent_tools.clone(),
        };
        if !effective.enabled {
            return Ok(None);
        }
        let (_, user): (_, User) = self
            .document("users", &session.owner_id.to_string())
            .await?;
        if !user.enabled {
            return Err(ServerError::Forbidden);
        }
        let grant_id = RequestId::new();
        let expires_at = now().saturating_add(GRANT_REDEEM_TTL_SECONDS);
        let record = RedeemGrantRecord {
            session_id: session.id,
            owner_id: session.owner_id,
            profile_id: profile.id,
            machine_id: session.machine_id.clone(),
            auth_epoch: user.auth_epoch,
            expires_at,
            redeemed: false,
        };
        let grant = AgentToolsLaunchGrant {
            enabled: true,
            allowed_tools: effective.allowed_tools,
            token_grant_id: grant_id,
            expires_at_unix_seconds: expires_at,
        };
        let doc_change = change(REDEEM_GRANT_KIND, &grant_id.to_string(), None, &record)?;
        Ok(Some((grant, doc_change)))
    }

    async fn redeem_session_tool_token(
        &self,
        machine_id: &str,
        grant_id: RequestId,
    ) -> Result<AgentToolTokenRefreshResponse, ServerError> {
        redeem_tool_token(self, machine_id, grant_id).await
    }

    async fn refresh_session_tool_token_mtls(
        &self,
        machine_id: &str,
        session_id: SessionId,
    ) -> Result<AgentToolTokenRefreshResponse, ServerError> {
        refresh_tool_token_mtls(self, machine_id, session_id).await
    }

    async fn refresh_session_tool_token_bearer(
        &self,
        current: &AgentToolContext,
    ) -> Result<AgentToolTokenRefreshResponse, ServerError> {
        refresh_tool_token_bearer(self, current).await
    }

    async fn authenticate_agent_tool_token(
        &self,
        secret: &str,
        expected_machine_id: Option<&str>,
    ) -> Result<AgentToolContext, ServerError> {
        authenticate_token(self, secret, expected_machine_id).await
    }

    async fn ensure_agent_tool_session_live(
        &self,
        session_id: SessionId,
    ) -> Result<(), ServerError> {
        ensure_session_and_ancestors_live(self, session_id).await
    }

    async fn revoke_session_tool_tokens(&self, session_id: SessionId) -> Result<(), ServerError> {
        revoke_session_and_descendants(self, session_id).await
    }

    async fn revoke_machine_tool_tokens(&self, machine_id: &str) -> Result<(), ServerError> {
        revoke_machine_tokens(self, machine_id).await
    }

    async fn check_agent_tool_rate_limit(
        &self,
        session_id: SessionId,
        max_per_minute: u16,
    ) -> Result<(), ServerError> {
        check_rate_limit(self, session_id, max_per_minute).await
    }

    async fn sweep_expired_agent_tool_tokens(&self) -> Result<usize, ServerError> {
        sweep_tokens(self).await
    }
}
