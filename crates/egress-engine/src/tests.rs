use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use gatehouse_wire::{
    CredentialDeliveryMode, DestinationPattern, EgressAction, EgressMatch, EgressPlacement,
    EgressRule, EgressTrafficDecision, EgressTrafficEvent, EnsureValid, HttpMethod,
    InjectionPlacement, InjectionSpec, NetworkPolicy, NetworkPolicyMode, PathPattern,
    PlaceholderFormat, ResolvedEgressBinding, ServiceProtocol, SessionId, TlsInspection,
};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rustls::RootCertStore;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::{
    BatchingEventSink, EgressEngine, EgressError, EgressEventSink, EgressPreset, EgressResolver,
    EgressSessionContext, EgressTunnelForwarder, ForwarderConfig, LocalListenerConfig,
    ResolvedSecret, SecretResolver, SessionCaBundle, compile_policy, enumerate_host_ips,
    preset_rules, serve_tunnel_loop,
};

struct TestSecrets(Mutex<BTreeMap<String, String>>);

#[async_trait]
impl SecretResolver for TestSecrets {
    async fn resolve(&self, _s: SessionId, slot: &str) -> Result<ResolvedSecret, EgressError> {
        self.0
            .lock()
            .await
            .get(slot)
            .cloned()
            .map(ResolvedSecret::from_string)
            .ok_or_else(|| EgressError::SecretUnavailable(slot.into()))
    }
}

struct CollectingSink(Mutex<Vec<EgressTrafficEvent>>);

#[async_trait]
impl EgressEventSink for CollectingSink {
    async fn record(&self, event: EgressTrafficEvent) {
        self.0.lock().await.push(event);
    }
}

struct LoopbackResolver;

#[async_trait]
impl EgressResolver for LoopbackResolver {
    async fn resolve_host(&self, _host: &str) -> Result<Vec<IpAddr>, EgressError> {
        Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
    }
}

#[test]
fn all_curated_presets_produce_valid_rules() {
    for &preset in EgressPreset::ALL {
        let rules = preset_rules(preset);
        assert!(!rules.is_empty(), "preset {preset:?} has no rules");
        for rule in &rules {
            rule.ensure_valid()
                .unwrap_or_else(|e| panic!("preset {preset:?} rule invalid: {e}"));
        }
    }
}

#[test]
fn host_interface_enumeration_succeeds_safely() {
    let ips = enumerate_host_ips().unwrap();
    assert!(ips.contains(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
}

#[tokio::test]
async fn batching_event_sink_flushes_and_tracks_dropped_events() {
    let session_id = SessionId::new();
    let (tx, mut rx) = mpsc::channel(8);
    let sink = BatchingEventSink::spawn_with_capacity(session_id, tx, 2);
    for i in 0..5_u64 {
        sink.record(EgressTrafficEvent {
            event_id: format!("ev-{i}"),
            session_id,
            timestamp_unix_ms: 1000 + i,
            host: "api.example.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some("GET".into()),
            path: Some("/v1".into()),
            decision: EgressTrafficDecision::Allowed,
            matched_rule_id: None,
            matched_rule_label: None,
            credential_slot: None,
            status_code: Some(200),
            bytes_sent: 0,
            bytes_received: 0,
            latency_ms: 1,
            reason: None,
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Orchestrator,
        })
        .await;
    }
    let batch = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(batch.session_id, session_id);
    assert_ne!(batch.events.len(), 0);
    assert!(batch.dropped >= 3);
    sink.shutdown();
}

async fn start_mock_https_upstream(
    ca: &SessionCaBundle,
    host: &str,
    real_secret: String,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_cfg = ca.leaf_server_config(host).unwrap();
    let acceptor = TlsAcceptor::from(server_cfg);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let secret = real_secret.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let secret = secret.clone();
                    async move {
                        let got_key = req
                            .headers()
                            .get("x-api-key")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        let got_enc = req
                            .headers()
                            .get("accept-encoding")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        let body = format!(
                            "key={got_key};enc={got_enc};echo={secret};path={}",
                            req.uri().path()
                        );
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("content-length", body.len().to_string())
                                .body(Full::new(Bytes::from(body)))
                                .unwrap(),
                        )
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), svc)
                    .await;
            });
        }
    });
    addr
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn tier1_and_tier2_end_to_end_inject_scrub_and_block_placeholder_leak() {
    let session_id = SessionId::new();
    let upstream_ca = SessionCaBundle::generate(session_id).unwrap();
    let session_ca = Arc::new(SessionCaBundle::generate(session_id).unwrap());
    let real_secret = "mock-upstream-secret".to_owned();
    let placeholder = "sk-ant-mochiba-demo".to_owned();
    let upstream_addr =
        start_mock_https_upstream(&upstream_ca, "api.anthropic.com", real_secret.clone()).await;

    let policy = NetworkPolicy {
        id: "pol-e2e".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Intercept,
        allow: Vec::new(),
        deny: Vec::new(),
        rules: vec![
            EgressRule {
                id: "allow-loopback-ip".into(),
                label: "Loopback test upstream".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: DestinationPattern::Ip {
                        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![upstream_addr.port()],
                    methods: vec![HttpMethod::Get, HttpMethod::Post],
                    paths: vec![PathPattern::Prefix {
                        value: "/v1/".into(),
                    }],
                    git_ssh: None,
                },
                action: EgressAction::InterceptAndInject {
                    injections: vec![InjectionSpec {
                        credential_slot: "anthropic_api".into(),
                        placement: InjectionPlacement::Header {
                            name: "x-api-key".into(),
                            prefix: None,
                        },
                        placeholder_format: PlaceholderFormat::AnthropicApiKey,
                        scrub_response: true,
                    }],
                },
                upstream_ca_pem: Some(upstream_ca.public_pem().to_owned()),
                upstream_proxy: None,
            },
            EgressRule {
                id: "allow-other".into(),
                label: "Other host".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: DestinationPattern::Host {
                        name: "other.example.com".into(),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![upstream_addr.port()],
                    methods: vec![HttpMethod::Post],
                    paths: vec![PathPattern::Prefix {
                        value: "/upload".into(),
                    }],
                    git_ssh: None,
                },
                action: EgressAction::Allow,
                upstream_ca_pem: Some(upstream_ca.public_pem().to_owned()),
                upstream_proxy: None,
            },
        ],
        placement: EgressPlacement::Gatehouse,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };
    let compiled = compile_policy(policy).unwrap();

    let mut secret_map = BTreeMap::new();
    secret_map.insert("anthropic_api".into(), real_secret.clone());
    let sink = Arc::new(CollectingSink(Mutex::new(Vec::new())));
    let engine = Arc::new(EgressEngine::new(
        Arc::new(TestSecrets(Mutex::new(secret_map))),
        sink.clone(),
        None,
    ));
    let ctx = Arc::new(EgressSessionContext {
        session_id,
        policy: Arc::new(RwLock::new(compiled)),
        bindings: vec![ResolvedEgressBinding {
            credential_slot: "anthropic_api".into(),
            credential_id: "cred-1".into(),
            credential_version: 1,
            delivery: CredentialDeliveryMode::EgressInjected {
                placeholder_format: PlaceholderFormat::AnthropicApiKey,
            },
            environment_name: Some("ANTHROPIC_API_KEY".into()),
            placeholder: Some(placeholder.clone()),
            extra_env: Vec::new(),
            ssh_public_key: None,
            lease: None,
        }],
        session_ca: Some(Arc::clone(&session_ca)),
        placement: EgressPlacement::Gatehouse,
        upstream_ca_pems: Vec::new(),
        prompt_timeout_seconds: 30,
        policy_label: Some("e2e".into()),
    });

    // Test Tier 2 multiplexed EgressTunnelForwarder <-> serve_tunnel_loop.
    let (w2g_tx, w2g_rx) = mpsc::channel(64);
    let (g2w_tx, g2w_rx) = mpsc::channel(64);
    let srv_task = tokio::spawn(serve_tunnel_loop(
        Arc::clone(&engine),
        Arc::clone(&ctx),
        w2g_rx,
        g2w_tx,
        Arc::new(LoopbackResolver),
        Arc::new(BTreeSet::new()),
    ));
    let forwarder = EgressTunnelForwarder::start(
        ForwarderConfig {
            session_id,
            bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            socks5_enabled: false,
            ssh_agent_socket_path: None,
            proxy_auth_token: "sess:tok".into(),
        },
        w2g_tx,
        g2w_rx,
    )
    .await
    .unwrap();

    let (status, body) = https_via_proxy(
        forwarder.endpoints().http_proxy_addr,
        "sess:tok",
        "api.anthropic.com",
        upstream_addr.port(),
        "/v1/messages",
        &[("x-api-key", &placeholder)],
        session_ca.public_pem(),
    )
    .await;
    assert_eq!(status, 200);
    // Upstream received real secret + identity encoding, AND response was scrubbed before returning!
    assert!(body.contains("enc=identity"), "body: {body}");
    assert!(!body.contains(&real_secret), "secret leaked back: {body}");
    assert!(body.contains("[REDACTED_EGRESS_SECRET]"), "body: {body}");

    // Tier 1 local listener check as well.
    let local = engine
        .start_local_listeners(
            Arc::clone(&ctx),
            LocalListenerConfig {
                bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                proxy_username: "u1".into(),
                proxy_password: "p1".into(),
                socks5_enabled: false,
                ssh_agent_socket_path: None,
                ssh_tcp_targets: Vec::new(),
            },
            Some(Arc::new(LoopbackResolver)),
            Some(BTreeSet::new()),
        )
        .await
        .unwrap();
    let (status2, body2) = https_via_proxy(
        local.http_proxy_addr,
        "u1:p1",
        "api.anthropic.com",
        upstream_addr.port(),
        "/v1/messages",
        &[("x-api-key", &placeholder)],
        session_ca.public_pem(),
    )
    .await;
    assert_eq!(status2, 200);
    assert!(body2.contains("[REDACTED_EGRESS_SECRET]"));
    assert!(!body2.contains(&real_secret));

    // Attempt to exfiltrate placeholder to undeclared header -> blocked with 403!
    let (status3, _) = https_via_proxy(
        local.http_proxy_addr,
        "u1:p1",
        "api.anthropic.com",
        upstream_addr.port(),
        "/v1/messages",
        &[("x-evil-leak", &placeholder)],
        session_ca.public_pem(),
    )
    .await;
    assert_eq!(status3, 403);

    local.shutdown();
    forwarder.shutdown();
    srv_task.abort();
}

async fn https_via_proxy(
    proxy_addr: SocketAddr,
    auth: &str,
    host: &str,
    port: u16,
    path: &str,
    extra_headers: &[(&str, &str)],
    ca_pem: &str,
) -> (u16, String) {
    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let b64 = STANDARD.encode(auth.as_bytes());
    let connect = format!(
        "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\nProxy-Authorization: Basic {b64}\r\n\r\n"
    );
    tcp.write_all(connect.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let mut byte = [0_u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        tcp.read_exact(&mut byte).await.unwrap();
        buf.push(byte[0]);
    }
    assert!(
        String::from_utf8_lossy(&buf).contains("200"),
        "CONNECT failed: {}",
        String::from_utf8_lossy(&buf)
    );

    let mut roots = RootCertStore::empty();
    let mut cursor = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut cursor) {
        roots.add(cert.unwrap()).unwrap();
    }
    let tls_cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth(),
    );
    let tls = TlsConnector::from(tls_cfg)
        .connect(ServerName::try_from(host.to_owned()).unwrap(), tcp)
        .await
        .unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut req = Request::builder()
        .method("GET")
        .uri(path)
        .header("host", format!("{host}:{port}"));
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    let resp = sender
        .send_request(req.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn resolve_and_pin_short_circuits_ip_literals_and_enforces_host_ip_allowlist() {
    struct FixedPublicResolver;
    #[async_trait]
    impl EgressResolver for FixedPublicResolver {
        async fn resolve_host(&self, _host: &str) -> Result<Vec<IpAddr>, EgressError> {
            Ok(vec!["93.184.216.34".parse().unwrap()])
        }
    }

    let resolver = FixedPublicResolver;
    let host_ips = BTreeSet::from([IpAddr::V4(Ipv4Addr::LOCALHOST)]);

    let deny_policy = compile_policy(NetworkPolicy {
        id: "deny-loopback".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultAllow,
        allow: vec![],
        deny: vec![],
        tls: TlsInspection::Passthrough,
        rules: vec![],
        placement: EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    assert!(
        crate::resolver::resolve_and_pin(
            &resolver,
            &deny_policy,
            "127.0.0.1",
            8080,
            ServiceProtocol::Http,
            &host_ips,
        )
        .await
        .is_err()
    );

    let allow_policy = compile_policy(NetworkPolicy {
        id: "allow-loopback".into(),
        revision: 1,
        mode: NetworkPolicyMode::Prompt,
        allow: vec![gatehouse_wire::NetworkRule {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            protocol: ServiceProtocol::Http,
            ports: vec![8080],
        }],
        deny: vec![],
        tls: TlsInspection::Passthrough,
        rules: vec![],
        placement: EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let (ips, pinned) = crate::resolver::resolve_and_pin(
        &resolver,
        &allow_policy,
        "127.0.0.1",
        8080,
        ServiceProtocol::Http,
        &host_ips,
    )
    .await
    .unwrap();
    assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
    assert_eq!(
        pinned,
        vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)]
    );
}
