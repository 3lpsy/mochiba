pub use crate::checkpoints::{CheckpointStream, Received, Upload};
pub use crate::stream::StreamIdentity;
use gatehouse_wire::RequestId;
use mochiba_state::{Gatehouse, Machine};
use orch_control::{EgressTunnelFrame, Frame, ServerMessage};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

/// Opens a real mTLS gRPC `OrchestratorGateway/EgressTunnel` stream for integration testing.
pub async fn connect_egress_tunnel(
    endpoint: &str,
    ca_pem: &[u8],
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<
    (
        mpsc::Sender<EgressTunnelFrame>,
        tonic::Streaming<EgressTunnelFrame>,
    ),
    tonic::Status,
> {
    let tls = tonic::transport::ClientTlsConfig::new()
        .domain_name("localhost")
        .ca_certificate(tonic::transport::Certificate::from_pem(ca_pem))
        .identity(tonic::transport::Identity::from_pem(cert_pem, key_pem));
    let channel = tonic::transport::Endpoint::from_shared(endpoint.to_owned())
        .map_err(|err| tonic::Status::invalid_argument(err.to_string()))?
        .tls_config(tls)
        .map_err(|err| tonic::Status::internal(err.to_string()))?
        .connect()
        .await
        .map_err(|err| tonic::Status::unavailable(err.to_string()))?;
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready()
        .await
        .map_err(|err| tonic::Status::unavailable(err.to_string()))?;
    let (tx, rx) = mpsc::channel::<EgressTunnelFrame>(32);
    let path = tonic::codegen::http::uri::PathAndQuery::from_static(
        "/gatehouse.orchestrator.v1.OrchestratorGateway/EgressTunnel",
    );
    let response = grpc
        .streaming(
            tonic::Request::new(ReceiverStream::new(rx)),
            path,
            tonic_prost::ProstCodec::<EgressTunnelFrame, EgressTunnelFrame>::default(),
        )
        .await?;
    Ok((tx, response.into_inner()))
}

pub trait AssignmentFrames {
    fn assignment_frames(
        &self,
        machine: &str,
        connection: RequestId,
        assignment: ServerMessage,
    ) -> impl Future<Output = Vec<Frame>> + Send;
}

impl AssignmentFrames for Gatehouse {
    async fn assignment_frames(
        &self,
        machine: &str,
        connection: RequestId,
        assignment: ServerMessage,
    ) -> Vec<Frame> {
        let (_, record): (_, Machine) = self.document("machines", machine).await.unwrap();
        let identity = StreamIdentity {
            id: record.id,
            connection,
            certificate_expiry: record.expires_at,
        };
        let (sender, mut receiver) = mpsc::channel(1);
        let ((), frames) = tokio::join!(
            async move {
                self.send_checkpoint_assignment(&sender, &identity, assignment)
                    .await
                    .unwrap();
            },
            async {
                let mut frames = Vec::new();
                while let Some(frame) = receiver.recv().await {
                    frames.push(frame.unwrap());
                }
                frames
            }
        );
        frames
    }
}
