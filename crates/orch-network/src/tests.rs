use crate::{HttpRequest, NetworkError, PolicyEvaluator, Resolver, ServiceGateway};
use async_trait::async_trait;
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
    net::TcpListener,
};

struct FixedResolver(Vec<IpAddr>);
#[async_trait]
impl Resolver for FixedResolver {
    async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, NetworkError> {
        Ok(self.0.clone())
    }
}

fn rule(destination: DestinationPattern, port: u16, protocol: ServiceProtocol) -> NetworkRule {
    NetworkRule {
        destination,
        ports: vec![port],
        protocol,
    }
}
fn policy(allow: Vec<NetworkRule>, deny: Vec<NetworkRule>) -> PolicyEvaluator {
    PolicyEvaluator::new(NetworkPolicy {
        id: "egress".into(),
        revision: 1,
        mode: gatehouse_wire::NetworkPolicyMode::DefaultDeny,
        tls: gatehouse_wire::TlsInspection::Passthrough,
        allow,
        deny,
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap()
}
fn host(name: &str) -> DestinationPattern {
    DestinationPattern::Host { name: name.into() }
}
fn ip(address: &str) -> DestinationPattern {
    DestinationPattern::Ip {
        address: address.parse().unwrap(),
    }
}
fn grant(port: u16, protocol: ServiceProtocol) -> ServiceGrant {
    ServiceGrant {
        id: "service".into(),
        owner_id: ActorId::new(),
        session_id: SessionId::new(),
        policy_id: "egress".into(),
        policy_revision: 1,
        host: "service.example".into(),
        port,
        protocol,
        route: gatehouse_wire::TunnelRoute::Orchestrator,
        expires_at_unix_ms: u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
            + 10_000,
    }
}

#[test]
fn dns_answers_enforce_denies_and_rebinding_protection() {
    let evaluator = policy(
        vec![rule(host("service.example"), 443, ServiceProtocol::Https)],
        vec![rule(
            DestinationPattern::Cidr {
                address: "203.0.113.0".parse().unwrap(),
                prefix: 24,
            },
            443,
            ServiceProtocol::Https,
        )],
    );
    assert!(
        evaluator
            .ensure_allowed(
                "service.example",
                &["8.8.8.8".parse().unwrap()],
                443,
                ServiceProtocol::Https
            )
            .is_ok()
    );
    for address in [
        "127.0.0.1",
        "::ffff:127.0.0.1",
        "169.254.169.254",
        "203.0.113.8",
        "fd00::1",
    ] {
        assert!(
            evaluator
                .ensure_allowed(
                    "service.example",
                    &["8.8.8.8".parse().unwrap(), address.parse().unwrap()],
                    443,
                    ServiceProtocol::Https
                )
                .is_err()
        );
    }
    assert!(
        evaluator
            .ensure_allowed(
                "service.example",
                &["8.8.8.8".parse().unwrap()],
                80,
                ServiceProtocol::Https
            )
            .is_err()
    );
}

#[test]
fn subdomain_patterns_require_a_label_boundary_and_deny_wins() {
    let evaluator = policy(
        vec![rule(
            DestinationPattern::Subdomains {
                suffix: "example.com".into(),
            },
            22,
            ServiceProtocol::Tcp,
        )],
        vec![rule(host("blocked.example.com"), 22, ServiceProtocol::Tcp)],
    );
    for hostname in ["example.com", "badexample.com", "blocked.example.com"] {
        assert!(
            evaluator
                .ensure_allowed(
                    hostname,
                    &["8.8.8.8".parse().unwrap()],
                    22,
                    ServiceProtocol::Tcp
                )
                .is_err()
        );
    }
    assert!(
        evaluator
            .ensure_allowed(
                "ok.example.com",
                &["8.8.8.8".parse().unwrap()],
                22,
                ServiceProtocol::Tcp
            )
            .is_ok()
    );
}

#[tokio::test]
async fn tcp_grants_pin_dns_enforce_owner_and_revoke_live_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let controller = ActorId::new();
    let gateway = ServiceGateway::new(
        controller,
        policy(
            vec![rule(ip("127.0.0.1"), port, ServiceProtocol::Tcp)],
            vec![],
        ),
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let grant = grant(port, ServiceProtocol::Tcp);
    assert!(
        gateway
            .install(ActorId::new(), grant.clone())
            .await
            .is_err()
    );
    gateway.install(controller, grant.clone()).await.unwrap();
    assert!(
        gateway
            .connect(ActorId::new(), grant.session_id, &grant.id)
            .await
            .is_err()
    );
    assert!(
        gateway
            .connect(grant.owner_id, SessionId::new(), &grant.id)
            .await
            .is_err()
    );
    let mut stream = gateway
        .connect(grant.owner_id, grant.session_id, &grant.id)
        .await
        .unwrap();
    let (mut upstream, _) = listener.accept().await.unwrap();
    stream.write_all(b"ping").await.unwrap();
    let mut buffer = [0; 4];
    upstream.read_exact(&mut buffer).await.unwrap();
    assert_eq!(&buffer, b"ping");
    gateway.revoke(controller, &grant.id).await.unwrap();
    let read = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read, 0);
    assert!(
        gateway
            .connect(grant.owner_id, grant.session_id, &grant.id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn expiry_closes_an_established_tunnel() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let controller = ActorId::new();
    let gateway = ServiceGateway::new(
        controller,
        policy(
            vec![rule(ip("127.0.0.1"), port, ServiceProtocol::Tcp)],
            vec![],
        ),
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let mut grant = grant(port, ServiceProtocol::Tcp);
    grant.expires_at_unix_ms -= 9_800;
    gateway.install(controller, grant.clone()).await.unwrap();
    let mut stream = gateway
        .connect(grant.owner_id, grant.session_id, &grant.id)
        .await
        .unwrap();
    let (_upstream, _) = listener.accept().await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn http_gateway_pins_resolution_and_does_not_follow_redirects() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let controller = ActorId::new();
    let gateway = ServiceGateway::new(
        controller,
        policy(
            vec![rule(ip("127.0.0.1"), port, ServiceProtocol::Http)],
            vec![],
        ),
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let grant = grant(port, ServiceProtocol::Http);
    gateway.install(controller, grant.clone()).await.unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        let count = stream.read(&mut buffer).await.unwrap();
        let request = std::str::from_utf8(&buffer[..count]).unwrap();
        assert!(request.starts_with("GET /hello HTTP/1.1"));
        assert!(request.contains("host: service.example:"));
        stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
    });
    let response = gateway
        .request(
            grant.owner_id,
            grant.session_id,
            &grant.id,
            HttpRequest {
                method: "GET".into(),
                path: "/hello".into(),
                content_type: None,
                body: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(response.status, 302);
    assert_eq!(response.body, b"ok");
    server.await.unwrap();
}

#[tokio::test]
async fn https_never_downgrades_to_plaintext() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let controller = ActorId::new();
    let gateway = ServiceGateway::new(
        controller,
        policy(
            vec![rule(ip("127.0.0.1"), port, ServiceProtocol::Https)],
            vec![],
        ),
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let grant = grant(port, ServiceProtocol::Https);
    gateway.install(controller, grant.clone()).await.unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        assert!(stream.read(&mut buffer).await.unwrap() > 0);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    });
    assert!(
        gateway
            .request(
                grant.owner_id,
                grant.session_id,
                &grant.id,
                HttpRequest {
                    method: "GET".into(),
                    path: "/".into(),
                    content_type: None,
                    body: vec![]
                }
            )
            .await
            .is_err()
    );
    server.await.unwrap();
}

#[tokio::test]
async fn grant_revision_and_http_authority_changes_are_rejected() {
    let controller = ActorId::new();
    let gateway = ServiceGateway::new(
        controller,
        policy(
            vec![rule(ip("127.0.0.1"), 443, ServiceProtocol::Https)],
            vec![],
        ),
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let mut grant = grant(443, ServiceProtocol::Https);
    grant.policy_revision = 2;
    assert!(gateway.install(controller, grant.clone()).await.is_err());
    grant.policy_revision = 1;
    gateway.install(controller, grant.clone()).await.unwrap();
    for path in [
        "//other.example/path",
        "/\\other.example/path",
        "https://other.example/path",
    ] {
        assert!(
            gateway
                .request(
                    grant.owner_id,
                    grant.session_id,
                    &grant.id,
                    HttpRequest {
                        method: "GET".into(),
                        path: path.into(),
                        content_type: None,
                        body: vec![]
                    }
                )
                .await
                .is_err()
        );
    }
}

#[test]
fn static_destination_matching_does_not_replace_dns_address_checks() {
    let evaluator = policy(
        vec![rule(
            DestinationPattern::Subdomains {
                suffix: "example.com".into(),
            },
            443,
            ServiceProtocol::Https,
        )],
        vec![rule(
            host("private.example.com"),
            443,
            ServiceProtocol::Https,
        )],
    );
    assert!(
        evaluator
            .ensure_destination_allowed("api.example.com", 443, ServiceProtocol::Https)
            .is_ok()
    );
    for host in [
        "example.com",
        "private.example.com",
        "notexample.com",
        "API.example.com",
        "127.0.0.1",
    ] {
        assert!(
            evaluator
                .ensure_destination_allowed(host, 443, ServiceProtocol::Https)
                .is_err()
        );
    }
    assert!(
        evaluator
            .ensure_destination_allowed("api.example.com", 80, ServiceProtocol::Https)
            .is_err()
    );
    assert!(
        evaluator
            .ensure_destination_allowed("api.example.com", 443, ServiceProtocol::Tcp)
            .is_err()
    );
    assert!(
        evaluator
            .ensure_allowed(
                "api.example.com",
                &["127.0.0.1".parse().unwrap()],
                443,
                ServiceProtocol::Https
            )
            .is_err()
    );
    let local = policy(
        vec![rule(ip("127.0.0.1"), 8080, ServiceProtocol::Http)],
        vec![],
    );
    assert!(
        local
            .ensure_destination_allowed("127.0.0.1", 8080, ServiceProtocol::Http)
            .is_ok()
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn three_mode_evaluator_enforces_deny_precedence_and_private_ip_protection() {
    use crate::PolicyDecision;
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};

    let make = |mode, allow, deny| {
        PolicyEvaluator::new(NetworkPolicy {
            id: "modes".into(),
            revision: 1,
            mode,
            tls: TlsInspection::Passthrough,
            allow,
            deny,
            rules: vec![],
            placement: gatehouse_wire::EgressPlacement::Auto,
            socks5_enabled: false,
            websocket_enabled: false,
            upstream_proxy: None,
            audit_mode: gatehouse_wire::EgressAuditMode::Standard,
            upstream_ca_pems: vec![],
        })
        .unwrap()
    };
    let public_v4: IpAddr = "93.184.216.34".parse().unwrap();
    let public_v6: IpAddr = "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap();
    let private_ips = [
        "127.0.0.1",
        "::1",
        "10.0.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "fe80::1",
        "100.64.0.1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
    ];

    // DefaultAllow: unmatched public allowed, deny wins, private/metadata still blocked.
    let default_allow = make(
        NetworkPolicyMode::DefaultAllow,
        vec![],
        vec![rule(host("blocked.example"), 443, ServiceProtocol::Https)],
    );
    assert_eq!(
        default_allow.evaluate("any.example", &[public_v4], 443, ServiceProtocol::Https),
        PolicyDecision::Allow
    );
    assert_eq!(
        default_allow.evaluate("any.example", &[public_v6], 443, ServiceProtocol::Https),
        PolicyDecision::Allow
    );
    assert_eq!(
        default_allow.evaluate("blocked.example", &[public_v4], 443, ServiceProtocol::Https),
        PolicyDecision::Deny
    );
    for addr in private_ips {
        let parsed: IpAddr = addr.parse().unwrap();
        assert_eq!(
            default_allow.evaluate("any.example", &[parsed], 443, ServiceProtocol::Https),
            PolicyDecision::Deny,
            "expected {addr} to be denied in DefaultAllow"
        );
    }
    assert_eq!(
        default_allow.evaluate(
            "any.example",
            &[public_v4, "169.254.169.254".parse().unwrap()],
            443,
            ServiceProtocol::Https
        ),
        PolicyDecision::Deny
    );

    // Explicit IP allow permits a specific private IP even in DefaultAllow / Prompt.
    let explicit_private = make(
        NetworkPolicyMode::DefaultAllow,
        vec![rule(ip("10.0.0.5"), 443, ServiceProtocol::Https)],
        vec![],
    );
    assert_eq!(
        explicit_private.evaluate(
            "internal.example",
            &["10.0.0.5".parse().unwrap()],
            443,
            ServiceProtocol::Https
        ),
        PolicyDecision::Allow
    );

    // Prompt: explicit allow -> Allow, explicit deny -> Deny, private -> Deny, unmatched public -> Prompt.
    let prompt = make(
        NetworkPolicyMode::Prompt,
        vec![rule(host("allowed.example"), 443, ServiceProtocol::Https)],
        vec![rule(host("denied.example"), 443, ServiceProtocol::Https)],
    );
    assert_eq!(
        prompt.evaluate("allowed.example", &[public_v4], 443, ServiceProtocol::Https),
        PolicyDecision::Allow
    );
    assert_eq!(
        prompt.evaluate("denied.example", &[public_v4], 443, ServiceProtocol::Https),
        PolicyDecision::Deny
    );
    assert_eq!(
        prompt.evaluate("unknown.example", &[public_v4], 443, ServiceProtocol::Https),
        PolicyDecision::Prompt
    );
    for addr in private_ips {
        let parsed: IpAddr = addr.parse().unwrap();
        assert_eq!(
            prompt.evaluate("unknown.example", &[parsed], 443, ServiceProtocol::Https),
            PolicyDecision::Deny,
            "expected {addr} to never prompt"
        );
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn service_gateway_connect_tunnel_enforces_scope_rebinding_and_sync_revoke_all() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0_u8; 4];
        socket.read_exact(&mut buf).await.unwrap();
        socket.write_all(&buf).await.unwrap();
        let mut rest = [0_u8; 1];
        let _ = socket.read(&mut rest).await;
    });

    let now_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let controller = ActorId::new();
    let owner = ActorId::new();
    let session = SessionId::new();
    let policy_eval = policy(
        vec![rule(ip("127.0.0.1"), port, ServiceProtocol::Http)],
        vec![],
    );
    let gateway = ServiceGateway::new(
        controller,
        policy_eval,
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    let grant = ServiceGrant {
        id: "svc-http".into(),
        owner_id: owner,
        session_id: session,
        policy_id: "egress".into(),
        policy_revision: 1,
        host: "127.0.0.1".into(),
        port,
        protocol: ServiceProtocol::Http,
        route: gatehouse_wire::TunnelRoute::Orchestrator,
        expires_at_unix_ms: now_ms + 60_000,
    };
    gateway.install(controller, grant.clone()).await.unwrap();

    // Wrong owner, session, policy_id, revision, port, or protocol all fail closed.
    assert!(matches!(
        gateway
            .connect_tunnel(
                ActorId::new(),
                session,
                "svc-http",
                "egress",
                1,
                port,
                ServiceProtocol::Http
            )
            .await,
        Err(NetworkError::Denied)
    ));
    assert!(matches!(
        gateway
            .connect_tunnel(
                owner,
                SessionId::new(),
                "svc-http",
                "egress",
                1,
                port,
                ServiceProtocol::Http
            )
            .await,
        Err(NetworkError::Denied)
    ));
    assert!(matches!(
        gateway
            .connect_tunnel(
                owner,
                session,
                "svc-http",
                "other",
                1,
                port,
                ServiceProtocol::Http
            )
            .await,
        Err(NetworkError::Denied)
    ));
    assert!(matches!(
        gateway
            .connect_tunnel(
                owner,
                session,
                "svc-http",
                "egress",
                2,
                port,
                ServiceProtocol::Http
            )
            .await,
        Err(NetworkError::Denied)
    ));
    assert!(matches!(
        gateway
            .connect_tunnel(
                owner,
                session,
                "svc-http",
                "egress",
                1,
                port + 1,
                ServiceProtocol::Http
            )
            .await,
        Err(NetworkError::Denied)
    ));
    assert!(matches!(
        gateway
            .connect_tunnel(
                owner,
                session,
                "svc-http",
                "egress",
                1,
                port,
                ServiceProtocol::Tcp
            )
            .await,
        Err(NetworkError::Denied)
    ));

    // Exact match connects and relays bytes; synchronous revoke_all closes live stream immediately.
    let mut stream = gateway
        .connect_tunnel(
            owner,
            session,
            "svc-http",
            "egress",
            1,
            port,
            ServiceProtocol::Http,
        )
        .await
        .unwrap();
    stream.write_all(b"ping").await.unwrap();
    let mut reply = [0_u8; 4];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"ping");
    gateway.revoke_all();
    let mut closed = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut closed))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    server.await.unwrap();

    // DNS rebinding to a disallowed private IP fails closed inside connect_tunnel.
    let rebind_policy = policy(
        vec![rule(host("svc.example"), port, ServiceProtocol::Tcp)],
        vec![],
    );
    let rebind_gateway = ServiceGateway::new(
        controller,
        rebind_policy,
        Arc::new(FixedResolver(vec!["127.0.0.1".parse().unwrap()])),
    )
    .unwrap();
    rebind_gateway
        .install(
            controller,
            ServiceGrant {
                id: "rebind".into(),
                owner_id: owner,
                session_id: session,
                policy_id: "egress".into(),
                policy_revision: 1,
                host: "svc.example".into(),
                port,
                protocol: ServiceProtocol::Tcp,
                route: gatehouse_wire::TunnelRoute::Orchestrator,
                expires_at_unix_ms: now_ms + 60_000,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        rebind_gateway
            .connect_tunnel(
                owner,
                session,
                "rebind",
                "egress",
                1,
                port,
                ServiceProtocol::Tcp
            )
            .await,
        Err(NetworkError::Denied)
    ));
}

#[test]
fn policy_evaluator_honors_ordered_egress_rules_and_rejects_l7_scoped_tunnel_rules() {
    use gatehouse_wire::{
        EgressAction, EgressMatch, EgressRule, NetworkPolicyMode, PathPattern, TlsInspection,
    };

    let policy = NetworkPolicy {
        id: "ordered".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        allow: vec![],
        deny: vec![],
        tls: TlsInspection::Intercept,
        rules: vec![
            EgressRule {
                id: "allow-example".into(),
                label: "Allow example".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: host("example.com"),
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
            EgressRule {
                id: "allow-blocked".into(),
                label: "Allow blocked".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: host("blocked.example.com"),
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
            EgressRule {
                id: "deny-blocked".into(),
                label: "Deny blocked".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: host("blocked.example.com"),
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                    methods: vec![],
                    paths: vec![],
                    git_ssh: None,
                },
                action: EgressAction::Deny,
                upstream_ca_pem: None,
                upstream_proxy: None,
            },
            EgressRule {
                id: "scoped-l7".into(),
                label: "Path-scoped".into(),
                enabled: true,
                matcher: EgressMatch {
                    destination: host("scoped.example.com"),
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                    methods: vec![],
                    paths: vec![PathPattern::Prefix {
                        value: "/v1/".into(),
                    }],
                    git_ssh: None,
                },
                action: EgressAction::Allow,
                upstream_ca_pem: None,
                upstream_proxy: None,
            },
        ],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    };
    let eval = PolicyEvaluator::new(policy).unwrap();
    assert!(
        eval.ensure_destination_allowed("example.com", 443, ServiceProtocol::Https)
            .is_ok()
    );
    assert!(
        eval.ensure_destination_allowed("blocked.example.com", 443, ServiceProtocol::Https)
            .is_err()
    );
    assert!(
        eval.ensure_destination_allowed("scoped.example.com", 443, ServiceProtocol::Https)
            .is_err()
    );
}
