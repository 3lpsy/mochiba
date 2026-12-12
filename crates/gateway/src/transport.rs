use mochiba_enrollment::EnrollmentService as _;
use mochiba_state::{Gatehouse, ServerError};
use orch_control::{EnrollmentResponse, EnrollmentRpcRequest, Frame};
use std::{
    convert::Infallible,
    task::{Context, Poll},
};
use tonic::codegen::{BoxFuture, Service, http};
use tonic::{Request, Response, Status};
#[derive(Clone)]
pub struct Gateway(pub Gatehouse);
impl tonic::server::NamedService for Gateway {
    const NAME: &'static str = "gatehouse.orchestrator.v1.OrchestratorGateway";
}
impl Service<http::Request<tonic::body::Body>> for Gateway {
    type Response = http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, request: http::Request<tonic::body::Body>) -> Self::Future {
        let gatehouse = self.0.clone();
        let is_enabled = gatehouse.is_tracing_enabled;
        let route = unary_route(request.uri().path());
        let headers = request.headers().clone();
        Box::pin(async move {
            let response = Box::pin(route_call(gatehouse, request));
            let response = match route {
                Some(route) => {
                    gatehouse_telemetry::trace_rpc(is_enabled, route, &headers, response).await
                }
                None => response.await,
            };
            Ok(response)
        })
    }
}

/// The unary methods, each its own route on the server span. `Connect` and `EgressTunnel`
/// live as long as the orchestrator does and are left out.
const UNARY_ROUTES: [&str; 11] = [
    "/gatehouse.orchestrator.v1.OrchestratorGateway/Enroll",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/Renew",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/Redeem",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAuth",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/RedeemAgentToolToken",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAgentToolToken",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/AgentToolRpc",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceGitCredential",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceArtifact",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/RemoteAssetBlob",
    "/gatehouse.orchestrator.v1.OrchestratorGateway/SessionAttachment",
];

fn unary_route(path: &str) -> Option<&'static str> {
    UNARY_ROUTES.iter().copied().find(|route| *route == path)
}

async fn route_call(
    gatehouse: Gatehouse,
    request: http::Request<tonic::body::Body>,
) -> http::Response<tonic::body::Body> {
    match request.uri().path() {
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Enroll" => {
                    unary(
                        tonic_prost::ProstCodec::<EnrollmentResponse, EnrollmentRpcRequest>::default(),
                        Enroll(gatehouse),
                        request,
                        32_768,
                        Some(32_768),
                    )
                    .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Renew" => {
                    unary(
                        tonic_prost::ProstCodec::<EnrollmentResponse, orch_control::RenewalRequest>::default(),
                        super::identity::Renew(gatehouse),
                        request,
                        32_768,
                        None,
                    )
                    .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Redeem" => {
                    unary(
                        tonic_prost::ProstCodec::<orch_control::RedeemResponse, orch_control::RedeemRequest>::default(),
                        super::identity::Redeem(gatehouse),
                        request,
                        32_768,
                        None,
                    )
                    .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAuth" => {
                    unary(
                        tonic_prost::ProstCodec::<orch_control::RefreshAuthResponse, orch_control::RefreshAuthRequest>::default(),
                        super::auth_refresh::RefreshAuth(gatehouse),
                        request,
                        81_920,
                        Some(1_024),
                    )
                    .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/RedeemAgentToolToken"
                | "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAgentToolToken"
                | "/gatehouse.orchestrator.v1.OrchestratorGateway/AgentToolRpc" => {
                    dispatch_agent_tools(gatehouse, request).await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceGitCredential" => {
                    unary(
                        tonic_prost::ProstCodec::<orch_control::RedeemResponse, orch_control::WorkspaceGitCredentialRequest>::default(),
                        super::workspace_credentials::Redeem(gatehouse),
                        request,
                        16_512,
                        Some(65_536),
                    )
                    .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceArtifact"
                | "/gatehouse.orchestrator.v1.OrchestratorGateway/RemoteAssetBlob"
                | "/gatehouse.orchestrator.v1.OrchestratorGateway/SessionAttachment" => {
                    dispatch_blobs(gatehouse, request).await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Connect" => {
                    let mut grpc = tonic::server::Grpc::new(
                        tonic_prost::ProstCodec::<Frame, Frame>::default(),
                    )
                    .max_decoding_message_size(orch_control::MAX_FRAME_BYTES + 64)
                    .max_encoding_message_size(orch_control::MAX_FRAME_BYTES + 64);
                    grpc.streaming(super::stream::Connect(gatehouse), request)
                        .await
                }
                "/gatehouse.orchestrator.v1.OrchestratorGateway/EgressTunnel" => {
                    let mut grpc = tonic::server::Grpc::new(
                        tonic_prost::ProstCodec::<
                            orch_control::EgressTunnelFrame,
                            orch_control::EgressTunnelFrame,
                        >::default(),
                    )
                    .max_decoding_message_size(256 * 1024)
                    .max_encoding_message_size(256 * 1024);
                    grpc.streaming(super::egress_tunnel::EgressTunnel(gatehouse), request)
                        .await
                }
                _ => http::Response::builder()
                    .status(200)
                    .header("grpc-status", "12")
                    .header("content-type", "application/grpc")
                    .body(tonic::body::Body::empty())
                    .expect("static response"),
            }
}

async fn dispatch_blobs(
    gatehouse: Gatehouse,
    request: http::Request<tonic::body::Body>,
) -> http::Response<tonic::body::Body> {
    match request.uri().path() {
        "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceArtifact" => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::WorkspaceArtifactResponse,
                    orch_control::WorkspaceArtifactRequest,
                >::default(),
                super::artifact::Download(gatehouse),
                request,
                16_512,
                Some(gatehouse_wire::WORKSPACE_ARTIFACT_CHUNK_BYTES + 64),
            )
            .await
        }
        "/gatehouse.orchestrator.v1.OrchestratorGateway/RemoteAssetBlob" => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::RemoteAssetBlobResponse,
                    orch_control::RemoteAssetBlobRequest,
                >::default(),
                super::remote_asset::Download(gatehouse),
                request,
                16_384,
                Some(gatehouse_wire::MAX_ASSET_BYTES + 4_096),
            )
            .await
        }
        _ => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::SessionAttachmentResponse,
                    orch_control::SessionAttachmentRequest,
                >::default(),
                super::attachment::Download(gatehouse),
                request,
                1_024,
                Some(gatehouse_wire::MAX_FILESYSTEM_CHUNK_BYTES as usize + 64),
            )
            .await
        }
    }
}

async fn dispatch_agent_tools(
    gatehouse: Gatehouse,
    request: http::Request<tonic::body::Body>,
) -> http::Response<tonic::body::Body> {
    match request.uri().path() {
        "/gatehouse.orchestrator.v1.OrchestratorGateway/RedeemAgentToolToken" => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::RedeemAgentToolTokenResponse,
                    orch_control::RedeemAgentToolTokenRequest,
                >::default(),
                super::agent_tools::RedeemToken(gatehouse),
                request,
                4_096,
                Some(4_096),
            )
            .await
        }
        "/gatehouse.orchestrator.v1.OrchestratorGateway/RefreshAgentToolToken" => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::RedeemAgentToolTokenResponse,
                    orch_control::RefreshAgentToolTokenRequest,
                >::default(),
                super::agent_tools::RefreshToken(gatehouse),
                request,
                4_096,
                Some(4_096),
            )
            .await
        }
        _ => {
            unary(
                tonic_prost::ProstCodec::<
                    orch_control::AgentToolRpcFrame,
                    orch_control::AgentToolRpcFrame,
                >::default(),
                super::agent_tools::AgentToolRpc(gatehouse),
                request,
                256 * 1024 + 512,
                Some(1_024 * 1024),
            )
            .await
        }
    }
}

async fn unary<C, S>(
    codec: C,
    service: S,
    request: http::Request<tonic::body::Body>,
    max_decode: usize,
    max_encode: Option<usize>,
) -> http::Response<tonic::body::Body>
where
    C: tonic::codec::Codec,
    S: tonic::server::UnaryService<C::Decode, Response = C::Encode>,
{
    let mut grpc = tonic::server::Grpc::new(codec).max_decoding_message_size(max_decode);
    if let Some(limit) = max_encode {
        grpc = grpc.max_encoding_message_size(limit);
    }
    grpc.unary(service, request).await
}
struct Enroll(Gatehouse);
impl tonic::server::UnaryService<EnrollmentRpcRequest> for Enroll {
    type Response = EnrollmentResponse;
    type Future = BoxFuture<Response<EnrollmentResponse>, Status>;
    fn call(&mut self, request: Request<EnrollmentRpcRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            server
                .enroll(request.get_ref())
                .await
                .map(Response::new)
                .map_err(status)
        })
    }
}
pub(super) fn status(error: ServerError) -> Status {
    tracing::warn!(target: "gatehouse_server::gateway::transport", %error, "orchestrator gateway request failed");
    match error {
        ServerError::Unauthenticated => Status::unauthenticated("identity required"),
        ServerError::Forbidden => Status::permission_denied("access denied"),
        ServerError::Invalid => Status::invalid_argument("invalid message"),
        ServerError::Conflict => Status::failed_precondition("state conflict"),
        _ => Status::unavailable("service unavailable"),
    }
}
