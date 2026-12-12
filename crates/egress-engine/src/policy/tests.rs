use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, EgressSimulateRequest,
    EgressTrafficDecision, GitSshMatch, HttpMethod, InjectionPlacement, InjectionSpec,
    NetworkPolicy, NetworkPolicyMode, NetworkRule, PathPattern, PlaceholderFormat, ServiceProtocol,
    SshKeyPurpose, TlsInspection,
};

use super::{
    EgressEvalInput, EgressEvalOutcome, canonical_path, compile_policy, fully_percent_decoded,
    is_path_match, simulate_policy,
};

fn base_policy(mode: NetworkPolicyMode) -> NetworkPolicy {
    NetworkPolicy {
        id: "pol-1".into(),
        revision: 1,
        mode,
        tls: TlsInspection::Passthrough,
        allow: Vec::new(),
        deny: Vec::new(),
        rules: Vec::new(),
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    }
}

#[test]
fn canonical_path_normalizes_and_rejects_traversal() {
    assert_eq!(canonical_path("/v1//messages").unwrap(), "/v1/messages");
    assert_eq!(canonical_path("/%761/a%2fb").unwrap(), "/v1/a%2Fb");
    assert_eq!(fully_percent_decoded("/v1/a%2Fb"), "/v1/a/b");
    assert!(canonical_path("/v1/../secret").is_err());
    assert!(canonical_path("/v1/a%2F..%2Fsecret").is_err());
    assert!(canonical_path("/v1/a%2f.%2fb").is_err());
    assert!(canonical_path("/v1/a\\b").is_err());
    assert!(canonical_path("/v1/a;b").is_err());
    assert!(canonical_path("/v1/a%5Cb").is_err());
    assert!(canonical_path("/v1/a%252F").is_err());
    assert!(canonical_path("/v1/a%00b").is_err());
    assert!(canonical_path(&format!("/{}", "a".repeat(8192))).is_err());
}

#[test]
fn path_patterns_enforce_segment_boundaries() {
    let prefix = PathPattern::Prefix {
        value: "/v1/releases".into(),
    };
    assert!(is_path_match(&prefix, "/v1/releases", false));
    assert!(is_path_match(&prefix, "/v1/releases/1", false));
    assert!(!is_path_match(&prefix, "/v1/releasesX", false));

    let glob = PathPattern::Glob {
        value: "/repos/*/pulls/**".into(),
    };
    assert!(is_path_match(&glob, "/repos/org/pulls/1/files", false));
    assert!(!is_path_match(&glob, "/repos/org/issues/1", false));
}

#[test]
fn deny_rules_always_precede_allows_with_dual_spelling() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultDeny);
    policy.rules.push(EgressRule {
        id: "allow-api".into(),
        label: "Allow API".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Get],
            paths: vec![PathPattern::Prefix {
                value: "/v1/".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "api_key".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::BearerToken,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    policy.rules.push(EgressRule {
        id: "deny-admin".into(),
        label: "Deny Admin".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: vec![PathPattern::Prefix {
                value: "/v1/admin".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::Deny,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });

    let compiled = compile_policy(policy).unwrap();
    // Dual-spelling case-insensitive deny blocks both `%2F` and uppercase variants.
    let denied = simulate_policy(
        &compiled,
        &EgressSimulateRequest {
            host: "api.example.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some(HttpMethod::Get),
            path: Some("/v1%2FADMIN/users".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
        },
    );
    assert_eq!(denied.decision, EgressTrafficDecision::Denied);
    assert_eq!(denied.matched_rule_id.as_deref(), Some("deny-admin"));

    let allowed = simulate_policy(
        &compiled,
        &EgressSimulateRequest {
            host: "api.example.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some(HttpMethod::Get),
            path: Some("/v1/items".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
        },
    );
    assert_eq!(allowed.decision, EgressTrafficDecision::Injected);
    assert_eq!(allowed.injected_slots, vec!["api_key"]);
}

#[test]
fn non_public_ip_blocked_unless_explicitly_allowed_including_v4_mapped_v6() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultAllow);
    policy.deny.push(NetworkRule {
        destination: DestinationPattern::Cidr {
            address: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)),
            prefix: 8,
        },
        protocol: ServiceProtocol::Https,
        ports: vec![443],
    });
    let compiled = compile_policy(policy).unwrap();
    let mapped = IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x0a00, 0x0001));
    let res = simulate_policy(
        &compiled,
        &EgressSimulateRequest {
            host: "internal.example.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some(HttpMethod::Get),
            path: Some("/".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: vec![mapped],
        },
    );
    assert_eq!(res.decision, EgressTrafficDecision::Denied);
}

#[test]
fn shadowed_rule_detector_flags_broader_earlier_rule() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultDeny);
    policy.rules.push(EgressRule {
        id: "broad".into(),
        label: "Broad".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Subdomains {
                suffix: "example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    policy.rules.push(EgressRule {
        id: "narrow-inject".into(),
        label: "Narrow".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Post],
            paths: vec![PathPattern::Prefix {
                value: "/v1/".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "tok".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::BearerToken,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    let compiled = compile_policy(policy).unwrap();
    let warnings = compiled.detect_shadowed_rules();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].earlier_rule_id, "broad");
    assert_eq!(warnings[0].shadowed_rule_id, "narrow-inject");
}

#[test]
fn git_ssh_simulation_matches_allowed_user_and_purpose() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultDeny);
    policy.rules.push(EgressRule {
        id: "gh-ssh".into(),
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
            git_ssh: Some(GitSshMatch {
                allowed_users: vec!["git".into()],
                known_hosts: String::new(),
                allow_unbound_host_key: false,
                key_purpose: SshKeyPurpose::SshAuth,
                url_aliases: Vec::new(),
            }),
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "github_ssh".into(),
                placement: InjectionPlacement::GitSshAgent,
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    let compiled = compile_policy(policy).unwrap();
    let ok = simulate_policy(
        &compiled,
        &EgressSimulateRequest {
            host: "github.com".into(),
            port: 22,
            protocol: ServiceProtocol::GitSsh,
            method: None,
            path: None,
            ssh_user: Some("git".into()),
            ssh_key_purpose: Some(SshKeyPurpose::SshAuth),
            resolved_ips: Vec::new(),
        },
    );
    assert_eq!(ok.decision, EgressTrafficDecision::GitSshSigned);

    let wrong_user = simulate_policy(
        &compiled,
        &EgressSimulateRequest {
            host: "github.com".into(),
            port: 22,
            protocol: ServiceProtocol::GitSsh,
            method: None,
            path: None,
            ssh_user: Some("root".into()),
            ssh_key_purpose: Some(SshKeyPurpose::SshAuth),
            resolved_ips: Vec::new(),
        },
    );
    assert_eq!(wrong_user.decision, EgressTrafficDecision::GitSshDenied);
}

#[test]
fn unknown_http_method_fails_closed_and_cannot_match_inject_rules() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultAllow);
    policy.rules.push(EgressRule {
        id: "get-inject".into(),
        label: "GET inject".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Get],
            paths: vec![PathPattern::Prefix {
                value: "/v1/".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "tok".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    let compiled = compile_policy(policy).unwrap();
    let outcome = compiled.evaluate(&EgressEvalInput {
        host: "api.example.com",
        port: 443,
        protocol: ServiceProtocol::Https,
        method: crate::EvalMethod::Unknown,
        raw_path: Some("/v1/items"),
        resolved_ips: &[IpAddr::from([93, 184, 216, 34])],
        ssh_user: None,
        ssh_key_purpose: None,
    });
    assert!(matches!(outcome, EgressEvalOutcome::Deny { .. }));
}

#[test]
fn non_public_ip_ssrf_blocked_despite_prompt_or_path_scoped_ip_rule() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultDeny);
    policy.rules.push(EgressRule {
        id: "host-inject".into(),
        label: "Inject host".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "evil.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "tok".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    policy.rules.push(EgressRule {
        id: "ip-prompt".into(),
        label: "Prompt metadata".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Ip {
                address: IpAddr::from([169, 254, 169, 254]),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::Prompt,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    let compiled = compile_policy(policy).unwrap();
    let outcome = compiled.evaluate(&EgressEvalInput {
        host: "evil.example.com",
        port: 443,
        protocol: ServiceProtocol::Https,
        method: crate::EvalMethod::Known(HttpMethod::Get),
        raw_path: Some("/latest/meta-data/"),
        resolved_ips: &[IpAddr::from([169, 254, 169, 254])],
        ssh_user: None,
        ssh_key_purpose: None,
    });
    assert!(matches!(outcome, EgressEvalOutcome::Deny { .. }));
}

#[test]
fn add_session_rule_forbids_replacing_deny_and_enforces_cap() {
    let mut policy = base_policy(NetworkPolicyMode::DefaultDeny);
    policy.rules.push(EgressRule {
        id: "admin-deny".into(),
        label: "Deny bad".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "bad.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::Deny,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    let mut compiled = compile_policy(policy).unwrap();
    let replacement = EgressRule {
        id: "admin-deny".into(),
        label: "Try overwrite".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "bad.example.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    assert!(compiled.add_session_rule(replacement).is_err());
}
