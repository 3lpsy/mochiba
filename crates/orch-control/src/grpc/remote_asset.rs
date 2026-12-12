use std::time::Duration;

use gatehouse_wire::{EnsureValid, MAX_ASSET_BYTES, RemoteAssetBlobQuery};
use sha2::{Digest, Sha256};
use tonic::Request;
use tonic_prost::ProstCodec;

use super::{GrpcConnector, client::client, messages};
use crate::ControlError;

impl GrpcConnector {
    /// Fetch and SHA-256 verify a single pinned remote asset blob from the gateway over mTLS.
    pub async fn download_remote_asset(
        &self,
        query: &RemoteAssetBlobQuery,
    ) -> Result<Vec<u8>, ControlError> {
        query.ensure_valid().map_err(|_| ControlError::Invalid)?;
        let query_json = serde_json::to_vec(query).map_err(|_| ControlError::Invalid)?;
        let channel = self
            .tls
            .endpoint()?
            .timeout(Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut grpc = client(channel).max_decoding_message_size(MAX_ASSET_BYTES + 4_096);
        grpc.ready().await.map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::RemoteAssetBlobResponse> = tokio::time::timeout(
            Duration::from_secs(30),
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                grpc.unary(
                    Request::new(messages::RemoteAssetBlobRequest { query_json }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/RemoteAssetBlob"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            ),
        )
        .await
        .map_err(|_| ControlError::Unavailable)?
        .map_err(|status| super::client::status_error(&status))?;
        let content = response.into_inner().content;
        if content.len() > MAX_ASSET_BYTES {
            return Err(ControlError::Invalid);
        }
        let actual = hex::encode(Sha256::digest(&content));
        if !actual.eq_ignore_ascii_case(&query.sha256) {
            return Err(ControlError::Invalid);
        }
        Ok(content)
    }
}
