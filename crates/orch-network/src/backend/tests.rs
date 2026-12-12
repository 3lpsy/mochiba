use crate::{
    CertificateAuthority, PolicyEvaluator, ProxyBackend, ProxyLease, ServiceGateway, SystemResolver,
};
use gatehouse_wire::{
    ActorId, DestinationPattern, NetworkPolicy, NetworkRule, RuntimeCapability, ServiceGrant,
    ServiceProtocol, SessionId,
};
use orch_runtime::{BackendKind, ExecutionBackend, LaunchSpec};
use orch_testkit::{ProcessScript, ScriptedBackend};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn wrapper_injects_redacted_proxy_credentials_and_session_public_ca_only() {
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let ca = CertificateAuthority::generate().unwrap();
    let trust = home.join("proxy-ca.pem");
    std::fs::write(&trust, ca.trust_pem()).unwrap();
    let mut permissions = std::fs::metadata(&trust).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&trust, permissions).unwrap();
    let controller = ActorId::new();
    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "proxy".into(),
        revision: 1,
        mode: gatehouse_wire::NetworkPolicyMode::DefaultDeny,
        tls: gatehouse_wire::TlsInspection::Passthrough,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Host {
                name: "service.example".into(),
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
    let gateway =
        Arc::new(ServiceGateway::new(controller, policy, Arc::new(SystemResolver)).unwrap());
    let grant = ServiceGrant {
        id: "endpoint".into(),
        owner_id: ActorId::new(),
        session_id: SessionId::new(),
        policy_id: "proxy".into(),
        policy_revision: 1,
        host: "service.example".into(),
        port: 443,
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
    gateway.install(controller, grant).await.unwrap();
    let lease = ProxyLease::bind(gateway, controller, "endpoint", &ca)
        .await
        .unwrap();
    let password = lease.password().to_owned();
    let inner = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let wrapper = ProxyBackend::new(inner.clone(), lease, &home, &trust, &ca).unwrap();
    let process = wrapper
        .spawn(LaunchSpec::new("harness", &home, &home))
        .await
        .unwrap();
    let specs = inner.specs().await;
    let environment = &specs[0].environment;
    assert!(!format!("{environment:?}").contains(&password));
    let proxy = environment
        .iter()
        .find(|(name, _)| *name == "HTTPS_PROXY")
        .unwrap()
        .1;
    assert!(proxy.is_secret());
    assert!(proxy.expose().contains(&password));
    let trust_env = environment
        .iter()
        .find(|(name, _)| *name == "NODE_EXTRA_CA_CERTS")
        .unwrap()
        .1;
    assert_eq!(trust_env.expose(), trust.to_str().unwrap());
    assert!(
        !std::fs::read_to_string(&trust)
            .unwrap()
            .contains("PRIVATE KEY")
    );
    assert!(
        !wrapper
            .capabilities()
            .contains(&RuntimeCapability::TlsInterception)
    );
    assert!(
        wrapper
            .spawn(LaunchSpec::new("harness", &home, &home))
            .await
            .is_err()
    );
    assert!(
        wrapper
            .ensure_supported(&LaunchSpec::new(
                "harness",
                &home,
                temporary.path().join("other")
            ))
            .is_err()
    );
    process.wait().await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn policy_proxy_backend_strips_proxy_capabilities_and_maps_container_ca_path() {
    use crate::{PolicyProxyBackend, PolicyProxyConfig, PolicyProxyLease};
    use gatehouse_wire::{NetworkPolicyMode, TlsInspection};
    use orch_runtime::{Mount, NetworkPolicy as RuntimeNetworkPolicy};
    use std::net::{IpAddr, Ipv4Addr};
    use std::path::PathBuf;

    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let ca = Arc::new(CertificateAuthority::generate().unwrap());
    let trust = home.join("proxy-ca.pem");
    std::fs::write(&trust, ca.trust_pem()).unwrap();
    let mut permissions = std::fs::metadata(&trust).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&trust, permissions).unwrap();

    let policy = PolicyEvaluator::new(NetworkPolicy {
        id: "egress".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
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
        resolver: Arc::new(SystemResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: Some(Arc::clone(&ca)),
        test_connect_override: None,
    })
    .await
    .unwrap();

    let inner_local = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let wrapped_local = PolicyProxyBackend::new(
        inner_local.clone(),
        lease,
        &home,
        Some((&trust, ca.as_ref())),
    )
    .unwrap();
    let caps = wrapped_local.capabilities();
    assert!(caps.contains(&RuntimeCapability::HttpPolicy));
    assert!(caps.contains(&RuntimeCapability::DnsPolicy));
    assert!(caps.contains(&RuntimeCapability::TlsInterception));
    assert!(!caps.contains(&RuntimeCapability::NetworkIsolation));
    assert!(!caps.contains(&RuntimeCapability::ServiceTunnels));

    let with_tunnels = PolicyProxyBackend::new(
        inner_local.clone(),
        PolicyProxyLease::bind(PolicyProxyConfig {
            bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            policy: PolicyEvaluator::new(NetworkPolicy {
                id: "egress".into(),
                revision: 1,
                mode: NetworkPolicyMode::DefaultDeny,
                tls: TlsInspection::Passthrough,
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
            .unwrap(),
            resolver: Arc::new(SystemResolver),
            upstream_roots: vec![],
            prompt_broker: None,
            ca: None,
            test_connect_override: None,
        })
        .await
        .unwrap(),
        &home,
        None,
    )
    .unwrap()
    .with_service_tunnels();
    assert!(
        with_tunnels
            .capabilities()
            .contains(&RuntimeCapability::ServiceTunnels)
    );
    let mut tunnel_spec = LaunchSpec::new("/bin/true", &home, &home);
    tunnel_spec.network = RuntimeNetworkPolicy::Policy;
    tunnel_spec.required_capabilities.extend([
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::ServiceTunnels,
    ]);
    with_tunnels.ensure_supported(&tunnel_spec).unwrap();

    let mut unsupported = LaunchSpec::new("/bin/true", &home, &home);
    unsupported.network = RuntimeNetworkPolicy::Policy;
    unsupported
        .required_capabilities
        .insert(RuntimeCapability::NetworkIsolation);
    assert!(wrapped_local.ensure_supported(&unsupported).is_err());

    let mut local_spec = LaunchSpec::new("/bin/true", &home, &home);
    local_spec.network = RuntimeNetworkPolicy::Policy;
    local_spec.required_capabilities.extend([
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::TlsInterception,
    ]);
    let process = wrapped_local.spawn(local_spec).await.unwrap();
    let recorded = inner_local.specs().await;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].network, RuntimeNetworkPolicy::Outbound);
    assert!(recorded[0].required_capabilities.is_empty());
    let env_val = |spec: &LaunchSpec, key: &str| {
        spec.environment
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.expose().to_owned())
    };
    assert_eq!(
        env_val(&recorded[0], "SSL_CERT_FILE").as_deref(),
        Some(trust.to_str().unwrap())
    );
    assert!(env_val(&recorded[0], "HTTPS_PROXY").is_some());
    assert_eq!(env_val(&recorded[0], "NO_PROXY").as_deref(), Some(""));
    let _ = process.wait().await.unwrap();

    // Docker wrapper rejects loopback bind address.
    let loopback_lease = PolicyProxyLease::bind(PolicyProxyConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        policy: PolicyEvaluator::new(NetworkPolicy {
            id: "egress".into(),
            revision: 1,
            mode: NetworkPolicyMode::DefaultDeny,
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
        .unwrap(),
        resolver: Arc::new(SystemResolver),
        upstream_roots: vec![],
        prompt_broker: None,
        ca: Some(Arc::clone(&ca)),
        test_connect_override: None,
    })
    .await
    .unwrap();
    let inner_docker = Arc::new(ScriptedBackend::new(
        BackendKind::Docker,
        [ProcessScript::default()],
    ));
    assert!(
        PolicyProxyBackend::new(
            inner_docker.clone(),
            loopback_lease,
            &home,
            Some((&trust, ca.as_ref()))
        )
        .is_err()
    );

    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
        && sock.connect("192.0.2.1:80").is_ok()
        && let Ok(local_ip) = sock.local_addr().map(|a| a.ip())
        && !local_ip.is_loopback()
        && !local_ip.is_unspecified()
        && let Ok(bridge_lease) = PolicyProxyLease::bind(PolicyProxyConfig {
            bind_address: local_ip,
            policy: PolicyEvaluator::new(NetworkPolicy {
                id: "egress".into(),
                revision: 1,
                mode: NetworkPolicyMode::DefaultDeny,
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
            .unwrap(),
            resolver: Arc::new(SystemResolver),
            upstream_roots: vec![],
            prompt_broker: None,
            ca: Some(Arc::clone(&ca)),
            test_connect_override: None,
        })
        .await
    {
        let wrapped_docker = PolicyProxyBackend::new(
            inner_docker.clone(),
            bridge_lease,
            &home,
            Some((&trust, ca.as_ref())),
        )
        .unwrap();
        let mut docker_spec = LaunchSpec::new("/bin/true", "/workspace", "/home/agent");
        docker_spec.network = RuntimeNetworkPolicy::Policy;
        docker_spec.mounts = vec![Mount {
            source: home.clone(),
            target: PathBuf::from("/home/agent"),
            is_read_only: false,
        }];
        docker_spec.required_capabilities.extend([
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
            RuntimeCapability::TlsInterception,
        ]);
        let proc = wrapped_docker.spawn(docker_spec).await.unwrap();
        let recorded = inner_docker.specs().await;
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            env_val(&recorded[0], "SSL_CERT_FILE").as_deref(),
            Some("/home/agent/proxy-ca.pem")
        );
        assert_eq!(
            env_val(&recorded[0], "NODE_EXTRA_CA_CERTS").as_deref(),
            Some("/home/agent/proxy-ca.pem")
        );
        let _ = proc.wait().await.unwrap();
    }
}

fn short_tempdir() -> tempfile::TempDir {
    // Keep Unix socket paths under Linux's 108-byte SUN_LEN when CI sets a long TMPDIR.
    if std::env::temp_dir().as_os_str().len() > 24
        && let Ok(dir) = tempfile::Builder::new().prefix("m-").tempdir_in("/tmp")
    {
        return dir;
    }
    tempfile::Builder::new().prefix("m-").tempdir().unwrap()
}

#[tokio::test]
async fn egress_proxy_backend_injects_ca_placeholders_sigv4_and_gates_git_ssh_by_runtime() {
    use crate::{EgressBackendOptions, EgressProxyBackend, EgressProxyLease};
    use gatehouse_wire::{
        CredentialDeliveryMode, PlaceholderFormat, ResolvedEgressBinding, SessionId,
    };
    use mochiba_egress_engine::{EgressTunnelForwarder, ForwarderConfig, SessionCaBundle};
    use std::net::{IpAddr, Ipv4Addr};

    let dir = short_tempdir();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let session_id = SessionId::new();
    let ca = SessionCaBundle::generate(session_id).unwrap();
    let trust_path = home.join("proxy-ca.pem");
    std::fs::write(&trust_path, ca.public_pem()).unwrap();
    let mut perms = std::fs::metadata(&trust_path).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&trust_path, perms).unwrap();

    let (out_tx, _out_rx) = tokio::sync::mpsc::channel(8);
    let (_in_tx, in_rx) = tokio::sync::mpsc::channel(8);
    let forwarder = EgressTunnelForwarder::start(
        ForwarderConfig {
            session_id,
            bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            socks5_enabled: true,
            ssh_agent_socket_path: Some(home.join("ssh").join("agent.sock")),
            proxy_auth_token: "s:tok".into(),
        },
        out_tx,
        in_rx,
    )
    .await
    .unwrap();

    let inner = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let wrapped = EgressProxyBackend::new(
        inner.clone(),
        EgressProxyLease::Tier2 {
            forwarder,
            auth_token: "s:tok".into(),
        },
        &home,
        Some((&trust_path, ca.public_pem().to_owned())),
        EgressBackendOptions {
            bindings: vec![ResolvedEgressBinding {
                credential_slot: "anthropic_api".into(),
                credential_id: "cred-1".into(),
                credential_version: 1,
                delivery: CredentialDeliveryMode::EgressInjected {
                    placeholder_format: PlaceholderFormat::AnthropicApiKey,
                },
                environment_name: Some("ANTHROPIC_API_KEY".into()),
                placeholder: Some("sk-ant-mochiba-demo".into()),
                extra_env: Vec::new(),
                ssh_public_key: None,
                lease: None,
            }],
            is_aws_sigv4_active: true,
            is_egress_injection_active: true,
            ..Default::default()
        },
    )
    .unwrap();

    let mut spec = LaunchSpec::new("/bin/true", "/workspace", &home);
    spec.network = orch_runtime::NetworkPolicy::Policy;
    spec.required_capabilities.extend([
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::GatehouseEgressTunnel,
        RuntimeCapability::EgressCredentialInjection,
        RuntimeCapability::Socks5Proxy,
        RuntimeCapability::GitSshProxy,
    ]);
    let proc = wrapped.spawn(spec).await.unwrap();
    let recorded = inner.specs().await;
    assert_eq!(recorded.len(), 1);
    let env = &recorded[0];
    let get_env = |name: &str| {
        env.environment
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.expose().to_owned())
    };
    assert_eq!(
        get_env("ANTHROPIC_API_KEY").as_deref(),
        Some("sk-ant-mochiba-demo")
    );
    assert_eq!(
        get_env("AWS_REQUEST_CHECKSUM_CALCULATION").as_deref(),
        Some("when_required")
    );
    assert_eq!(
        get_env("GIT_HTTP_PROXY_AUTHMETHOD").as_deref(),
        Some("basic")
    );
    assert!(get_env("GIT_SSL_CAINFO").is_some());
    assert!(get_env("CARGO_HTTP_CAINFO").is_some());
    assert!(get_env("ALL_PROXY").is_some());
    let _ = proc.wait().await.unwrap();
}
