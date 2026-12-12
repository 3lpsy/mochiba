use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use mochiba_agent_tools_store::{AgentToolContext, AgentToolTokens as _};
use mochiba_state::{Gatehouse, ServerError};

/// Session-scoped agent-tool bearer extractor; strictly isolated from user/browser auth.
pub struct AgentToolActor(pub AgentToolContext);

impl FromRequestParts<Gatehouse> for AgentToolActor {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Gatehouse,
    ) -> Result<Self, ServerError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(ServerError::Unauthenticated)?;
        server
            .authenticate_agent_tool_token(token, None)
            .await
            .map(Self)
    }
}
