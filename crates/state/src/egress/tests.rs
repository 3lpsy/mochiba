use super::*;
use gatehouse_wire::{
    ActorId, DestinationPattern, EgressAction, EgressMatch, EgressPlacement, EgressRule,
    EgressTrafficDecision, EgressTrafficEvent, NetworkPolicy, NetworkPolicyMode,
    NetworkPromptOutcome, ServiceProtocol, SessionId, TlsInspection,
};
use mochiba_egress_engine::{EgressSessionContext, compile_policy};
use std::sync::Arc;
use tokio::sync::RwLock;

fn sample_event(session_id: SessionId, decision: EgressTrafficDecision) -> EgressTrafficEvent {
    EgressTrafficEvent {
        event_id: String::new(),
        session_id,
        timestamp_unix_ms: 1_700_000_000_000,
        host: "api.anthropic.com".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        method: Some("POST".into()),
        path: Some("/v1/messages?secret=must_strip".into()),
        decision,
        matched_rule_id: None,
        matched_rule_label: None,
        credential_slot: Some("anthropic_api".into()),
        status_code: Some(200),
        bytes_sent: 128,
        bytes_received: 512,
        latency_ms: 42,
        reason: None,
        ssh_user: None,
        ssh_key_fingerprint: None,
        placement: EgressPlacement::Gatehouse,
    }
}

#[test]
fn ring_strips_query_and_supports_monotonic_catchup() {
    let ring = EgressTrafficRing::new();
    let sid = SessionId::new();
    let e1 = ring.record(sample_event(sid, EgressTrafficDecision::Injected));
    let e2 = ring.record(sample_event(sid, EgressTrafficDecision::Denied));

    assert_eq!(e1.path.as_deref(), Some("/v1/messages"));
    assert!(
        e1.event_id.ends_with("-1"),
        "unexpected id: {}",
        e1.event_id
    );
    assert!(
        e2.event_id.ends_with("-2"),
        "unexpected id: {}",
        e2.event_id
    );

    let after_one = ring.session_after(sid, Some(&e1.event_id));
    assert_eq!(after_one.len(), 1);
    assert_eq!(after_one[0].event_id, e2.event_id);
    assert_eq!(ring.global_after(None).len(), 2);
    // Stale cursor from another server instance resets to None instead of dropping events.
    assert!(ring.parse_cursor(Some("deadbeef-99")).is_none());
    assert_eq!(ring.parse_cursor(Some(&e1.event_id)), Some(1));
}

#[tokio::test]
async fn registry_enforces_machine_binding_delta_and_revocation() {
    let registry = GatehouseEgressRegistry::new();
    let sid = SessionId::new();
    let policy = compile_policy(NetworkPolicy {
        id: "p1".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Intercept,
        allow: vec![],
        deny: vec![],
        rules: vec![],
        placement: EgressPlacement::Gatehouse,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::default(),
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let ctx = Arc::new(EgressSessionContext {
        session_id: sid,
        policy: Arc::new(RwLock::new(policy)),
        bindings: vec![gatehouse_wire::ResolvedEgressBinding {
            credential_slot: "anthropic_api".into(),
            credential_id: "cred-1".into(),
            credential_version: 1,
            delivery: gatehouse_wire::CredentialDeliveryMode::EgressInjected {
                placeholder_format: gatehouse_wire::PlaceholderFormat::default(),
            },
            environment_name: None,
            placeholder: Some("sk-ant-mochiba-1234".into()),
            extra_env: Vec::new(),
            ssh_public_key: None,
            lease: None,
        }],
        session_ca: None,
        placement: EgressPlacement::Gatehouse,
        upstream_ca_pems: vec![],
        prompt_timeout_seconds: 60,
        policy_label: None,
    });
    let entry = registry.register(ActorId::new(), "machine-a".into(), ctx);
    assert!(registry.get_for_machine(sid, "machine-a").is_some());
    assert!(registry.get_for_machine(sid, "machine-b").is_none());

    let rule = EgressRule {
        id: "r1".into(),
        label: "Allow example".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "example.com".into(),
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
    };
    assert!(registry.apply_rule_delta(sid, rule).await.unwrap());
    assert_eq!(entry.context.policy.read().await.policy().rules.len(), 1);

    let affected = registry.revoke_credential("cred-1");
    assert_eq!(affected, vec![(sid, "machine-a".to_owned())]);
    assert!(registry.is_credential_revoked(sid, "cred-1"));
    assert!(registry.remove(sid));
    assert!(entry.cancel.is_cancelled());
}

#[tokio::test]
async fn prompt_broker_resolves_and_cancels() {
    let broker = GatehousePromptBroker::new();
    let sid = SessionId::new();
    let rid = gatehouse_wire::RequestId::new();
    let rx = broker.register_pending(PendingPromptMeta {
        request_id: rid,
        session_id: sid,
        host: "example.com".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
    });
    assert!(broker.is_pending(sid, rid));
    let meta = broker
        .resolve_prompt(sid, rid, NetworkPromptOutcome::AllowSession)
        .unwrap();
    assert_eq!(meta.host, "example.com");
    assert_eq!(rx.await.unwrap(), NetworkPromptOutcome::AllowSession);
    assert!(!broker.is_pending(sid, rid));
}
