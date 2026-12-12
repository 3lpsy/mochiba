use async_trait::async_trait;
use orch_runtime::SecretString;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::client::Grpc;
use tonic::service::{Interceptor, interceptor::InterceptedService};
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request, Status};
use tonic_prost::ProstCodec;

use super::{
    EgressTunnelConnector, EgressTunnelStream, TlsConfig, connection::Connection, messages,
};
use crate::protocol::MAX_FRAME_BYTES;
use crate::{ClientMessage, ControlConnection, ControlConnector, ControlError, PROTOCOL_VERSION};

#[derive(Debug)]
pub struct EnrollmentRequest {
    pub machine_name: String,
    pub certificate_request_pem: Vec<u8>,
    pub bootstrap_token: SecretString,
}

#[derive(Debug)]
pub struct Enrollment {
    pub enrollment_id: String,
    pub is_approved: bool,
    pub certificate_pem: Vec<u8>,
    pub ca_certificate_pem: Vec<u8>,
}

pub struct GrpcConnector {
    pub(super) tls: TlsConfig,
}

impl GrpcConnector {
    pub fn new(tls: TlsConfig) -> Result<Self, ControlError> {
        tls.endpoint()?;
        Ok(Self { tls })
    }

    /// Bootstrap uses server-authenticated TLS; the one-use token authorizes this CSR.
    pub async fn enroll(
        endpoint: &str,
        server_ca_pem: &[u8],
        request: EnrollmentRequest,
    ) -> Result<Enrollment, ControlError> {
        let url = url::Url::parse(endpoint).map_err(|_| ControlError::Invalid)?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || server_ca_pem.is_empty()
            || server_ca_pem.len() > 65_536
            || request.machine_name.is_empty()
            || request.machine_name.len() > 128
            || !request
                .machine_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || request.certificate_request_pem.is_empty()
            || request.certificate_request_pem.len() > 65_536
            || request.bootstrap_token.expose_secret().is_empty()
            || request.bootstrap_token.expose_secret().len() > 4096
        {
            return Err(ControlError::Invalid);
        }
        let endpoint = Endpoint::from_shared(endpoint.to_owned())
            .map_err(|_| ControlError::Invalid)?
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .tls_config(ClientTlsConfig::new().ca_certificate(Certificate::from_pem(server_ca_pem)))
            .map_err(|_| ControlError::Invalid)?;
        let channel = endpoint.connect().await.map_err(|error| {
            tracing::warn!(%error, "gRPC transport unavailable");
            ControlError::Unavailable
        })?;
        let mut client = client(channel);
        client.ready().await.map_err(|error| {
            tracing::warn!(%error, "gRPC transport unavailable");
            ControlError::Unavailable
        })?;
        let request = messages::EnrollmentRequest {
            machine_name: request.machine_name,
            certificate_request_pem: request.certificate_request_pem,
            bootstrap_token: request.bootstrap_token.expose_secret().to_owned(),
        };
        let response: tonic::Response<messages::EnrollmentResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                client.unary(
                    Request::new(request),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/Enroll"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        let response = response.into_inner();
        if response.enrollment_id.is_empty()
            || response.enrollment_id.len() > 128
            || !response
                .enrollment_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            || response.certificate_pem.len() > 65_536
            || response.ca_certificate_pem.len() > 65_536
            || !matches!(response.state.as_str(), "pending" | "approved")
            || (response.state == "approved"
                && (response.certificate_pem.is_empty() || response.ca_certificate_pem.is_empty()))
        {
            return Err(ControlError::Invalid);
        }
        Ok(Enrollment {
            enrollment_id: response.enrollment_id,
            is_approved: response.state == "approved",
            certificate_pem: response.certificate_pem,
            ca_certificate_pem: response.ca_certificate_pem,
        })
    }
}

#[async_trait]
impl ControlConnector for GrpcConnector {
    async fn connect(
        &self,
        hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError> {
        hello.ensure_valid()?;
        if !matches!(hello, ClientMessage::Hello { .. }) {
            return Err(ControlError::Invalid);
        }
        let channel = self.tls.endpoint()?.connect().await.map_err(|error| {
            tracing::warn!(%error, "gRPC transport unavailable");
            ControlError::Unavailable
        })?;
        let mut client = client(channel);
        client.ready().await.map_err(|error| {
            tracing::warn!(%error, "gRPC transport unavailable");
            ControlError::Unavailable
        })?;
        let (outgoing, incoming) = mpsc::channel(16);
        let json = serde_json::to_vec(&hello).map_err(|_| ControlError::Invalid)?;
        if json.len() > MAX_FRAME_BYTES {
            return Err(ControlError::Invalid);
        }
        outgoing
            .send(messages::Frame {
                protocol_version: PROTOCOL_VERSION,
                checkpoint_header: Vec::new(),
                checkpoint_index: None,
                json,
            })
            .await
            .map_err(|error| {
                tracing::warn!(%error, "gRPC transport unavailable");
                ControlError::Unavailable
            })?;
        let response = client
            .streaming(
                Request::new(ReceiverStream::new(incoming)),
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Connect"
                    .parse()
                    .map_err(|_| ControlError::Invalid)?,
                ProstCodec::default(),
            )
            .await
            .map_err(|status| status_error(&status))?;
        Ok(Box::new(Connection {
            outgoing,
            incoming: response.into_inner(),
            download: None,
        }))
    }
}

#[async_trait]
impl EgressTunnelConnector for GrpcConnector {
    async fn open_egress_tunnel(&self) -> Result<EgressTunnelStream, ControlError> {
        let channel = self.tls.endpoint()?.connect().await.map_err(|error| {
            tracing::warn!(%error, "gRPC egress tunnel transport unavailable");
            ControlError::Unavailable
        })?;
        let mut grpc = client(channel);
        grpc.ready().await.map_err(|error| {
            tracing::warn!(%error, "gRPC egress tunnel not ready");
            ControlError::Unavailable
        })?;
        let (tx_proto, rx_proto) = mpsc::channel::<messages::EgressTunnelFrame>(64);
        let response: tonic::Response<tonic::Streaming<messages::EgressTunnelFrame>> = grpc
            .streaming(
                Request::new(ReceiverStream::new(rx_proto)),
                "/gatehouse.orchestrator.v1.OrchestratorGateway/EgressTunnel"
                    .parse()
                    .map_err(|_| ControlError::Invalid)?,
                ProstCodec::default(),
            )
            .await
            .map_err(|status| status_error(&status))?;

        let (outgoing_tx, mut outgoing_rx) =
            mpsc::channel::<mochiba_egress_engine::TunnelFrame>(64);
        tokio::spawn(async move {
            while let Some(frame) = outgoing_rx.recv().await {
                if tx_proto
                    .send(messages::EgressTunnelFrame::from(frame))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        let (incoming_tx, incoming_rx) = mpsc::channel::<mochiba_egress_engine::TunnelFrame>(64);
        let mut inbound = response.into_inner();
        tokio::spawn(async move {
            while let Ok(Some(proto_frame)) = inbound.message().await {
                let Ok(frame) = mochiba_egress_engine::TunnelFrame::try_from(proto_frame) else {
                    break;
                };
                if incoming_tx.send(frame).await.is_err() {
                    break;
                }
            }
        });

        Ok(EgressTunnelStream {
            outgoing: outgoing_tx,
            incoming: incoming_rx,
        })
    }
}

/// A client of the server's gateway that carries the trace along.
pub(super) type GatewayGrpc = Grpc<InterceptedService<Channel, Propagate>>;

pub(super) fn client(channel: Channel) -> GatewayGrpc {
    Grpc::new(InterceptedService::new(channel, Propagate))
        .max_decoding_message_size(MAX_FRAME_BYTES + 32)
        .max_encoding_message_size(MAX_FRAME_BYTES + 32)
}

/// Sends the current span as `traceparent`, so the server's span of the call joins the trace.
#[derive(Clone, Copy)]
pub(crate) struct Propagate;

impl Interceptor for Propagate {
    fn call(&mut self, mut request: Request<()>) -> Result<Request<()>, Status> {
        if let Some(parent) = gatehouse_trace_context::traceparent()
            && let Ok(value) = parent.parse()
        {
            request.metadata_mut().insert("traceparent", value);
        }
        Ok(request)
    }
}

pub(super) fn status_error(status: &Status) -> ControlError {
    tracing::warn!(code = ?status.code(), "gRPC request rejected");
    match status.code() {
        Code::Unauthenticated | Code::PermissionDenied => ControlError::Unauthorized,
        Code::InvalidArgument | Code::FailedPrecondition | Code::Unimplemented => {
            ControlError::Invalid
        }
        _ => ControlError::Unavailable,
    }
}
