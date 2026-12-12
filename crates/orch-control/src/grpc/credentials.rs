use gatehouse_wire::{AuthRefreshMetadata, CredentialLease, EnsureValid};
use orch_runtime::SecretString;
use tonic::{Code, Request};
use tonic_prost::ProstCodec;

use super::client::{client, status_error};
use super::{GrpcConnector, messages};
use crate::ControlError;

impl GrpcConnector {
    pub async fn redeem(&self, lease: &CredentialLease) -> Result<SecretString, ControlError> {
        lease.ensure_valid().map_err(|_| ControlError::Invalid)?;
        let channel = self
            .tls
            .endpoint()?
            .timeout(std::time::Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut client = client(channel);
        client
            .ready()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::RedeemResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                client.unary(
                    Request::new(messages::RedeemRequest {
                        lease_json: serde_json::to_vec(lease).map_err(|_| ControlError::Invalid)?,
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/Redeem"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        let mut response = response.into_inner();
        if response.secret_utf8.is_empty()
            || response.secret_utf8.len() > 65_536
            || response.secret_utf8.contains(&0)
            || std::str::from_utf8(&response.secret_utf8).is_err()
        {
            return Err(ControlError::Invalid);
        }
        let value = String::from_utf8(std::mem::take(&mut response.secret_utf8))
            .map_err(|_| ControlError::Invalid)?;
        Ok(SecretString::new(value))
    }

    pub async fn refresh_auth(
        &self,
        metadata: &AuthRefreshMetadata,
        auth: &SecretString,
    ) -> Result<u64, ControlError> {
        metadata.ensure_valid().map_err(|_| ControlError::Invalid)?;
        let raw = auth.expose_secret();
        if raw.is_empty() || raw.len() > 65_536 || raw.contains('\0') {
            return Err(ControlError::Invalid);
        }
        let channel = self
            .tls
            .endpoint()?
            .timeout(std::time::Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut client = client(channel);
        client
            .ready()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::RefreshAuthResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                client.unary(
                    Request::new(messages::RefreshAuthRequest {
                        metadata_json: serde_json::to_vec(metadata)
                            .map_err(|_| ControlError::Invalid)?,
                        auth_utf8: raw.as_bytes().to_vec(),
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAuth"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| match status.code() {
                Code::FailedPrecondition => ControlError::Conflict,
                _ => status_error(&status),
            })?;
        let version = response.into_inner().version;
        if version == 0 {
            return Err(ControlError::Invalid);
        }
        Ok(version)
    }
}
