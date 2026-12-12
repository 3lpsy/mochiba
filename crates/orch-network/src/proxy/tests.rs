use super::{CertificateAuthority, ProxyLease, framing::read_request};
use crate::{NetworkError, PolicyEvaluator, Resolver, ServiceGateway};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    ActorId, DestinationPattern, NetworkPolicy, NetworkRule, ServiceGrant, ServiceProtocol,
    SessionId,
};
use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;

struct LocalResolver;
#[async_trait]
impl Resolver for LocalResolver {
    async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, NetworkError> {
        Ok(vec!["127.0.0.1".parse().unwrap()])
    }
}

async fn setup(
    port: u16,
    trusted_upstream: Option<&CertificateAuthority>,
) -> (Arc<ServiceGateway>, ActorId, ServiceGrant) {
    let controller = ActorId::new();
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "tls".into(),
        revision: 1,
        mode: gatehouse_wire::NetworkPolicyMode::DefaultDeny,
        tls: gatehouse_wire::TlsInspection::Passthrough,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Ip {
                address: "127.0.0.1".parse().unwrap(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![port],
        }],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let mut gateway = ServiceGateway::new(controller, policy, Arc::new(LocalResolver)).unwrap();
    if let Some(ca) = trusted_upstream {
        gateway
            .add_upstream_root(controller, ca.trust_pem().as_bytes())
            .unwrap();
    }
    let grant = ServiceGrant {
        id: "endpoint".into(),
        owner_id: ActorId::new(),
        session_id: SessionId::new(),
        policy_id: "tls".into(),
        policy_revision: 1,
        host: "service.example".into(),
        port,
        protocol: ServiceProtocol::Https,
        route: gatehouse_wire::TunnelRoute::Orchestrator,
        expires_at_unix_ms: u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
            + 30_000,
    };
    gateway.install(controller, grant.clone()).await.unwrap();
    (Arc::new(gateway), controller, grant)
}

fn client(lease: &ProxyLease, ca: &CertificateAuthority) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .add_root_certificate(reqwest::Certificate::from_pem(ca.trust_pem().as_bytes()).unwrap())
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap()
}

#[tokio::test]
async fn authenticated_connect_intercepts_tls_and_verifies_separate_upstream_ca() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let upstream_ca = CertificateAuthority::generate().unwrap();
    let acceptor = TlsAcceptor::from(upstream_ca.server_config("service.example").unwrap());
    let (gateway, controller, grant) = setup(port, Some(&upstream_ca)).await;
    let interception_ca = CertificateAuthority::generate().unwrap();
    let lease = ProxyLease::bind(gateway, controller, &grant.id, &interception_ca)
        .await
        .unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = acceptor.accept(stream).await.unwrap();
        let request = read_request(&mut stream).await.unwrap();
        assert_eq!(request.target, "/v1/test");
        assert_eq!(
            request.headers.get("authorization").map(String::as_str),
            Some("Bearer example-token")
        );
        assert!(!request.headers.contains_key("proxy-authorization"));
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await.unwrap();
    });
    let response = client(&lease, &interception_ca)
        .get(format!("https://service.example:{port}/v1/test"))
        .bearer_auth("example-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "{}");
    server.await.unwrap();
}

#[tokio::test]
async fn interception_does_not_implicitly_trust_its_ca_for_upstream() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let interception_ca = CertificateAuthority::generate().unwrap();
    let acceptor = TlsAcceptor::from(interception_ca.server_config("service.example").unwrap());
    let (gateway, controller, grant) = setup(port, None).await;
    let lease = ProxyLease::bind(gateway, controller, &grant.id, &interception_ca)
        .await
        .unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        assert!(acceptor.accept(stream).await.is_err());
    });
    assert_eq!(
        client(&lease, &interception_ca)
            .get(format!("https://service.example:{port}/"))
            .send()
            .await
            .unwrap()
            .status(),
        502
    );
    server.await.unwrap();
}

#[tokio::test]
async fn proxy_auth_authority_and_revocation_are_enforced() {
    let (gateway, controller, grant) = setup(443, None).await;
    let ca = CertificateAuthority::generate().unwrap();
    let lease = ProxyLease::bind(gateway.clone(), controller, &grant.id, &ca)
        .await
        .unwrap();
    let mut unauthenticated = TcpStream::connect(lease.address()).await.unwrap();
    unauthenticated
        .write_all(b"CONNECT service.example:443 HTTP/1.1\r\nHost: service.example:443\r\n\r\n")
        .await
        .unwrap();
    let mut response = Vec::new();
    unauthenticated.read_to_end(&mut response).await.unwrap();
    assert!(response.starts_with(b"HTTP/1.1 407"));
    let credential = STANDARD.encode(format!("session:{}", lease.password()));
    let mut wrong = TcpStream::connect(lease.address()).await.unwrap();
    wrong.write_all(format!("CONNECT other.example:443 HTTP/1.1\r\nHost: other.example:443\r\nProxy-Authorization: Basic {credential}\r\n\r\n").as_bytes()).await.unwrap();
    assert_eq!(wrong.read(&mut [0]).await.unwrap(), 0);
    let mut idle = TcpStream::connect(lease.address()).await.unwrap();
    gateway.revoke(controller, &grant.id).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(1), idle.read(&mut [0]))
        .await
        .unwrap();
    assert!(
        matches!(closed, Ok(0))
            || closed.is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset)
    );
}

#[tokio::test]
async fn framing_rejects_smuggling_and_oversized_bodies() {
    for raw in [
        "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\nContent-Length: 1\r\n\r\n",
        "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n",
        "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1048577\r\n\r\n",
        "CONNECT a:443 HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\nx",
    ] {
        let mut bytes = raw.as_bytes();
        assert!(read_request(&mut bytes).await.is_err());
    }
}

#[tokio::test]
async fn streaming_responses_are_rejected_without_waiting_for_the_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let upstream_ca = CertificateAuthority::generate().unwrap();
    let acceptor = TlsAcceptor::from(upstream_ca.server_config("service.example").unwrap());
    let (gateway, controller, grant) = setup(port, Some(&upstream_ca)).await;
    let ca = CertificateAuthority::generate().unwrap();
    let lease = ProxyLease::bind(gateway, controller, &grant.id, &ca)
        .await
        .unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = acceptor.accept(stream).await.unwrap();
        read_request(&mut stream).await.unwrap();
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        client(&lease, &ca)
            .get(format!("https://service.example:{port}/"))
            .send(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.status(), 501);
    server.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn policy_proxy_streams_sse_strips_hop_headers_and_preserves_empty_get() {
    use super::{PolicyProxyConfig, PolicyProxyLease};
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};
    use std::net::{IpAddr, Ipv4Addr};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "stream".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            protocol: ServiceProtocol::Http,
            ports: vec![port],
        }],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy,
        resolver: Arc::new(LocalResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: None,
        test_connect_override: None,
    })
    .await
    .unwrap();

    // Missing proxy auth -> 407.
    let mut unauth = TcpStream::connect(lease.address()).await.unwrap();
    unauth
        .write_all(format!("GET http://service.example:{port}/sse HTTP/1.1\r\nHost: service.example:{port}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut unauth_resp = [0_u8; 256];
    let n = unauth.read(&mut unauth_resp).await.unwrap();
    assert!(
        std::str::from_utf8(&unauth_resp[..n])
            .unwrap()
            .starts_with("HTTP/1.1 407")
    );

    // Upstream checks empty GET (no Transfer-Encoding), stripped Proxy-Authorization + Connection-nominated header,
    // and streams incremental SSE chunks.
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 4096];
        let count = stream.read(&mut buf).await.unwrap();
        let raw = std::str::from_utf8(&buf[..count])
            .unwrap()
            .to_ascii_lowercase();
        assert!(raw.starts_with("get /sse http/1.1"));
        assert!(!raw.contains("proxy-authorization:"));
        assert!(!raw.contains("x-secret-hop:"));
        assert!(!raw.contains("transfer-encoding:"));
        assert!(raw.contains("x-keep: yes"));
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: x-resp-hop\r\nX-Resp-Hop: secret\r\n\r\n",
            )
            .await
            .unwrap();
        stream.write_all(b"e\r\ndata: chunk-1\n\r\n").await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        stream
            .write_all(b"e\r\ndata: chunk-2\n\r\n0\r\n\r\n")
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });

    let http_client = reqwest::Client::builder()
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap();
    let mut resp = http_client
        .get(format!("http://service.example:{port}/sse"))
        .header("Connection", "x-secret-hop")
        .header("X-Secret-Hop", "must-strip")
        .header("X-Keep", "yes")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(resp.headers().get("x-resp-hop").is_none());
    let first = resp.chunk().await.unwrap().unwrap();
    assert_eq!(&first[..], b"data: chunk-1\n");
    let second = resp.chunk().await.unwrap().unwrap();
    assert_eq!(&second[..], b"data: chunk-2\n");
    assert!(resp.chunk().await.unwrap().is_none());
    server.await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn passthrough_validates_multi_segment_client_hello_sni_and_rejects_mismatches() {
    use super::{PolicyProxyConfig, PolicyProxyLease};
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};
    use std::net::{IpAddr, Ipv4Addr};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let upstream_ca = CertificateAuthority::generate().unwrap();
    let acceptor = TlsAcceptor::from(upstream_ca.server_config("service.example").unwrap());

    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "passthrough".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![port],
        }],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy,
        resolver: Arc::new(LocalResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: None,
        test_connect_override: None,
    })
    .await
    .unwrap();

    // 1. Valid TLS passthrough with real reqwest TLS client + SSE response.
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(stream).await.unwrap();
        let mut buf = [0_u8; 4096];
        let _ = tls.read(&mut buf).await.unwrap();
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 11\r\nConnection: close\r\n\r\ndata: tls!\n").await.unwrap();
    });
    let tls_client = reqwest::Client::builder()
        .add_root_certificate(
            reqwest::Certificate::from_pem(upstream_ca.trust_pem().as_bytes()).unwrap(),
        )
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap();
    let body = tls_client
        .get(format!("https://service.example:{port}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "data: tls!\n");
    server.await.unwrap();

    // 2. Multi-segment (> 1,500 byte) synthetic TLS 1.3 ClientHello passes SNI verification and replays verbatim.
    let raw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let raw_port = raw_listener.local_addr().unwrap().port();
    let raw_policy = PolicyEvaluator::new(NetworkPolicy {
        id: "raw-pt".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![raw_port],
        }],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let raw_lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy: raw_policy,
        resolver: Arc::new(LocalResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: None,
        test_connect_override: None,
    })
    .await
    .unwrap();

    let multi_record_hello = build_multi_record_client_hello("service.example", 2_000);
    assert!(multi_record_hello.len() > 2_000);
    let expected_replay = multi_record_hello.clone();
    let raw_server = tokio::spawn(async move {
        let (mut up, _) = raw_listener.accept().await.unwrap();
        let mut received = vec![0_u8; expected_replay.len()];
        up.read_exact(&mut received).await.unwrap();
        assert_eq!(received, expected_replay);
        up.write_all(b"OK").await.unwrap();
    });
    let cred = STANDARD.encode(format!("session:{}", raw_lease.password()));
    let mut conn = TcpStream::connect(raw_lease.address()).await.unwrap();
    conn.write_all(
        format!(
            "CONNECT service.example:{raw_port} HTTP/1.1\r\nHost: service.example:{raw_port}\r\nProxy-Authorization: Basic {cred}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut head = [0_u8; 128];
    let n = conn.read(&mut head).await.unwrap();
    assert!(
        std::str::from_utf8(&head[..n])
            .unwrap()
            .starts_with("HTTP/1.1 200")
    );
    conn.write_all(&multi_record_hello).await.unwrap();
    let mut reply = [0_u8; 2];
    conn.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"OK");
    raw_server.await.unwrap();

    // 3. SNI mismatch, non-TLS payload on HTTPS CONNECT, and SNI on IP literal all close cleanly without dialing upstream.
    for (target, payload) in [
        (
            format!("service.example:{raw_port}"),
            build_multi_record_client_hello("evil.example", 64),
        ),
        (
            format!("service.example:{raw_port}"),
            b"GET / HTTP/1.1\r\nHost: service.example\r\n\r\n".to_vec(),
        ),
        (
            format!("127.0.0.1:{raw_port}"),
            build_multi_record_client_hello("service.example", 64),
        ),
    ] {
        let mut bad = TcpStream::connect(raw_lease.address()).await.unwrap();
        bad.write_all(
            format!(
                "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {cred}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut h = [0_u8; 128];
        let _ = bad.read(&mut h).await.unwrap();
        let _ = bad.write_all(&payload).await;
        let mut out = [0_u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(2), bad.read(&mut out))
            .await
            .unwrap();
        assert!(matches!(read, Ok(0)) || read.is_err());
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn intercept_enforces_allow_once_single_request_and_post_allow_session_dns_rebinding() {
    use super::{PolicyProxyConfig, PolicyProxyLease};
    use crate::{NetworkPromptBroker, PromptBrokerConfig};
    use gatehouse_wire::{ApprovalDecision, HarnessEvent, NetworkPolicyMode, TlsInspection};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Mutex;
    use tokio::sync::mpsc;

    struct SwitchableResolver(Arc<Mutex<Vec<IpAddr>>>);
    #[async_trait]
    impl Resolver for SwitchableResolver {
        async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, NetworkError> {
            Ok(self.0.lock().unwrap().clone())
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_ca = CertificateAuthority::generate().unwrap();
    let interception_ca = Arc::new(CertificateAuthority::generate().unwrap());
    let acceptor = TlsAcceptor::from(upstream_ca.server_config("rebind.example").unwrap());

    let dns_ips = Arc::new(Mutex::new(vec!["93.184.216.34".parse::<IpAddr>().unwrap()]));
    let (ev_tx, mut ev_rx) = mpsc::channel(32);
    let (broker, handle) = NetworkPromptBroker::new(PromptBrokerConfig {
        policy_id: "prompt-tls".into(),
        policy_revision: 1,
        policy_label: Some("Prompt TLS".into()),
        prompt_timeout: Duration::from_secs(5),
        events: ev_tx,
        latest_turn: Arc::new(Mutex::new(None)),
    });
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "prompt-tls".into(),
        revision: 1,
        mode: NetworkPolicyMode::Prompt,
        tls: TlsInspection::Intercept,
        allow: vec![],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy,
        resolver: Arc::new(SwitchableResolver(Arc::clone(&dns_ips))),
        upstream_roots: vec![
            reqwest::Certificate::from_pem(upstream_ca.trust_pem().as_bytes()).unwrap(),
        ],
        prompt_broker: Some(broker),
        ca: Some(Arc::clone(&interception_ca)),
        test_connect_override: Some(upstream_addr),
    })
    .await
    .unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(stream).await.unwrap();
            let mut buf = [0_u8; 4096];
            let _ = tls.read(&mut buf).await.unwrap();
            tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        }
    });

    let client = reqwest::Client::builder()
        .add_root_certificate(
            reqwest::Certificate::from_pem(interception_ca.trust_pem().as_bytes()).unwrap(),
        )
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap();

    // 1. Pre-ready prompt request returns 403 immediately (no startup deadlock).
    let pre_ready = client.get("https://rebind.example:443/pre").send().await;
    assert!(pre_ready.is_err());

    // 2. Mark ready -> AllowOnce permits exactly one request; a second request on the same tunnel is blocked.
    handle.mark_ready();
    let req1 = tokio::spawn({
        let client = client.clone();
        async move { client.get("https://rebind.example:443/one").send().await }
    });
    let HarnessEvent::NetworkPromptRequested { request_id, .. } = ev_rx.recv().await.unwrap()
    else {
        panic!("expected prompt");
    };
    handle
        .respond(request_id, ApprovalDecision::AllowOnce)
        .unwrap();
    let resp1 = req1.await.unwrap().unwrap();
    assert_eq!(resp1.status(), 200);
    assert_eq!(resp1.text().await.unwrap(), "ok");
    let _ = ev_rx.recv().await.unwrap();

    // 3. Second request re-prompts; approve with AllowSession.
    let req2 = tokio::spawn({
        let client = client.clone();
        async move { client.get("https://rebind.example:443/two").send().await }
    });
    let HarnessEvent::NetworkPromptRequested {
        request_id: id2, ..
    } = ev_rx.recv().await.unwrap()
    else {
        panic!("expected second prompt");
    };
    handle.respond(id2, ApprovalDecision::AllowSession).unwrap();
    let resp2 = req2.await.unwrap().unwrap();
    assert_eq!(resp2.status(), 200);
    let _ = ev_rx.recv().await.unwrap();
    server.await.unwrap();

    // 4. DNS rebinding to 127.0.0.1 AFTER AllowSession is DENIED immediately on a fresh connection without prompting!
    *dns_ips.lock().unwrap() = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
    let fresh_client = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .add_root_certificate(
            reqwest::Certificate::from_pem(interception_ca.trust_pem().as_bytes()).unwrap(),
        )
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap();
    let rebound = fresh_client
        .get("https://rebind.example:443/rebind")
        .send()
        .await;
    assert!(rebound.is_err());
    assert!(ev_rx.try_recv().is_err());
}

fn build_multi_record_client_hello(sni: &str, padding_len: usize) -> Vec<u8> {
    // Build SNI extension (0x0000) + padding extension (0x0015) so ClientHello exceeds 1,500 bytes.
    let sni_bytes = sni.as_bytes();
    let mut sni_ext = Vec::new();
    let list_len = u16::try_from(3 + sni_bytes.len()).unwrap();
    sni_ext.extend_from_slice(&list_len.to_be_bytes());
    sni_ext.push(0x00); // host_name
    sni_ext.extend_from_slice(&u16::try_from(sni_bytes.len()).unwrap().to_be_bytes());
    sni_ext.extend_from_slice(sni_bytes);

    let mut exts = Vec::new();
    // Extension 0x0000 (SNI)
    exts.extend_from_slice(&0x0000_u16.to_be_bytes());
    exts.extend_from_slice(&u16::try_from(sni_ext.len()).unwrap().to_be_bytes());
    exts.extend_from_slice(&sni_ext);
    // Extension 0x0015 (Padding)
    exts.extend_from_slice(&0x0015_u16.to_be_bytes());
    exts.extend_from_slice(&u16::try_from(padding_len).unwrap().to_be_bytes());
    exts.resize(exts.len() + padding_len, 0x00);

    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
    body.extend_from_slice(&[0xab; 32]); // random
    body.push(0); // session_id len
    body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]); // cipher suites
    body.extend_from_slice(&[0x01, 0x00]); // compression methods
    body.extend_from_slice(&u16::try_from(exts.len()).unwrap().to_be_bytes());
    body.extend_from_slice(&exts);

    let mut handshake = Vec::new();
    handshake.push(0x01); // ClientHello
    let len = body.len();
    handshake.push(u8::try_from((len >> 16) & 0xff).unwrap());
    handshake.push(u8::try_from((len >> 8) & 0xff).unwrap());
    handshake.push(u8::try_from(len & 0xff).unwrap());
    handshake.extend_from_slice(&body);

    // Split across two TLS Handshake records (first 600 bytes, rest in second record).
    let split = 600.min(handshake.len());
    let mut records = Vec::new();
    for chunk in [&handshake[..split], &handshake[split..]] {
        if chunk.is_empty() {
            continue;
        }
        records.push(0x16); // Handshake
        records.extend_from_slice(&[0x03, 0x01]); // TLS 1.0 record layer
        records.extend_from_slice(&u16::try_from(chunk.len()).unwrap().to_be_bytes());
        records.extend_from_slice(chunk);
    }
    records
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn post_with_content_length_and_chunked_bodies_stream_through_http_and_intercept() {
    use super::policy_server::PolicyProxyConfig;
    use super::{PolicyProxyLease, parse_upstream_roots};
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};
    use http_body_util::{BodyExt, Full};
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use std::convert::Infallible;
    use std::net::Ipv4Addr;

    // 1. Plain HTTP upstream echoing POST body bytes.
    let plain_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain_port = plain_listener.local_addr().unwrap().port();
    let plain_upstream = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = plain_listener.accept().await.unwrap();
            let service = service_fn(|req: http::Request<hyper::body::Incoming>| async move {
                assert_eq!(req.method(), http::Method::POST);
                let bytes = req.into_body().collect().await.unwrap().to_bytes();
                Ok::<_, Infallible>(http::Response::new(Full::new(bytes)))
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        }
    });

    // 2. HTTPS upstream echoing POST body bytes behind an operator-trusted CA.
    let upstream_ca = CertificateAuthority::generate().unwrap();
    let upstream_tls = TlsAcceptor::from(upstream_ca.server_config("api.example").unwrap());
    let tls_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_port = tls_listener.local_addr().unwrap().port();
    let tls_upstream = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = tls_listener.accept().await.unwrap();
            let tls = upstream_tls.accept(stream).await.unwrap();
            let service = service_fn(|req: http::Request<hyper::body::Incoming>| async move {
                assert_eq!(req.method(), http::Method::POST);
                let bytes = req.into_body().collect().await.unwrap().to_bytes();
                Ok::<_, Infallible>(http::Response::new(Full::new(bytes)))
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(tls), service)
                .await;
        }
    });

    let interception_ca = Arc::new(CertificateAuthority::generate().unwrap());
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "post-test".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Intercept,
        allow: vec![
            NetworkRule {
                destination: DestinationPattern::Ip {
                    address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                },
                protocol: ServiceProtocol::Http,
                ports: vec![plain_port],
            },
            NetworkRule {
                destination: DestinationPattern::Ip {
                    address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                },
                protocol: ServiceProtocol::Https,
                ports: vec![tls_port],
            },
        ],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy,
        resolver: Arc::new(LocalResolver),
        upstream_roots: parse_upstream_roots(&[upstream_ca.trust_pem().into_bytes()]).unwrap(),
        prompt_broker: None,
        ca: Some(Arc::clone(&interception_ca)),
        test_connect_override: None,
    })
    .await
    .unwrap();

    let client = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .add_root_certificate(
            reqwest::Certificate::from_pem(interception_ca.trust_pem().as_bytes()).unwrap(),
        )
        .proxy(
            reqwest::Proxy::all(format!("http://{}", lease.address()))
                .unwrap()
                .basic_auth(lease.username(), lease.password()),
        )
        .build()
        .unwrap();

    // Sized Content-Length POST over HTTP and intercepted HTTPS.
    for url in [
        format!("http://api.example:{plain_port}/v1/messages"),
        format!("https://api.example:{tls_port}/v1/messages"),
    ] {
        let resp = client
            .post(&url)
            .body("sized-json-payload")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.text().await.unwrap(), "sized-json-payload");
    }

    // Chunked streaming POST over HTTP and intercepted HTTPS.
    for url in [
        format!("http://api.example:{plain_port}/v1/stream"),
        format!("https://api.example:{tls_port}/v1/stream"),
    ] {
        let chunks = futures_util::stream::iter([
            Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"chunk-1:")),
            Ok(bytes::Bytes::from_static(b"chunk-2")),
        ]);
        let resp = client
            .post(&url)
            .body(reqwest::Body::wrap_stream(chunks))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.text().await.unwrap(), "chunk-1:chunk-2");
    }

    // Nested CONNECT inside an intercepted TLS tunnel is rejected with 405.
    let mut raw = TcpStream::connect(lease.address()).await.unwrap();
    let auth = STANDARD.encode(format!("{}:{}", lease.username(), lease.password()));
    raw.write_all(
        format!(
            "CONNECT api.example:{tls_port} HTTP/1.1\r\nHost: api.example:{tls_port}\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut head = [0_u8; 256];
    let n = raw.read(&mut head).await.unwrap();
    assert!(std::str::from_utf8(&head[..n]).unwrap().contains("200"));
    let mut roots = tokio_rustls::rustls::RootCertStore::empty();
    roots.add(interception_ca.trust_der()).unwrap();
    let tls_cfg = Arc::new(
        tokio_rustls::rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let connector = tokio_rustls::TlsConnector::from(tls_cfg);
    let mut tls = connector
        .connect(
            tokio_rustls::rustls::pki_types::ServerName::try_from("api.example").unwrap(),
            raw,
        )
        .await
        .unwrap();
    tls.write_all(b"CONNECT inner.example:443 HTTP/1.1\r\nHost: inner.example:443\r\n\r\n")
        .await
        .unwrap();
    let mut nested_resp = [0_u8; 256];
    let n = tls.read(&mut nested_resp).await.unwrap();
    assert!(
        std::str::from_utf8(&nested_resp[..n])
            .unwrap()
            .starts_with("HTTP/1.1 405")
    );

    plain_upstream.await.unwrap();
    tls_upstream.await.unwrap();
}

#[tokio::test]
async fn connect_tunnels_consume_connection_cap_and_shutdown_cancels_stalled_intercept_handshake() {
    use super::PolicyProxyLease;
    use super::policy_server::{MAX_PROXY_CONNECTIONS, PolicyProxyConfig};
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};
    use std::net::Ipv4Addr;

    let interception_ca = Arc::new(CertificateAuthority::generate().unwrap());
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "cap-test".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Intercept,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
        }],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy,
        resolver: Arc::new(LocalResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: Some(Arc::clone(&interception_ca)),
        test_connect_override: None,
    })
    .await
    .unwrap();
    let auth = STANDARD.encode(format!("{}:{}", lease.username(), lease.password()));
    let connect_req = format!(
        "CONNECT stalled.example:443 HTTP/1.1\r\nHost: stalled.example:443\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
    );

    // Hold all MAX_PROXY_CONNECTIONS slots open via upgraded CONNECT tunnels.
    let mut tunnels = Vec::with_capacity(MAX_PROXY_CONNECTIONS);
    for _ in 0..MAX_PROXY_CONNECTIONS {
        let mut s = TcpStream::connect(lease.address()).await.unwrap();
        s.write_all(connect_req.as_bytes()).await.unwrap();
        let mut buf = [0_u8; 128];
        let n = s.read(&mut buf).await.unwrap();
        assert!(std::str::from_utf8(&buf[..n]).unwrap().contains("200"));
        tunnels.push(s);
    }

    // The 65th connection cannot obtain a slot while all 64 CONNECT tunnels remain active.
    let mut overflow = TcpStream::connect(lease.address()).await.unwrap();
    let _ = overflow.write_all(connect_req.as_bytes()).await;
    let mut buf = [0_u8; 128];
    let overflow_read = tokio::time::timeout(Duration::from_millis(500), overflow.read(&mut buf))
        .await
        .expect("65th connection must be closed promptly at connection cap");
    assert!(
        matches!(overflow_read, Ok(0) | Err(_)),
        "65th connection must be dropped without receiving a response"
    );

    // Dropping the lease immediately cancels stalled intercept TLS handshakes (< 1s vs 5s timeout).
    let mut stalled = tunnels.pop().unwrap();
    drop(lease);
    let closed = tokio::time::timeout(Duration::from_secs(1), stalled.read(&mut buf))
        .await
        .expect("shutdown must cancel stalled intercept TLS handshake promptly");
    assert!(matches!(closed, Ok(0) | Err(_)));
}
