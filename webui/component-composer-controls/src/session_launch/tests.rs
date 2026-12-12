use super::*;
use gatehouse_wire::{ExecutionTarget, HarnessKind, ProfileId, SessionAction, SessionIdentity};

#[test]
fn launch_uses_only_permissions_granted_by_the_selected_profile() {
    let (mut profile, machine) = fixture();
    let profile_id = profile.value.id;
    let selection = |policy| Selection {
        is_plan_requested: false,
        profile_id: profile_id.to_string(),
        harness: "claude".into(),
        acp_agent_id: None,
        workspace: String::new(),
        model: String::new(),
        approval_policy: Some(policy),
    };
    let (_, allowed) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        selection(ApprovalPolicy::OnRequest),
    )
    .unwrap();
    assert_eq!(
        allowed.request.options.approval_policy,
        ApprovalPolicy::OnRequest
    );
    let mut default_selection = selection(ApprovalPolicy::OnRequest);
    default_selection.approval_policy = None;
    let (_, restricted) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        default_selection,
    )
    .unwrap();
    assert_eq!(
        restricted.request.options.approval_policy,
        ApprovalPolicy::Untrusted
    );
    profile
        .value
        .approval_policies
        .insert(ApprovalPolicy::FullAccess);
    let mut default_selection = selection(ApprovalPolicy::OnRequest);
    default_selection.approval_policy = None;
    let (_, defaulted) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        default_selection,
    )
    .unwrap();
    assert_eq!(
        defaulted.request.options.approval_policy,
        ApprovalPolicy::FullAccess
    );
    assert!(
        defaulted
            .request
            .options
            .allowed_approval_policies
            .contains(&ApprovalPolicy::FullAccess)
    );
    let (_, explicit) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        selection(ApprovalPolicy::OnRequest),
    )
    .unwrap();
    assert_eq!(
        explicit.request.options.approval_policy,
        ApprovalPolicy::OnRequest
    );
    let error = build(
        ActorId::new(),
        &[profile],
        &[machine],
        selection(ApprovalPolicy::Never),
    )
    .unwrap_err();
    assert_eq!(error, "Choose permissions allowed by this profile.");
}

#[test]
fn automatic_permissions_need_an_acknowledged_model_capability() {
    assert_eq!(default_policy([ApprovalPolicy::Auto]), None);
    assert_eq!(
        default_policy([ApprovalPolicy::Auto, ApprovalPolicy::OnRequest]),
        Some(ApprovalPolicy::OnRequest)
    );
    assert_eq!(default_policy([]), None);
    assert_eq!(
        crate::composer_options::permission_label(ApprovalPolicy::Untrusted, "acp"),
        "Deny unapproved actions"
    );
    assert_eq!(
        crate::composer_options::permission_label(ApprovalPolicy::Never, "acp"),
        "Deny unapproved actions"
    );
    assert_eq!(
        crate::composer_options::permission_label(ApprovalPolicy::OnRequest, "acp"),
        "Ask when needed"
    );
}

fn fixture() -> (Document<Profile>, Document<Machine>) {
    let profile_id = ProfileId::new();
    let profile = Document {
        id: profile_id.to_string(),
        revision: 1,
        value: Profile {
            id: profile_id,
            name: "Workspace".into(),
            harnesses: [HarnessKind::Claude].into(),
            workspace_roots: vec!["/workspace".into()],
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            runtime: gatehouse_wire::RuntimeConstraints::default(),
            enabled: true,
            max_sessions: 4,
            allowed_actions: [SessionAction::Start, SessionAction::SendInput].into(),
            approval_policies: [ApprovalPolicy::OnRequest, ApprovalPolicy::Untrusted].into(),
            tunnel_ids: std::collections::BTreeSet::new(),
            skill_ids: std::collections::BTreeSet::default(),
            secret_bindings: Vec::new(),
            assets: vec![],
            agent_tools: gatehouse_wire::AgentToolPolicy::default(),
            allowed_mcp_server_ids: std::collections::BTreeSet::default(),
            acp_agent_ids: std::collections::BTreeSet::default(),
        },
    };
    let machine = Document {
        id: "runtime".into(),
        revision: 1,
        value: Machine {
            runtime_backend: None,
            runtime_report: None,
            id: "runtime".into(),
            profile_id,
            is_revoked: false,
            is_draining: false,
            last_heartbeat: 1,
            capacity: 4,
            is_workspace_git_credentials_available: false,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: false,
            shared_storage_ids: std::collections::BTreeSet::default(),
            capabilities: std::collections::BTreeSet::default(),
            workspace_git_origins: std::collections::BTreeSet::default(),
            acp_agents: Vec::new(),
        },
    };
    (profile, machine)
}

#[test]
#[allow(clippy::too_many_lines)]
fn network_policy_profiles_select_capable_orchestrators_and_fail_closed_otherwise() {
    use gatehouse_wire::{NetworkPolicyDefinition, NetworkPolicyMode, TlsInspection};

    let (mut profile, mut incapable) = fixture();
    profile.value.runtime.network = gatehouse_wire::NetworkAccess::Policy {
        id: "policy-1".into(),
        revision: 1,
    };
    profile
        .value
        .runtime
        .required
        .insert(RuntimeCapability::FilesystemIsolation);

    let selection = || Selection {
        is_plan_requested: false,
        profile_id: profile.value.id.to_string(),
        harness: "claude".into(),
        acp_agent_id: None,
        workspace: String::new(),
        model: String::new(),
        approval_policy: None,
    };

    let passthrough_policy = Versioned {
        revision: 1,
        value: NetworkPolicyDefinition {
            id: "policy-1".into(),
            label: "Passthrough policy".into(),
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
    };

    // Unloaded policy catalog fails closed instead of guessing TLS capability requirements.
    let unloaded_error = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&incapable),
        selection(),
    )
    .unwrap_err();
    assert!(unloaded_error.contains("not loaded yet"));

    // Machine missing HttpPolicy / DnsPolicy fails closed with a clear message.
    let error = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&incapable),
        Some(std::slice::from_ref(&passthrough_policy)),
        selection(),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "No available orchestrator for this profile satisfies the required network policy capabilities."
    );

    // Capable machine satisfying runtime.required + HttpPolicy + DnsPolicy is chosen.
    incapable.id = "incapable".into();
    incapable.value.id = "incapable".into();
    let mut capable = incapable.clone();
    capable.id = "policy-ready".into();
    capable.value.id = "policy-ready".into();
    capable.value.capabilities.extend([
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
    ]);

    let (chosen, _) = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        &[incapable.clone(), capable.clone()],
        Some(std::slice::from_ref(&passthrough_policy)),
        selection(),
    )
    .unwrap();
    assert_eq!(chosen, "policy-ready");

    // Stale pinned revision fails closed instead of matching a different revision.
    let mut stale_revision = passthrough_policy.clone();
    stale_revision.revision = 2;
    let stale_error = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&capable),
        Some(&[stale_revision]),
        selection(),
    )
    .unwrap_err();
    assert!(stale_error.contains("revision that is unavailable"));

    // Intercept policies additionally require TlsInterception when pinned revision matches.
    let intercept_policy = Versioned {
        revision: 1,
        value: NetworkPolicyDefinition {
            id: "policy-1".into(),
            label: "Intercept policy".into(),
            enabled: true,
            mode: NetworkPolicyMode::Prompt,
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
    };
    let intercept_error = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&capable),
        Some(std::slice::from_ref(&intercept_policy)),
        selection(),
    )
    .unwrap_err();
    assert_eq!(
        intercept_error,
        "No available orchestrator for this profile satisfies the required network policy capabilities."
    );

    let mut intercept_ready = capable.clone();
    intercept_ready.id = "intercept-ready".into();
    intercept_ready.value.id = "intercept-ready".into();
    intercept_ready
        .value
        .capabilities
        .insert(RuntimeCapability::TlsInterception);
    let (chosen_intercept, _) = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        &[capable, intercept_ready],
        Some(&[intercept_policy]),
        selection(),
    )
    .unwrap();
    assert_eq!(chosen_intercept, "intercept-ready");
}

#[test]
fn service_tunnel_profiles_require_service_tunnels_capability_and_select_capable_machine() {
    use gatehouse_wire::{NetworkPolicyDefinition, NetworkPolicyMode, TlsInspection};

    let (mut profile, mut incapable) = fixture();
    profile.value.tunnel_ids.insert("tunnel-1".into());
    incapable.id = "no-tunnels".into();
    incapable.value.id = "no-tunnels".into();
    incapable
        .value
        .capabilities
        .extend([RuntimeCapability::HttpPolicy, RuntimeCapability::DnsPolicy]);

    let selection = || Selection {
        is_plan_requested: false,
        profile_id: profile.value.id.to_string(),
        harness: "claude".into(),
        acp_agent_id: None,
        workspace: String::new(),
        model: String::new(),
        approval_policy: None,
    };

    // Fail closed when no eligible orchestrator advertises ServiceTunnels.
    let error = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&incapable),
        selection(),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "No available orchestrator for this profile supports service tunnels."
    );

    // Succeed and select the orchestrator advertising ServiceTunnels.
    let mut capable = incapable.clone();
    capable.id = "tunnel-ready".into();
    capable.value.id = "tunnel-ready".into();
    capable
        .value
        .capabilities
        .insert(RuntimeCapability::ServiceTunnels);

    let (chosen, _) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        &[incapable.clone(), capable.clone()],
        selection(),
    )
    .unwrap();
    assert_eq!(chosen, "tunnel-ready");

    // Combined network policy + service tunnels enforces both capability sets together.
    profile.value.runtime.network = gatehouse_wire::NetworkAccess::Policy {
        id: "policy-1".into(),
        revision: 1,
    };
    let policy = Versioned {
        revision: 1,
        value: NetworkPolicyDefinition {
            id: "policy-1".into(),
            label: "Egress policy".into(),
            enabled: true,
            mode: NetworkPolicyMode::DefaultDeny,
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
    };
    let (chosen_policy, _) = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        &[incapable, capable],
        Some(std::slice::from_ref(&policy)),
        selection(),
    )
    .unwrap();
    assert_eq!(chosen_policy, "tunnel-ready");
}

#[test]
fn network_isolation_requirement_filters_machines_and_surfaces_guidance() {
    let (mut profile, mut plain) = fixture();
    profile
        .value
        .runtime
        .required
        .insert(RuntimeCapability::NetworkIsolation);

    let selection = || Selection {
        is_plan_requested: false,
        profile_id: profile.value.id.to_string(),
        harness: "claude".into(),
        acp_agent_id: None,
        workspace: String::new(),
        model: String::new(),
        approval_policy: None,
    };

    assert!(
        eligibility_guidance(&profile.value, std::slice::from_ref(&plain), None)
            .is_some_and(|msg| msg.contains("verified network isolation"))
    );
    let err = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&plain),
        None,
        selection(),
    )
    .unwrap_err();
    assert!(err.contains("verified network isolation"));

    plain.id = "plain".into();
    plain.value.id = "plain".into();
    let mut isolated = plain.clone();
    isolated.id = "isolated".into();
    isolated.value.id = "isolated".into();
    isolated
        .value
        .capabilities
        .insert(RuntimeCapability::NetworkIsolation);

    assert_eq!(
        eligibility_guidance(&profile.value, &[plain.clone(), isolated.clone()], None),
        None
    );
    let (chosen, _) = build_with_policies(
        ActorId::new(),
        std::slice::from_ref(&profile),
        &[plain, isolated],
        None,
        selection(),
    )
    .unwrap();
    assert_eq!(chosen, "isolated");
}

#[test]
fn acp_launch_checks_profile_allowlist_and_machine_advertisement() {
    let (mut profile, mut machine) = fixture();
    profile.value.harnesses.insert(HarnessKind::Acp);
    profile.value.acp_agent_ids.insert("cursor".into());
    let profile_id = profile.value.id.to_string();

    let missing_agent = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        Selection {
            is_plan_requested: false,
            profile_id: profile_id.clone(),
            harness: "acp".into(),
            acp_agent_id: Some("cursor".into()),
            workspace: String::new(),
            model: String::new(),
            approval_policy: Some(ApprovalPolicy::OnRequest),
        },
    )
    .unwrap_err();
    assert!(missing_agent.contains("cursor"));

    let unallowlisted = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        Selection {
            is_plan_requested: false,
            profile_id: profile_id.clone(),
            harness: "acp".into(),
            acp_agent_id: Some("kiro".into()),
            workspace: String::new(),
            model: String::new(),
            approval_policy: Some(ApprovalPolicy::OnRequest),
        },
    )
    .unwrap_err();
    assert!(unallowlisted.contains("does not allow"));

    machine
        .value
        .acp_agents
        .push(gatehouse_wire::AcpAgentDescriptor {
            id: "cursor".into(),
            label: "Cursor Agent".into(),
        });
    let (chosen, envelope) = build(
        ActorId::new(),
        std::slice::from_ref(&profile),
        std::slice::from_ref(&machine),
        Selection {
            is_plan_requested: false,
            profile_id,
            harness: "acp".into(),
            acp_agent_id: Some("cursor".into()),
            workspace: String::new(),
            model: String::new(),
            approval_policy: Some(ApprovalPolicy::OnRequest),
        },
    )
    .unwrap();
    assert_eq!(chosen, "runtime");
    assert_eq!(envelope.request.harness, HarnessKind::Acp);
    assert_eq!(
        envelope.request.options.acp_agent_id.as_deref(),
        Some("cursor")
    );
}

fn egress_test_policy() -> Versioned<gatehouse_wire::NetworkPolicyDefinition> {
    use gatehouse_wire::{
        DestinationPattern, EgressAction, EgressAuditMode, EgressMatch, EgressPlacement,
        EgressRule, InjectionPlacement, InjectionSpec, NetworkPolicyDefinition, NetworkPolicyMode,
        PlaceholderFormat, ServiceProtocol, TlsInspection,
    };

    Versioned {
        revision: 1,
        value: NetworkPolicyDefinition {
            id: "pol-egress".into(),
            label: "Zero-secret egress".into(),
            enabled: true,
            mode: NetworkPolicyMode::DefaultDeny,
            allow: Vec::new(),
            deny: Vec::new(),
            tls: TlsInspection::Passthrough,
            rules: vec![
                EgressRule {
                    id: "r-inj".into(),
                    label: "Anthropic".into(),
                    enabled: true,
                    matcher: EgressMatch {
                        destination: DestinationPattern::Host {
                            name: "api.anthropic.com".into(),
                        },
                        protocol: ServiceProtocol::Https,
                        ports: vec![443],
                        methods: Vec::new(),
                        paths: Vec::new(),
                        git_ssh: None,
                    },
                    action: EgressAction::InterceptAndInject {
                        injections: vec![InjectionSpec {
                            credential_slot: "anthropic_api".into(),
                            placement: InjectionPlacement::Bearer,
                            placeholder_format: PlaceholderFormat::AnthropicApiKey,
                            scrub_response: true,
                        }],
                    },
                    upstream_ca_pem: None,
                    upstream_proxy: None,
                },
                EgressRule {
                    id: "r-ssh".into(),
                    label: "GitHub SSH".into(),
                    enabled: true,
                    matcher: EgressMatch {
                        destination: DestinationPattern::Host {
                            name: "github.com".into(),
                        },
                        protocol: ServiceProtocol::GitSsh,
                        ports: vec![22],
                        methods: Vec::new(),
                        paths: Vec::new(),
                        git_ssh: None,
                    },
                    action: EgressAction::Allow,
                    upstream_ca_pem: None,
                    upstream_proxy: None,
                },
            ],
            placement: EgressPlacement::Gatehouse,
            socks5_enabled: true,
            websocket_enabled: true,
            upstream_proxy: None,
            audit_mode: EgressAuditMode::Standard,
            upstream_ca_pems: Vec::new(),
        },
    }
}

#[test]
fn egress_capabilities_gate_gatehouse_tunnel_injection_git_ssh_and_socks5() {
    use gatehouse_wire::{CredentialDeliveryMode, PlaceholderFormat, ProfileSecretBinding};

    let (mut profile, mut machine) = fixture();
    profile.value.runtime.network = gatehouse_wire::NetworkAccess::Policy {
        id: "pol-egress".into(),
        revision: 1,
    };
    profile.value.secret_bindings.push(ProfileSecretBinding {
        credential_id: "cred-1".into(),
        environment_name: String::new(),
        harnesses: [HarnessKind::Claude].into(),
        delivery: CredentialDeliveryMode::EgressInjected {
            placeholder_format: PlaceholderFormat::AnthropicApiKey,
        },
        credential_slot: Some("anthropic_api".into()),
    });

    let policy = egress_test_policy();

    let req = required_capabilities(&profile.value, Some(std::slice::from_ref(&policy))).unwrap();
    for expected in [
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::GatehouseEgressTunnel,
        RuntimeCapability::GitSshProxy,
        RuntimeCapability::Socks5Proxy,
    ] {
        assert!(req.contains(&expected), "missing {expected:?}");
    }
    // Tier 2 Gatehouse placement runs TLS interception and injection on Gatehouse, not the worker.
    assert!(!req.contains(&RuntimeCapability::TlsInterception));
    assert!(!req.contains(&RuntimeCapability::EgressCredentialInjection));

    // Tier 1 Orchestrator placement requires worker-side TLS interception and credential injection.
    let mut orch_policy = policy.clone();
    orch_policy.value.placement = EgressPlacement::Orchestrator;
    let orch_req =
        required_capabilities(&profile.value, Some(std::slice::from_ref(&orch_policy))).unwrap();
    assert!(orch_req.contains(&RuntimeCapability::TlsInterception));
    assert!(orch_req.contains(&RuntimeCapability::EgressCredentialInjection));

    machine.value.capabilities.extend([
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::TlsInterception,
    ]);
    assert!(
        eligibility_guidance(
            &profile.value,
            std::slice::from_ref(&machine),
            Some(std::slice::from_ref(&policy)),
        )
        .is_some_and(|msg| msg.contains("Gatehouse zero-secret egress tunneling"))
    );

    machine.value.capabilities.extend([
        RuntimeCapability::GatehouseEgressTunnel,
        RuntimeCapability::EgressCredentialInjection,
        RuntimeCapability::GitSshProxy,
        RuntimeCapability::Socks5Proxy,
    ]);
    assert_eq!(
        eligibility_guidance(
            &profile.value,
            std::slice::from_ref(&machine),
            Some(std::slice::from_ref(&policy)),
        ),
        None
    );
}
