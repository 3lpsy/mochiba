use std::time::Duration;

use gatehouse_wire::{AgentToolRpcRequest, AgentToolRpcResponse, RequestId, SessionId};
use orch_runtime::SecretString;
use tonic::Request;
use tonic_prost::ProstCodec;

use super::client::{client, status_error};
use super::{GrpcConnector, messages};
use crate::ControlError;

const AGENT_TOOL_RPC_TIMEOUT: Duration = Duration::from_secs(315);

impl GrpcConnector {
    pub async fn redeem_agent_tool_token(
        &self,
        grant_id: RequestId,
    ) -> Result<(SecretString, u64), ControlError> {
        let channel = self
            .tls
            .endpoint()?
            .timeout(Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut grpc = client(channel);
        grpc.ready().await.map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::RedeemAgentToolTokenResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                grpc.unary(
                    Request::new(messages::RedeemAgentToolTokenRequest {
                        token_grant_id: grant_id.to_string(),
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/RedeemAgentToolToken"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        decode_token_response(response.into_inner())
    }

    pub async fn refresh_agent_tool_token(
        &self,
        session_id: SessionId,
    ) -> Result<(SecretString, u64), ControlError> {
        let channel = self
            .tls
            .endpoint()?
            .timeout(Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut grpc = client(channel);
        grpc.ready().await.map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::RedeemAgentToolTokenResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                grpc.unary(
                    Request::new(messages::RefreshAgentToolTokenRequest {
                        session_id: session_id.to_string(),
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAgentToolToken"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        decode_token_response(response.into_inner())
    }

    pub async fn agent_tool_rpc(
        &self,
        token: &SecretString,
        request: &AgentToolRpcRequest,
    ) -> Result<AgentToolRpcResponse, ControlError> {
        let payload_json = serde_json::to_vec(request).map_err(|_| ControlError::Invalid)?;
        if payload_json.len() > 256 * 1024 {
            return Err(ControlError::Invalid);
        }
        let channel = self
            .tls
            .endpoint()?
            .timeout(AGENT_TOOL_RPC_TIMEOUT)
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut grpc = client(channel);
        grpc.ready().await.map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::AgentToolRpcFrame> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                grpc.unary(
                    Request::new(messages::AgentToolRpcFrame {
                        token_utf8: token.expose_secret().as_bytes().to_vec(),
                        payload_json,
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/AgentToolRpc"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        let frame = response.into_inner();
        serde_json::from_slice(&frame.payload_json).map_err(|_| ControlError::Invalid)
    }
}

fn decode_token_response(
    mut response: messages::RedeemAgentToolTokenResponse,
) -> Result<(SecretString, u64), ControlError> {
    if response.token_utf8.is_empty()
        || response.token_utf8.len() > 256
        || response.token_utf8.contains(&0)
        || std::str::from_utf8(&response.token_utf8).is_err()
        || response.expires_at_unix_seconds == 0
    {
        return Err(ControlError::Invalid);
    }
    let secret = String::from_utf8(std::mem::take(&mut response.token_utf8))
        .map_err(|_| ControlError::Invalid)?;
    Ok((SecretString::new(secret), response.expires_at_unix_seconds))
}
