use gatehouse_wire::*;
use mochiba_networking::NetworkCatalog;
use mochiba_networking::PreviewRequest;
use mochiba_networking::{NetworkPreview, NetworkService, NetworkValidation};
use mochiba_sessions::{SessionDuplicate, SessionPolicy};
use mochiba_state::{Principal, ServerError};
use orch_control::ControlConnector as _;

pub(crate) fn definition() -> NetworkPolicyDefinition {
    NetworkPolicyDefinition {
        id: "public-api".into(),
        label: "Public API".into(),
        enabled: true,
        mode: NetworkPolicyMode::DefaultDeny,
        allow: vec![NetworkRule {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
        }],
        deny: vec![],
        tls: TlsInspection::Passthrough,
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    }
}
pub(crate) fn tunnel(profile: ProfileId) -> TunnelDefinition {
    TunnelDefinition {
        id: "api".into(),
        label: "API".into(),
        enabled: true,
        host: "api.example.com".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        route: TunnelRoute::Orchestrator,
        policy_id: "public-api".into(),
        policy_revision: 1,
        allowed_profiles: [profile].into(),
    }
}
#[tokio::test]
async fn network_catalog_scopes_reads_and_rejects_non_admin_mutations() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    server
        .put_network_policy(&admin, None, definition())
        .await
        .unwrap();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server
        .put_network_tunnel(&admin, None, tunnel(profile.id))
        .await
        .unwrap();
    profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    profile.tunnel_ids.insert("api".into());
    server
        .put_profile(&admin, Some(1), profile.clone())
        .await
        .unwrap();
    let mut user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    assert_eq!(server.network_policies(&user).await.unwrap().len(), 1);
    assert_eq!(server.network_tunnels(&user).await.unwrap().len(), 1);
    assert!(matches!(
        server
            .put_network_policy(&user, Some(1), definition())
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server.delete_network_tunnel(&user, "api", 1).await,
        Err(ServerError::Forbidden)
    ));
    user.targets.clear();
    assert!(server.network_policies(&user).await.unwrap().is_empty());
    assert!(server.network_tunnels(&user).await.unwrap().is_empty());
    assert!(matches!(
        server.network_policy(&user, "public-api").await,
        Err(ServerError::NotFound)
    ));
    user.targets.insert("local".into());
    profile.enabled = false;
    server.put_profile(&admin, Some(2), profile).await.unwrap();
    assert!(server.network_policies(&user).await.unwrap().is_empty());
}
#[tokio::test]
async fn profile_bindings_pin_policy_and_tunnel_destination_and_fail_closed_at_launch() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    server
        .ensure_profile_network_launch(&profile)
        .await
        .unwrap();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server
        .put_network_policy(&admin, None, definition())
        .await
        .unwrap();
    let mut destination = tunnel(profile.id);
    destination.port = 80;
    assert!(matches!(
        server
            .put_network_tunnel(&admin, None, destination.clone())
            .await,
        Err(ServerError::Forbidden)
    ));
    destination.port = 443;
    server
        .put_network_tunnel(&admin, None, destination.clone())
        .await
        .unwrap();
    profile.tunnel_ids.insert(destination.id.clone());
    assert!(matches!(
        server.put_profile(&admin, Some(1), profile.clone()).await,
        Err(ServerError::Invalid)
    ));
    profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 2,
    };
    assert!(matches!(
        server.put_profile(&admin, Some(1), profile.clone()).await,
        Err(ServerError::Conflict)
    ));
    profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    server
        .put_profile(&admin, Some(1), profile.clone())
        .await
        .unwrap();
    assert!(matches!(
        server.ensure_profile_network_launch(&profile).await,
        Err(ServerError::Unavailable)
    ));
    destination.host = "other.example.com".into();
    assert!(matches!(
        server
            .put_network_tunnel(&admin, Some(1), destination)
            .await,
        Err(ServerError::Conflict)
    ));
    assert!(matches!(
        server.delete_network_policy(&admin, "public-api", 1).await,
        Err(ServerError::Conflict)
    ));
    assert!(matches!(
        server.delete_network_tunnel(&admin, "api", 1).await,
        Err(ServerError::Conflict)
    ));
    let mut narrowed = tunnel(profile.id);
    narrowed.allowed_profiles.clear();
    server
        .put_network_tunnel(&admin, Some(1), narrowed)
        .await
        .unwrap();
    assert!(matches!(
        server.ensure_profile_network_launch(&profile).await,
        Err(ServerError::Forbidden)
    ));
    server
        .put_network_policy(&admin, Some(1), definition())
        .await
        .unwrap();
    assert!(matches!(
        server.ensure_profile_network(&profile).await,
        Err(ServerError::Conflict)
    ));
}
#[tokio::test]
async fn policy_preview_checks_all_addresses_denies_and_protocol_without_dialing() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut policy = definition();
    policy.deny.push(NetworkRule {
        destination: DestinationPattern::Ip {
            address: "8.8.4.4".parse().unwrap(),
        },
        protocol: ServiceProtocol::Https,
        ports: vec![443],
    });
    server
        .put_network_policy(&admin, None, policy)
        .await
        .unwrap();
    for (addresses, port, protocol, expected) in [
        (vec!["8.8.8.8"], 443, ServiceProtocol::Https, true),
        (
            vec!["8.8.8.8", "8.8.4.4"],
            443,
            ServiceProtocol::Https,
            false,
        ),
        (vec!["127.0.0.1"], 443, ServiceProtocol::Https, false),
        (vec!["8.8.8.8"], 80, ServiceProtocol::Https, false),
        (vec!["8.8.8.8"], 443, ServiceProtocol::Tcp, false),
    ] {
        let result = server
            .preview_network_policy(
                &admin,
                "public-api",
                PreviewRequest {
                    expected_revision: 1,
                    host: "api.example.com".into(),
                    addresses: addresses
                        .into_iter()
                        .map(|ip| ip.parse().unwrap())
                        .collect(),
                    port,
                    protocol,
                },
            )
            .await
            .unwrap();
        assert_eq!(result.allowed, expected);
    }
    let request = || PreviewRequest {
        expected_revision: 1,
        host: "127.0.0.1".into(),
        addresses: vec!["8.8.8.8".parse().unwrap()],
        port: 443,
        protocol: ServiceProtocol::Https,
    };
    assert!(matches!(
        server
            .preview_network_policy(&admin, "public-api", request())
            .await,
        Err(ServerError::Invalid)
    ));
    let mut invalid = request();
    invalid.expected_revision = 2;
    assert!(matches!(
        server
            .preview_network_policy(&admin, "public-api", invalid)
            .await,
        Err(ServerError::Conflict)
    ));
}
#[tokio::test]
async fn duplicate_profile_extends_tunnel_scope_atomically() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server
        .put_network_policy(&admin, None, definition())
        .await
        .unwrap();
    server
        .put_network_tunnel(&admin, None, tunnel(profile.id))
        .await
        .unwrap();
    profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    profile.tunnel_ids.insert("api".into());
    server
        .put_profile(&admin, Some(1), profile.clone())
        .await
        .unwrap();
    let duplicate = server
        .duplicate_profile(&admin, profile.id, 2, "Copy".into())
        .await
        .unwrap();
    let (_, cloned): (_, mochiba_state::Profile) = server
        .document("profiles", &duplicate.to_string())
        .await
        .unwrap();
    server.ensure_profile_network(&cloned).await.unwrap();
    let grants = server.network_tunnel(&admin, "api").await.unwrap();
    assert_eq!(
        grants.value.allowed_profiles,
        [profile.id, duplicate].into()
    );
    assert!(matches!(
        server
            .duplicate_profile(&admin, profile.id, 1, "Stale".into())
            .await,
        Err(ServerError::Conflict)
    ));
    assert_eq!(
        server.network_tunnel(&admin, "api").await.unwrap().revision,
        grants.revision
    );
}

#[tokio::test]
async fn networking_http_requires_auth_and_revision_and_simulates_without_a_connection() {
    use axum::http::StatusCode;
    use mochiba_testkit::send;
    use serde_json::{Value, json};
    let (_dir, server, _admin, token) = mochiba_testkit::fixture().await;
    let router = mochiba_router::router(server);
    let bearer = format!("Bearer {token}");
    let headers = [("authorization", bearer.as_str())];
    let (status, _, _) = send(
        router.clone(),
        "GET",
        "/api/v1/network/policies",
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let body = json!({"expected_revision":null,"value":definition()});
    let (status, _, _) = send(
        router.clone(),
        "PUT",
        "/api/v1/network/policies/wrong-id",
        &headers,
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, record) = send(
        router.clone(),
        "PUT",
        "/api/v1/network/policies/public-api",
        &headers,
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(record["revision"], 1);
    let (status, _, _) = send(
        router.clone(),
        "PUT",
        "/api/v1/network/policies/public-api",
        &headers,
        body,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status,_,result)=send(router.clone(),"POST","/api/v1/network/policies/public-api/preview",&headers,json!({"expected_revision":1,"host":"api.example.com","addresses":["8.8.8.8"],"port":443,"protocol":"https"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["allowed"], true);
    assert!(result["reason"].as_str().unwrap().contains("simulation"));
    let (status, _, _) = send(
        router.clone(),
        "DELETE",
        "/api/v1/network/policies/public-api",
        &headers,
        json!({"expected_revision":2}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _, _) = send(
        router,
        "DELETE",
        "/api/v1/network/policies/public-api",
        &headers,
        json!({"expected_revision":1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn stale_policy_cannot_prevent_profile_access_narrowing() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server
        .put_network_policy(&admin, None, definition())
        .await
        .unwrap();
    server
        .put_network_tunnel(&admin, None, tunnel(profile.id))
        .await
        .unwrap();
    profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    profile.tunnel_ids.insert("api".into());
    server
        .put_profile(&admin, Some(1), profile.clone())
        .await
        .unwrap();
    let mut policy = definition();
    policy.enabled = false;
    server
        .put_network_policy(&admin, Some(1), policy)
        .await
        .unwrap();
    let mut widened = profile.clone();
    widened.tunnel_ids.clear();
    widened.approval_policies.insert(ApprovalPolicy::FullAccess);
    assert!(server.put_profile(&admin, Some(2), widened).await.is_err());
    profile.tunnel_ids.clear();
    server
        .put_profile(&admin, Some(2), profile.clone())
        .await
        .unwrap();
    profile.enabled = false;
    server
        .put_profile(&admin, Some(3), profile.clone())
        .await
        .unwrap();
    profile.enabled = true;
    assert!(server.put_profile(&admin, Some(4), profile).await.is_err());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn preview_returns_three_mode_decisions_and_admission_gates_machine_capabilities() {
    use mochiba_networking::PreviewDecision;
    use mochiba_sessions::SessionAdmission as _;
    use std::collections::BTreeSet;

    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    // 1. Preview across DefaultDeny, DefaultAllow, and Prompt modes (including private IP denial).
    for (id, mode, expected_unmatched) in [
        (
            "p-deny",
            NetworkPolicyMode::DefaultDeny,
            PreviewDecision::Deny,
        ),
        (
            "p-allow",
            NetworkPolicyMode::DefaultAllow,
            PreviewDecision::Allow,
        ),
        (
            "p-prompt",
            NetworkPolicyMode::Prompt,
            PreviewDecision::Prompt,
        ),
    ] {
        server
            .put_network_policy(
                &admin,
                None,
                NetworkPolicyDefinition {
                    id: id.into(),
                    label: id.into(),
                    enabled: true,
                    mode,
                    allow: vec![NetworkRule {
                        destination: DestinationPattern::Host {
                            name: "allowed.example.com".into(),
                        },
                        protocol: ServiceProtocol::Https,
                        ports: vec![443],
                    }],
                    deny: vec![NetworkRule {
                        destination: DestinationPattern::Host {
                            name: "denied.example.com".into(),
                        },
                        protocol: ServiceProtocol::Https,
                        ports: vec![443],
                    }],
                    tls: TlsInspection::Passthrough,
                    rules: vec![],
                    placement: gatehouse_wire::EgressPlacement::Auto,
                    socks5_enabled: false,
                    websocket_enabled: false,
                    upstream_proxy: None,
                    audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                    upstream_ca_pems: vec![],
                },
            )
            .await
            .unwrap();

        let unmatched = server
            .preview_network_policy(
                &admin,
                id,
                PreviewRequest {
                    expected_revision: 1,
                    host: "other.example.com".into(),
                    addresses: vec!["93.184.216.34".parse().unwrap()],
                    port: 443,
                    protocol: ServiceProtocol::Https,
                },
            )
            .await
            .unwrap();
        assert_eq!(unmatched.decision, expected_unmatched);
        assert_eq!(
            unmatched.allowed,
            expected_unmatched == PreviewDecision::Allow
        );

        // Private/metadata IP is always denied across all three modes.
        let private = server
            .preview_network_policy(
                &admin,
                id,
                PreviewRequest {
                    expected_revision: 1,
                    host: "other.example.com".into(),
                    addresses: vec!["169.254.169.254".parse().unwrap()],
                    port: 443,
                    protocol: ServiceProtocol::Https,
                },
            )
            .await
            .unwrap();
        assert_eq!(private.decision, PreviewDecision::Deny);
        assert!(!private.allowed);
    }

    // 2. Capability-gated admission: missing HttpPolicy/DnsPolicy -> Unavailable; present -> Start { network: Some(...) }.
    let mut fixture = crate::support::Fixture::new().await;
    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            NetworkPolicyDefinition {
                id: "p-prompt".into(),
                label: "Prompt".into(),
                enabled: true,
                mode: NetworkPolicyMode::Prompt,
                allow: vec![],
                deny: vec![],
                tls: TlsInspection::Passthrough,
                rules: vec![],
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: vec![],
            },
        )
        .await
        .unwrap();
    let p_rev = fixture
        .server
        .store
        .get("profiles", &fixture.profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture.profile.runtime.network = NetworkAccess::Policy {
        id: "p-prompt".into(),
        revision: 1,
    };
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev), fixture.profile.clone())
        .await
        .unwrap();

    let plain = fixture.enroll("m-plain").await;
    let capable = fixture.enroll("m-capable").await;
    let (plain_doc, mut plain_machine): (_, mochiba_state::Machine) = fixture
        .server
        .document("machines", &plain.id)
        .await
        .unwrap();
    plain_machine.capabilities = BTreeSet::from([RuntimeCapability::ProcessExecution]);
    plain_machine.capacity = 4;
    plain_machine.last_heartbeat = mochiba_state::now();
    fixture
        .server
        .save(
            "machines",
            &plain.id,
            Some(plain_doc.revision),
            &plain_machine,
        )
        .await
        .unwrap();

    let (cap_doc, mut cap_machine): (_, mochiba_state::Machine) = fixture
        .server
        .document("machines", &capable.id)
        .await
        .unwrap();
    cap_machine.capabilities = BTreeSet::from([
        RuntimeCapability::ProcessExecution,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
    ]);
    cap_machine.capacity = 4;
    cap_machine.last_heartbeat = mochiba_state::now();
    fixture
        .server
        .save(
            "machines",
            &capable.id,
            Some(cap_doc.revision),
            &cap_machine,
        )
        .await
        .unwrap();

    let make_start = |fixture: &crate::support::Fixture, policy_id: &str| {
        let mut envelope = fixture.start();
        envelope.request.options.runtime.network = NetworkAccess::Policy {
            id: policy_id.into(),
            revision: 1,
        };
        envelope
    };

    assert!(matches!(
        fixture
            .server
            .start_session(&fixture.admin, &plain.id, make_start(&fixture, "p-prompt"))
            .await,
        Err(ServerError::Unavailable)
    ));

    fixture
        .server
        .start_session(
            &fixture.admin,
            &capable.id,
            make_start(&fixture, "p-prompt"),
        )
        .await
        .unwrap();
    let (_, assignment): (_, orch_control::ServerMessage) = fixture
        .server
        .document(
            "assignments",
            &format!("{}-00000000000000000001", capable.id),
        )
        .await
        .unwrap();
    let orch_control::ServerMessage::Start { network, .. } = assignment else {
        panic!("expected Start assignment");
    };
    let net_cfg = network.expect("expected resolved SessionNetworkConfig");
    assert_eq!(net_cfg.policy.id, "p-prompt");
    assert_eq!(net_cfg.policy.revision, 1);
    assert_eq!(net_cfg.policy.mode, NetworkPolicyMode::Prompt);
    assert_eq!(net_cfg.grants.len(), 0);

    // 3. Intercept policy requires TlsInterception capability.
    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            NetworkPolicyDefinition {
                id: "p-intercept".into(),
                label: "Intercept".into(),
                enabled: true,
                mode: NetworkPolicyMode::DefaultDeny,
                allow: vec![],
                deny: vec![],
                tls: TlsInspection::Intercept,
                rules: vec![],
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: vec![],
            },
        )
        .await
        .unwrap();
    fixture.profile.runtime.network = NetworkAccess::Policy {
        id: "p-intercept".into(),
        revision: 1,
    };
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev + 1), fixture.profile.clone())
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .server
            .start_session(
                &fixture.admin,
                &capable.id,
                make_start(&fixture, "p-intercept")
            )
            .await,
        Err(ServerError::Unavailable)
    ));

    // 4. Profiles with attached tunnel_ids fail closed when machine lacks ServiceTunnels.
    fixture
        .server
        .put_network_policy(&fixture.admin, None, definition())
        .await
        .unwrap();
    fixture
        .server
        .put_network_tunnel(&fixture.admin, None, tunnel(fixture.profile.id))
        .await
        .unwrap();
    fixture.profile.runtime.network = NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    fixture.profile.tunnel_ids.insert("api".into());
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev + 2), fixture.profile.clone())
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .server
            .start_session(
                &fixture.admin,
                &capable.id,
                make_start(&fixture, "public-api")
            )
            .await,
        Err(ServerError::Unavailable)
    ));

    // 5. A machine advertising ServiceTunnels admits TunnelRoute::Orchestrator and populates grants.
    let tunneled = fixture.enroll("tunneled-worker").await;
    let mut tunneled_hello = tunneled.hello(0);
    if let orch_control::ClientMessage::Hello { heartbeat, .. } = &mut tunneled_hello {
        heartbeat.capabilities.extend([
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
            RuntimeCapability::ServiceTunnels,
        ]);
    }
    let _tunneled_conn = tunneled.connector().connect(tunneled_hello).await.unwrap();
    let tunneled_start = make_start(&fixture, "public-api");
    let tunneled_sid = tunneled_start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &tunneled.id, tunneled_start)
        .await
        .unwrap();
    let (_, tunneled_assign): (_, orch_control::ServerMessage) = fixture
        .server
        .document(
            "assignments",
            &format!("{}-00000000000000000001", tunneled.id),
        )
        .await
        .unwrap();
    let orch_control::ServerMessage::Start {
        network: Some(tunneled_net),
        ..
    } = tunneled_assign
    else {
        panic!("expected Start assignment with network grants");
    };
    assert_eq!(tunneled_net.grants.len(), 1);
    assert_eq!(tunneled_net.grants[0].id, "api");
    assert_eq!(tunneled_net.grants[0].session_id, tunneled_sid);
    assert_eq!(tunneled_net.grants[0].policy_id, "public-api");
    assert_eq!(tunneled_net.grants[0].policy_revision, 1);

    // 6. TunnelRoute::Gatehouse still fails closed even on a ServiceTunnels-capable machine.
    let mut gh_tunnel = tunnel(fixture.profile.id);
    gh_tunnel.id = "gh-api".into();
    gh_tunnel.route = TunnelRoute::Gatehouse;
    fixture
        .server
        .put_network_tunnel(&fixture.admin, None, gh_tunnel)
        .await
        .unwrap();
    fixture.profile.tunnel_ids.insert("gh-api".into());
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev + 3), fixture.profile.clone())
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .server
            .start_session(
                &fixture.admin,
                &tunneled.id,
                make_start(&fixture, "public-api")
            )
            .await,
        Err(ServerError::Unavailable)
    ));
}
