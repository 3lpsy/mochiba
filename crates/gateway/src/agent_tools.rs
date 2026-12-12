use gatehouse_wire::{AgentToolRpcRequest, RequestId, SessionId};
use mochiba_agent_tools::AgentToolExecutor as _;
use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_state::Gatehouse;
use orch_control::{
    AgentToolRpcFrame, RedeemAgentToolTokenRequest, RedeemAgentToolTokenResponse,
    RefreshAgentToolTokenRequest,
};
use tonic::codegen::BoxFuture;
use tonic::{Request, Response, Status};

use super::identity::{current, peer};
use super::transport::status;

pub(super) struct RedeemToken(pub Gatehouse);
impl tonic::server::UnaryService<RedeemAgentToolTokenRequest> for RedeemToken {
    type Response = RedeemAgentToolTokenResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<RedeemAgentToolTokenRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            current(&server, &identity).await.map_err(status)?;
            let grant_id: RequestId = request
                .into_inner()
                .token_grant_id
                .parse()
                .map_err(|_| Status::invalid_argument("invalid grant identifier"))?;
            let machine_id = identity.binding.orchestrator_id.to_string();
            let result = server
                .redeem_session_tool_token(&machine_id, grant_id)
                .await
                .map_err(status)?;
            Ok(Response::new(RedeemAgentToolTokenResponse {
                token_utf8: result.token.into_bytes(),
                expires_at_unix_seconds: result.expires_at_unix_seconds,
            }))
        })
    }
}

pub(super) struct RefreshToken(pub Gatehouse);
impl tonic::server::UnaryService<RefreshAgentToolTokenRequest> for RefreshToken {
    type Response = RedeemAgentToolTokenResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<RefreshAgentToolTokenRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            current(&server, &identity).await.map_err(status)?;
            let session_id: SessionId = request
                .into_inner()
                .session_id
                .parse()
                .map_err(|_| Status::invalid_argument("invalid session identifier"))?;
            let machine_id = identity.binding.orchestrator_id.to_string();
            let result = server
                .refresh_session_tool_token_mtls(&machine_id, session_id)
                .await
                .map_err(status)?;
            Ok(Response::new(RedeemAgentToolTokenResponse {
                token_utf8: result.token.into_bytes(),
                expires_at_unix_seconds: result.expires_at_unix_seconds,
            }))
        })
    }
}

pub(super) struct AgentToolRpc(pub Gatehouse);
impl tonic::server::UnaryService<AgentToolRpcFrame> for AgentToolRpc {
    type Response = AgentToolRpcFrame;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<AgentToolRpcFrame>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            current(&server, &identity).await.map_err(status)?;
            let frame = request.into_inner();
            if frame.payload_json.len() > 256 * 1024 || frame.token_utf8.len() > 256 {
                return Err(Status::invalid_argument("agent tool RPC frame too large"));
            }
            let token = std::str::from_utf8(&frame.token_utf8)
                .map_err(|_| Status::unauthenticated("invalid agent tool token"))?;
            let machine_id = identity.binding.orchestrator_id.to_string();
            let ctx = server
                .authenticate_agent_tool_token(token, Some(&machine_id))
                .await
                .map_err(status)?;
            let rpc_request: AgentToolRpcRequest = serde_json::from_slice(&frame.payload_json)
                .map_err(|_| Status::invalid_argument("invalid agent tool RPC payload"))?;
            let rpc_response = server
                .execute_agent_tool_rpc(&ctx, rpc_request)
                .await
                .map_err(status)?;
            let payload_json = serde_json::to_vec(&rpc_response)
                .map_err(|_| Status::unavailable("could not encode agent tool RPC response"))?;
            Ok(Response::new(AgentToolRpcFrame {
                token_utf8: Vec::new(),
                payload_json,
            }))
        })
    }
}
