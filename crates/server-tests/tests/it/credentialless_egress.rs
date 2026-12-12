#![allow(clippy::too_many_lines)]

use crate::support::{Fixture, Runner};
use axum::http::StatusCode;
use gatehouse_vault::{Access, CredentialMetadata, Delivery};
use gatehouse_wire::*;
use mochiba_accounts::{ApiTokens as _, IssueToken, TokenList as _};
use mochiba_egress_engine::{
    PromptDecider as _, PromptDecisionRequest, TunnelFrame, TunnelFrameKind, TunnelProtocol,
};
use mochiba_networking::{NetworkService as _, NetworkValidation as _};
use mochiba_sessions::{
    RevocationTrigger, SessionAdmission as _, SessionPolicy as _, SessionRevocation as _,
};
use mochiba_state::{
    Machine, Principal, ServerError, SessionRecord, egress::GatehousePromptDecider,
};
use orch_control::EgressTunnelFrame;
use orch_runtime::SecretString;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;
use tokio_stream::StreamExt as _;

fn egress_policy(id: &str, placement: EgressPlacement) -> NetworkPolicyDefinition {
    NetworkPolicyDefinition {
        id: id.into(),
        label: "Credentialless Egress".into(),
        enabled: true,
        mode: NetworkPolicyMode::DefaultDeny,
        allow: vec![],
        deny: vec![],
        tls: TlsInspection::Intercept,
        rules: vec![EgressRule {
            id: "gh-api".into(),
            label: "GitHub API".into(),
            enabled: true,
            matcher: EgressMatch {
                destination: DestinationPattern::Host {
                    name: "api.github.com".into(),
                },
                protocol: ServiceProtocol::Https,
                ports: vec![443],
                methods: vec![HttpMethod::Get, HttpMethod::Post],
                paths: vec![PathPattern::Prefix {
                    value: "/repos/".into(),
                }],
                git_ssh: None,
            },
            action: EgressAction::InterceptAndInject {
                injections: vec![InjectionSpec {
                    credential_slot: "github_api".into(),
                    placement: InjectionPlacement::Bearer,
                    placeholder_format: PlaceholderFormat::BearerToken,
                    scrub_response: true,
                }],
            },
            upstream_ca_pem: None,
            upstream_proxy: None,
        }],
        placement,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    }
}

fn admin_access(admin: &Principal) -> Access {
    Access {
        actor_id: admin.actor_id,
        is_admin: admin.is_admin,
    }
}

async fn setup_jit_machine(fixture: &Fixture, name: &str, deployment_id: Option<&str>) -> Runner {
    let runner = fixture.enroll(name).await;
    let (doc, mut machine): (_, Machine) = fixture
        .server
        .document("machines", &runner.id)
        .await
        .unwrap();
    machine.deployment_id = deployment_id.map(str::to_owned);
    machine.capabilities = BTreeSet::from([
        RuntimeCapability::ProcessExecution,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::GatehouseEgressTunnel,
        RuntimeCapability::EgressTelemetry,
    ]);
    machine.capacity = 4;
    machine.last_heartbeat = mochiba_state::now();
    fixture
        .server
        .save("machines", &runner.id, Some(doc.revision), &machine)
        .await
        .unwrap();
    if let Some(dep_id) = deployment_id {
        let lease_id = uuid::Uuid::parse_str(dep_id).unwrap();
        let record = mochiba_state::workers::Record {
            compute_id: uuid::Uuid::now_v7(),
            lease: wire_workers::WorkerLease {
                id: lease_id,
                session_id: None,
                owner: fixture.admin.actor_id,
                profile_id: fixture.profile.id,
                template_id: "jit-tpl".into(),
                machine_id: runner.id.clone(),
                expires_at: mochiba_state::now() + 3600,
                state: wire_workers::WorkerLeaseState::Ready,
            },
            slot: "jit-tpl-0".into(),
            backend_fingerprint: "fp".into(),
            start_deadline: 0,
            enroll_deadline: mochiba_state::now() + 3600,
        };
        fixture
            .server
            .save("worker_leases", dep_id, None, &record)
            .await
            .unwrap();
    }
    runner
}

#[tokio::test]
async fn jit_worker_tier2_zero_secret_admission_and_redeem_denial() {
    let mut fixture = Fixture::new().await;
    let access = admin_access(&fixture.admin);

    // 1. Store an EgressInjection Vault credential and attach it to the profile.
    fixture
        .vault
        .put(
            access,
            CredentialMetadata {
                git: None,
                ai: None,
                id: "gh-secret".into(),
                label: "GitHub Token".into(),
                owner: CredentialOwner::User(fixture.admin.actor_id),
                is_active: true,
                allowed_profiles: vec![fixture.profile.id],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec!["GITHUB_TOKEN".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::EgressInjection,
                    recipient: "egress:github_api".into(),
                }],
            },
            SecretString::new("ghp_real_secret_must_never_reach_jit"),
            None,
        )
        .await
        .unwrap();

    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            egress_policy("ce-auto", EgressPlacement::Auto),
        )
        .await
        .unwrap();
    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            egress_policy("ce-orch-only", EgressPlacement::Orchestrator),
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
        id: "ce-auto".into(),
        revision: 1,
    };
    fixture.profile.secret_bindings = vec![ProfileSecretBinding {
        credential_id: "gh-secret".into(),
        environment_name: "GITHUB_TOKEN".into(),
        harnesses: BTreeSet::from([HarnessKind::Claude]),
        delivery: CredentialDeliveryMode::EgressInjected {
            placeholder_format: PlaceholderFormat::BearerToken,
        },
        credential_slot: Some("github_api".into()),
    }];
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev), fixture.profile.clone())
        .await
        .unwrap();

    let dep_id = uuid::Uuid::now_v7().to_string();
    let jit = setup_jit_machine(&fixture, "jit-worker-1", Some(&dep_id)).await;

    // 2. Admit session onto JIT worker; verify Tier 2 Gatehouse placement and zero worker secrets.
    let mut envelope = fixture.start();
    envelope.request.options.runtime.network = NetworkAccess::Policy {
        id: "ce-auto".into(),
        revision: 1,
    };
    let sid = envelope.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &jit.id, envelope)
        .await
        .unwrap();

    let (_, assignment): (_, orch_control::ServerMessage) = fixture
        .server
        .document("assignments", &format!("{}-00000000000000000001", jit.id))
        .await
        .unwrap();
    let orch_control::ServerMessage::Start {
        credentials,
        network: Some(net),
        ..
    } = assignment
    else {
        panic!("expected Start assignment with network config");
    };
    assert!(
        credentials.is_empty(),
        "JIT worker must receive zero raw leases"
    );
    assert_eq!(net.placement, EgressPlacement::Gatehouse);
    let ca_pem = net
        .gatehouse_session_ca_pem
        .as_deref()
        .expect("public session CA PEM required");
    assert!(ca_pem.contains("BEGIN CERTIFICATE"));
    assert!(!ca_pem.contains("PRIVATE KEY"));
    assert_eq!(net.egress_bindings.len(), 1);
    assert!(net.egress_bindings[0].lease.is_none());
    let placeholder = net.egress_bindings[0]
        .placeholder
        .as_deref()
        .expect("opaque placeholder required");
    assert!(placeholder.starts_with("mochiba_tok_"));
    assert_ne!(placeholder, "ghp_real_secret_must_never_reach_jit");

    let (_, session): (_, SessionRecord) = fixture
        .server
        .document("sessions", &sid.to_string())
        .await
        .unwrap();
    assert_eq!(session.egress_placement, EgressPlacement::Gatehouse);
    assert_eq!(session.egress_credential_ids, vec!["gh-secret".to_owned()]);
    assert!(
        fixture
            .server
            .egress_sessions
            .get_for_machine(sid, &jit.id)
            .is_some()
    );

    // 3. Hard-deny Vault::redeem_for_machine for EgressInjection on JIT workers.
    let lease = fixture
        .vault
        .lease(
            access,
            gatehouse_vault::LeaseRequest {
                credential_id: "gh-secret".into(),
                session_id: sid,
                environment_name: "GITHUB_TOKEN".into(),
                purpose: CredentialPurpose::EgressInjection,
                recipient: "egress:github_api".into(),
                ttl_seconds: 60,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .vault
            .redeem_for_machine(&jit.id, true, &lease)
            .await,
        Err(gatehouse_vault::VaultError::Denied)
    ));
    assert!(matches!(
        fixture.vault.redeem(&jit.id, &lease).await,
        Err(gatehouse_vault::VaultError::Denied)
    ));

    // 4. Explicitly requesting Orchestrator placement on a JIT worker fails closed.
    let (_, machine): (_, Machine) = fixture.server.document("machines", &jit.id).await.unwrap();
    let mut orch_profile = fixture.profile.clone();
    orch_profile.runtime.network = NetworkAccess::Policy {
        id: "ce-orch-only".into(),
        revision: 1,
    };
    assert!(matches!(
        fixture
            .server
            .resolve_session_network_for_machine(
                &orch_profile,
                &machine,
                fixture.admin.actor_id,
                SessionId::new(),
            )
            .await,
        Err(ServerError::Unavailable)
    ));
}

#[tokio::test]
async fn egress_tunnel_enforces_immutable_stream_session_pinning() {
    let fixture = Fixture::new().await;
    let dep_a = uuid::Uuid::now_v7().to_string();
    let dep_b = uuid::Uuid::now_v7().to_string();
    let worker_a = setup_jit_machine(&fixture, "tunnel-a", Some(&dep_a)).await;
    let worker_b = setup_jit_machine(&fixture, "tunnel-b", Some(&dep_b)).await;

    let sid_a = SessionId::new();
    let sid_b = SessionId::new();
    let compiled = mochiba_egress_engine::compile_policy(
        egress_policy("t-pin", EgressPlacement::Gatehouse).resolve(1),
    )
    .unwrap();
    fixture.server.egress_sessions.register_session(
        fixture.admin.actor_id,
        worker_a.id.clone(),
        sid_a,
        compiled.clone(),
        vec![],
        None,
        vec![],
        60,
        None,
    );
    fixture.server.egress_sessions.register_session(
        fixture.admin.actor_id,
        worker_b.id.clone(),
        sid_b,
        compiled,
        vec![],
        None,
        vec![],
        60,
        None,
    );

    // Connect worker_a over mTLS directly to OrchestratorGateway/EgressTunnel.
    let (tx, mut response) = mochiba_gateway::testing::connect_egress_tunnel(
        &fixture.endpoint,
        &fixture.ca,
        &worker_a.tls.client_certificate_pem,
        worker_a
            .tls
            .client_private_key_pem
            .expose_secret()
            .as_bytes(),
    )
    .await
    .unwrap();

    // 1. Opening a stream for another machine's session_id is rejected immediately.
    tx.send(EgressTunnelFrame::from(TunnelFrame {
        stream_id: 2,
        session_id: sid_b.to_string(),
        kind: TunnelFrameKind::Open,
        protocol: TunnelProtocol::HttpConnect,
        target_host: "api.github.com".into(),
        target_port: 443,
        window_delta: 0,
        error_message: String::new(),
        payload: vec![],
    }))
    .await
    .unwrap();
    let err_foreign = TunnelFrame::try_from(response.message().await.unwrap().unwrap()).unwrap();
    assert_eq!(err_foreign.kind, TunnelFrameKind::Error);
    assert_eq!(err_foreign.stream_id, 2);

    // 2. Open stream 1 on authorized sid_a, then attempt cross-session smuggling on Data.
    tx.send(EgressTunnelFrame::from(TunnelFrame {
        stream_id: 1,
        session_id: sid_a.to_string(),
        kind: TunnelFrameKind::Open,
        protocol: TunnelProtocol::HttpConnect,
        target_host: "api.github.com".into(),
        target_port: 443,
        window_delta: 0,
        error_message: String::new(),
        payload: vec![],
    }))
    .await
    .unwrap();
    tx.send(EgressTunnelFrame::from(TunnelFrame {
        stream_id: 1,
        session_id: sid_b.to_string(),
        kind: TunnelFrameKind::Data,
        protocol: TunnelProtocol::HttpConnect,
        target_host: String::new(),
        target_port: 0,
        window_delta: 0,
        error_message: String::new(),
        payload: b"smuggled".to_vec(),
    }))
    .await
    .unwrap();
    let err_mismatch = TunnelFrame::try_from(response.message().await.unwrap().unwrap()).unwrap();
    assert_eq!(err_mismatch.kind, TunnelFrameKind::Error);
    assert_eq!(err_mismatch.stream_id, 1);
    assert!(err_mismatch.error_message.contains("mismatch"));

    // 3. Subsequent Data on the reset stream 1 is rejected as unknown.
    tx.send(EgressTunnelFrame::from(TunnelFrame {
        stream_id: 1,
        session_id: sid_a.to_string(),
        kind: TunnelFrameKind::Data,
        protocol: TunnelProtocol::HttpConnect,
        target_host: String::new(),
        target_port: 0,
        window_delta: 0,
        error_message: String::new(),
        payload: b"after-reset".to_vec(),
    }))
    .await
    .unwrap();
    let err_unknown = TunnelFrame::try_from(response.message().await.unwrap().unwrap()).unwrap();
    assert_eq!(err_unknown.kind, TunnelFrameKind::Error);
    assert!(err_unknown.error_message.contains("unknown"));
}

#[tokio::test]
async fn tier2_prompt_resolves_via_http_command_and_revocation_evicts_both_tiers() {
    let mut fixture = Fixture::new().await;
    let access = admin_access(&fixture.admin);
    let token = "b".repeat(64);
    let bearer = format!("Bearer {token}");
    let router = mochiba_router::router(fixture.server.clone());

    fixture
        .profile
        .allowed_actions
        .insert(SessionAction::RespondApproval);
    fixture
        .vault
        .put(
            access,
            CredentialMetadata {
                git: None,
                ai: None,
                id: "revoke-me".into(),
                label: "Revokable".into(),
                owner: CredentialOwner::User(fixture.admin.actor_id),
                is_active: true,
                allowed_profiles: vec![fixture.profile.id],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec![],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::EgressInjection,
                    recipient: "egress:*".into(),
                }],
            },
            SecretString::new("live-secret-v1"),
            None,
        )
        .await
        .unwrap();
    let cred_rev = fixture
        .vault
        .get(access, "revoke-me")
        .await
        .unwrap()
        .revision;

    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            egress_policy("ce-prompt", EgressPlacement::Gatehouse),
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
        id: "ce-prompt".into(),
        revision: 1,
    };
    fixture.profile.secret_bindings = vec![ProfileSecretBinding {
        credential_id: "revoke-me".into(),
        environment_name: String::new(),
        harnesses: BTreeSet::from([HarnessKind::Claude]),
        delivery: CredentialDeliveryMode::EgressInjected {
            placeholder_format: PlaceholderFormat::Opaque,
        },
        credential_slot: Some("github_api".into()),
    }];
    fixture
        .server
        .put_profile(&fixture.admin, Some(p_rev), fixture.profile.clone())
        .await
        .unwrap();

    let dep_id = uuid::Uuid::now_v7().to_string();
    let jit = setup_jit_machine(&fixture, "jit-prompt", Some(&dep_id)).await;
    let mut envelope = fixture.start();
    envelope
        .request
        .allowed_actions
        .insert(SessionAction::RespondApproval);
    envelope.request.options.runtime.network = NetworkAccess::Policy {
        id: "ce-prompt".into(),
        revision: 1,
    };
    let sid = envelope.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &jit.id, envelope)
        .await
        .unwrap();

    // 1. Trigger a Tier 2 Gatehouse prompt and resolve it over HTTP POST /sessions/{id}/commands.
    let decider = GatehousePromptDecider::new(fixture.server.clone(), Duration::from_secs(10));
    let prompt_task = tokio::spawn(async move {
        decider
            .decide(PromptDecisionRequest {
                session_id: sid,
                host: "docs.example.com".into(),
                port: 443,
                protocol: ServiceProtocol::Https,
                resolved_addresses: vec!["93.184.216.34".into()],
                policy_id: "ce-prompt".into(),
                policy_revision: 1,
                policy_label: Some("Credentialless Egress".into()),
                method: Some("GET".into()),
                path: Some("/guide".into()),
                git_host_alias: None,
            })
            .await
    });

    // Wait for NetworkPromptRequested to be persisted.
    let mut request_id = None;
    for _ in 0..40 {
        let (_, rec): (_, SessionRecord) = fixture
            .server
            .document("sessions", &sid.to_string())
            .await
            .unwrap();
        if let Some(&rid) = rec.pending_network_prompts.iter().next() {
            request_id = Some(rid);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let request_id = request_id.expect("pending Tier 2 prompt should be recorded");

    let cmd = CommandEnvelope {
        actor_id: fixture.admin.actor_id,
        session_id: sid,
        command_id: CommandId::new(),
        command: HarnessCommand::RespondNetworkPrompt {
            request_id,
            decision: ApprovalDecision::AllowSession,
        },
    };
    let (status, _, body) = mochiba_testkit::send(
        router.clone(),
        "POST",
        &format!("/api/v1/sessions/{sid}/commands"),
        &[("authorization", bearer.as_str())],
        serde_json::to_value(&cmd).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], true);
    assert_eq!(
        prompt_task.await.unwrap().unwrap(),
        NetworkPromptOutcome::AllowSession
    );

    // 2. Deactivating the credential immediately evicts Tier 2 in-memory registry and stops session.
    fixture
        .vault
        .set_active(access, "revoke-me", false, cred_rev)
        .await
        .unwrap();
    for _ in 0..40 {
        if fixture
            .server
            .egress_sessions
            .is_credential_revoked(sid, "revoke-me")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        fixture
            .server
            .egress_sessions
            .is_credential_revoked(sid, "revoke-me")
    );
    let outcome = fixture
        .server
        .supervise_revocation(
            &fixture.admin,
            RevocationTrigger::CredentialDeactivated {
                credential_id: "revoke-me",
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome.cancelled_sessions + outcome.stopped_sessions, 1);
    assert!(fixture.server.egress_sessions.get(sid).is_none());
}

#[tokio::test]
async fn http_presets_simulate_promote_and_sse_streams_with_catchup_and_revocation() {
    let fixture = Fixture::new().await;
    let router = mochiba_router::router(fixture.server.clone());
    let admin_token = "b".repeat(64);
    let admin_bearer = format!("Bearer {admin_token}");
    let admin_headers = [("authorization", admin_bearer.as_str())];

    // 1. Presets endpoint returns curated presets.
    let (status, _, presets) = mochiba_testkit::send(
        router.clone(),
        "GET",
        "/api/v1/network/presets",
        &admin_headers,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(presets.as_array().unwrap().len() >= 10);

    // 2. Save a policy with a wildcard rule, simulate it, and promote a specific rule before wildcards.
    let mut pol = egress_policy("promo-pol", EgressPlacement::Gatehouse);
    pol.rules = vec![EgressRule {
        id: "wild-gh".into(),
        label: "Wildcard".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Subdomains {
                suffix: "example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![],
            paths: vec![],
            git_ssh: None,
        },
        action: EgressAction::Prompt,
        upstream_ca_pem: None,
        upstream_proxy: None,
    }];
    fixture
        .server
        .put_network_policy(&fixture.admin, None, pol)
        .await
        .unwrap();

    let (status, _, sim) = mochiba_testkit::send(
        router.clone(),
        "POST",
        "/api/v1/network/policies/simulate",
        &admin_headers,
        json!({
            "policy_id": "promo-pol",
            "request": {
                "host": "api.example.com",
                "port": 443,
                "protocol": "https",
                "method": "GET",
                "path": "/v1/items"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sim.get("decision").is_some());

    let (status, _, updated) = mochiba_testkit::send(
        router.clone(),
        "POST",
        "/api/v1/network/policies/promo-pol/rules/from-event",
        &admin_headers,
        json!({
            "expected_revision": 1,
            "policy_id": "promo-pol",
            "rule": {
                "id": "exact-api",
                "label": "Exact API",
                "enabled": true,
                "matcher": {
                    "destination": { "type": "host", "name": "api.example.com" },
                    "protocol": "https",
                    "ports": [443],
                    "methods": ["GET"],
                    "paths": [{ "type": "prefix", "value": "/v1/" }]
                },
                "action": { "type": "allow" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["value"]["rules"][0]["id"], "exact-api");
    assert_eq!(updated["value"]["rules"][1]["id"], "wild-gh");

    // 3. Record traffic events, verify query stripping + durable denial audit + SSE catch-up.
    let sid = SessionId::new();
    let rec = SessionRecord {
        id: sid,
        owner_id: fixture.admin.actor_id,
        machine_id: "m-sse".into(),
        start: fixture.start(),
        status: "running".into(),
        failure_reason: None,
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        credential_requests: vec![],
        profile_credential_requests: vec![],
        remote_assets: vec![],
        remote_asset_credential_requests: vec![],
        external_mcp_servers: vec![],
        external_mcp_credential_requests: vec![],
        inline_catalog_asset_count: 0,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: None,
        egress_placement: EgressPlacement::Orchestrator,
        egress_credential_ids: vec![],
    };
    fixture
        .server
        .save("sessions", &sid.to_string(), None, &rec)
        .await
        .unwrap();

    // Verify quick-rule pushes SessionNetworkDelta to Tier 1 control channel.
    let mut ctrl_rx = fixture.server.egress_control.subscribe("m-sse");
    let (status, _, _) = mochiba_testkit::send(
        router.clone(),
        "POST",
        &format!("/api/v1/sessions/{sid}/network/quick-rule"),
        &admin_headers,
        json!({
            "policy_id": "promo-pol",
            "rule": {
                "id": "quick-allow",
                "label": "Quick",
                "enabled": true,
                "matcher": {
                    "destination": { "type": "host", "name": "registry.npmjs.org" },
                    "protocol": "https",
                    "ports": [443]
                },
                "action": { "type": "allow" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pushed = ctrl_rx.try_recv().unwrap();
    assert!(matches!(
        pushed,
        mochiba_state::egress::EgressControlMessage::SessionNetworkDelta { session_id, .. } if session_id == sid
    ));

    fixture
        .server
        .record_egress_event(EgressTrafficEvent {
            event_id: String::new(),
            session_id: sid,
            timestamp_unix_ms: mochiba_state::service::now_ms(),
            host: "evil.example.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some("POST".into()),
            path: Some("/exfil?token=secret".into()),
            decision: EgressTrafficDecision::PlaceholderLeakBlocked,
            matched_rule_id: None,
            matched_rule_label: None,
            credential_slot: Some("github_api".into()),
            status_code: Some(403),
            bytes_sent: 64,
            bytes_received: 0,
            latency_ms: 2,
            reason: Some("placeholder exfil".into()),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Gatehouse,
        })
        .await;

    // Durable audit entry was persisted for PlaceholderLeakBlocked.
    let audits = fixture.server.store.list("egress_audit", 10).await.unwrap();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].value["path"], "/exfil");

    // Issue a short-lived token to verify SSE catch-up and immediate revocation event.
    let stream_token = fixture
        .server
        .issue_token(
            &fixture.admin,
            IssueToken {
                principal: fixture.admin.clone(),
                expires_at: mochiba_state::now() + 300,
            },
        )
        .await
        .unwrap();
    let stream_tok_id = fixture
        .server
        .api_tokens(&fixture.admin, None, 100)
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.id == mochiba_state::digest(stream_token.as_bytes()))
        .unwrap()
        .id;
    let req = axum::http::Request::builder()
        .method("GET")
        .uri(format!("/api/v1/sessions/{sid}/network/stream"))
        .header("authorization", format!("Bearer {stream_token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let resp = tower::ServiceExt::oneshot(router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body_stream = resp.into_body().into_data_stream();

    let first_chunk = tokio::time::timeout(Duration::from_secs(3), body_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(first_text.contains("event: traffic"));
    assert!(first_text.contains("placeholder_leak_blocked"));
    assert!(!first_text.contains("token=secret"));

    // Revoking the API token closes the SSE stream with a revoked frame.
    fixture
        .server
        .revoke_token(&fixture.admin, &stream_tok_id)
        .await
        .unwrap();
    let second_chunk = tokio::time::timeout(Duration::from_secs(3), body_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let second_text = String::from_utf8_lossy(&second_chunk);
    assert!(second_text.contains("event: revoked"));
}
