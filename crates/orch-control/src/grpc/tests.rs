use std::collections::BTreeSet;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::Stream;
use orch_runtime::SecretString;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::{BoxFuture, Service, http};
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
use tonic::{Request, Response, Status, Streaming};

use super::{GrpcConnector, TlsConfig, messages::Frame};
use crate::{ClientMessage, ControlConnector, Heartbeat, PROTOCOL_VERSION, ServerMessage};

#[derive(Clone)]
struct Gateway;

impl tonic::server::NamedService for Gateway {
    const NAME: &'static str = "gatehouse.orchestrator.v1.OrchestratorGateway";
}

impl Service<http::Request<tonic::body::Body>> for Gateway {
    type Response = http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, request: http::Request<tonic::body::Body>) -> Self::Future {
        Box::pin(async move {
            assert_eq!(
                request.uri().path(),
                "/gatehouse.orchestrator.v1.OrchestratorGateway/Connect"
            );
            let mut grpc =
                tonic::server::Grpc::new(tonic_prost::ProstCodec::<Frame, Frame>::default());
            Ok(grpc.streaming(Connect, request).await)
        })
    }
}

struct Connect;
impl tonic::server::StreamingService<Frame> for Connect {
    type Response = Frame;
    type ResponseStream = Pin<Box<dyn Stream<Item = Result<Frame, Status>> + Send>>;
    type Future = BoxFuture<Response<Self::ResponseStream>, Status>;
    fn call(&mut self, request: Request<Streaming<Frame>>) -> Self::Future {
        Box::pin(async move {
            assert!(
                request
                    .peer_certs()
                    .is_some_and(|certificates| !certificates.is_empty())
            );
            let mut incoming = request.into_inner();
            let hello = incoming
                .message()
                .await?
                .ok_or_else(|| Status::invalid_argument("missing hello"))?;
            assert_eq!(hello.protocol_version, PROTOCOL_VERSION);
            let message: ClientMessage = serde_json::from_slice(&hello.json).unwrap();
            assert!(matches!(message, ClientMessage::Hello { .. }));
            let frame = Frame {
                protocol_version: PROTOCOL_VERSION,
                checkpoint_header: Vec::new(),
                checkpoint_index: None,
                json: serde_json::to_vec(&ServerMessage::Drain).unwrap(),
            };
            Ok(Response::new(
                Box::pin(tokio_stream::iter(vec![Ok(frame)])) as Self::ResponseStream
            ))
        })
    }
}

fn hello() -> ClientMessage {
    ClientMessage::Hello {
        heartbeat: Heartbeat {
            runtime_backend: None,
            runtime_report: None,
            workspace_git_origins: Vec::new(),
            is_workspace_git_credentials_available: false,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: false,
            shared_storage_roots: std::collections::BTreeMap::new(),
            orchestrator_id: "orch-1".into(),
            version: "test".into(),
            capabilities: BTreeSet::new(),
            acp_agents: Vec::new(),
            capacity: 1,
        },
        acknowledged_assignment: 0,
        runtime_epoch: gatehouse_wire::RequestId::new(),
    }
}

#[tokio::test]
async fn grpc_requires_trusted_mtls_and_transports_validated_frames() {
    let mut params = CertificateParams::new(vec!["test-ca".into()]).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = CertifiedIssuer::self_signed(params, ca_key).unwrap();
    let server_key = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&server_key, &ca)
        .unwrap();
    let client_key = KeyPair::generate().unwrap();
    let client = CertificateParams::new(vec!["orchestrator".into()])
        .unwrap()
        .signed_by(&client_key, &ca)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = Server::builder()
        .tls_config(
            ServerTlsConfig::new()
                .identity(Identity::from_pem(server.pem(), server_key.serialize_pem()))
                .client_ca_root(Certificate::from_pem(ca.pem())),
        )
        .unwrap()
        .add_service(Gateway);
    let task = tokio::spawn(server.serve_with_incoming(TcpListenerStream::new(listener)));
    let config = |host: &str| TlsConfig {
        endpoint: format!("https://{host}:{}", address.port()),
        server_ca_pem: ca.pem().into_bytes(),
        client_certificate_pem: client.pem().into_bytes(),
        client_private_key_pem: SecretString::new(client_key.serialize_pem()),
    };
    let connector = GrpcConnector::new(config("localhost")).unwrap();
    let mut connection = connector.connect(hello()).await.unwrap();
    assert!(matches!(
        connection.receive().await.unwrap(),
        Some(ServerMessage::Drain)
    ));
    let wrong_hostname = GrpcConnector::new(config("127.0.0.1")).unwrap();
    assert!(wrong_hostname.connect(hello()).await.is_err());
    let mut no_identity = config("localhost");
    no_identity.client_certificate_pem.clear();
    assert!(GrpcConnector::new(no_identity).is_err());
    let mut insecure = config("localhost");
    insecure.endpoint = format!("http://localhost:{}", address.port());
    assert!(GrpcConnector::new(insecure).is_err());
    let unrelated_key = KeyPair::generate().unwrap();
    let unrelated_ca = CertificateParams::new(vec!["other-ca".into()])
        .unwrap()
        .self_signed(&unrelated_key)
        .unwrap();
    let mut untrusted_server = config("localhost");
    untrusted_server.server_ca_pem = unrelated_ca.pem().into_bytes();
    assert!(
        GrpcConnector::new(untrusted_server)
            .unwrap()
            .connect(hello())
            .await
            .is_err()
    );
    task.abort();
}

#[test]
fn enrollment_wire_debug_redacts_bootstrap_tokens() {
    let request = super::messages::EnrollmentRequest {
        machine_name: "machine".into(),
        certificate_request_pem: vec![],
        bootstrap_token: "mock-bootstrap-secret".into(),
    };
    assert!(!format!("{request:?}").contains("mock-bootstrap-secret"));
    let response = super::messages::RedeemResponse {
        secret_utf8: b"mock-redeemed-secret".to_vec(),
    };
    assert!(!format!("{response:?}").contains("mock-redeemed-secret"));
}

#[test]
fn egress_tunnel_frame_converts_redacts_and_validates_control_messages() {
    use gatehouse_wire::{
        DestinationPattern, EgressAction, EgressMatch, EgressPlacement, EgressRule,
        EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol, SessionId,
    };
    use mochiba_egress_engine::{TunnelFrame, TunnelFrameKind, TunnelProtocol};
    use prost::Message as _;

    let original = TunnelFrame {
        stream_id: 7,
        session_id: SessionId::new().to_string(),
        kind: TunnelFrameKind::Data,
        protocol: TunnelProtocol::HttpConnect,
        target_host: "api.anthropic.com".into(),
        target_port: 443,
        window_delta: 0,
        error_message: String::new(),
        payload: b"top-secret-payload".to_vec(),
    };
    let wire = super::messages::EgressTunnelFrame::from(original.clone());
    assert!(!format!("{wire:?}").contains("top-secret-payload"));
    let encoded = wire.encode_to_vec();
    let decoded = super::messages::EgressTunnelFrame::decode(encoded.as_slice()).unwrap();
    let round_tripped = TunnelFrame::try_from(decoded).unwrap();
    assert_eq!(round_tripped, original);

    let mut bad = wire;
    bad.kind = 99;
    assert!(TunnelFrame::try_from(bad).is_err());

    let session_id = SessionId::new();
    let batch = ClientMessage::EgressTrafficBatch {
        session_id,
        events: vec![EgressTrafficEvent {
            event_id: "evt-1".into(),
            session_id,
            timestamp_unix_ms: 1_700_000_000_000,
            host: "api.anthropic.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some("POST".into()),
            path: Some("/v1/messages".into()),
            decision: EgressTrafficDecision::Injected,
            matched_rule_id: Some("r1".into()),
            matched_rule_label: None,
            credential_slot: Some("anthropic_api".into()),
            status_code: Some(200),
            bytes_sent: 100,
            bytes_received: 200,
            latency_ms: 12,
            reason: None,
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Gatehouse,
        }],
        dropped: 0,
    };
    batch.ensure_valid().unwrap();

    let revoke = ServerMessage::RevokeSessionCredentials {
        session_id,
        credential_ids: vec!["cred_1".into()],
    };
    revoke.ensure_valid().unwrap();

    let delta = ServerMessage::SessionNetworkDelta {
        session_id,
        rule: EgressRule {
            id: "allow-npm".into(),
            label: "npm".into(),
            enabled: true,
            matcher: EgressMatch {
                destination: DestinationPattern::Host {
                    name: "registry.npmjs.org".into(),
                },
                protocol: ServiceProtocol::Https,
                ports: vec![443],
                methods: vec![],
                paths: vec![],
                git_ssh: None,
            },
            action: EgressAction::Allow,
            upstream_ca_pem: None,
            upstream_proxy: None,
        },
    };
    delta.ensure_valid().unwrap();
}
