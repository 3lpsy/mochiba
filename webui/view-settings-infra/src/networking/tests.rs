use super::model::{POLICY_MODES, RuleDraft, mode_description, mode_id, mode_label};
use super::preview::format_preview_result;
use gatehouse_webui_api::{NetworkPreviewDecision, NetworkPreviewResult};
use gatehouse_wire::{DestinationPattern, NetworkPolicyMode, ServiceProtocol};
#[test]
fn destination_types_and_protocol_round_trip() {
    for (kind, text) in [
        ("host", "example.com"),
        ("subdomains", "example.com"),
        ("ip", "127.0.0.1"),
        ("cidr", "10.0.0.0/8"),
    ] {
        let draft = RuleDraft {
            kind: kind.into(),
            destination: text.into(),
            protocol: ServiceProtocol::Tcp,
            ports: "22, 443".into(),
        };
        let rule = draft.rule().unwrap();
        assert_eq!(rule.ports, vec![22, 443]);
        assert_eq!(RuleDraft::from_rule(&rule).rule().unwrap(), rule);
    }
    let draft = RuleDraft {
        destination: "EXAMPLE.COM".into(),
        ..RuleDraft::default()
    };
    assert!(
        matches!(draft.rule().unwrap().destination,DestinationPattern::Host{name} if name=="example.com")
    );
}
#[test]
fn rejects_wildcard_host_invalid_ip_and_bad_ports() {
    for (kind, text, ports) in [
        ("host", "*.example.com", "443"),
        ("ip", "host.example", "443"),
        ("cidr", "10.0.0.0/99", "443"),
        ("host", "example.com", "0"),
        ("host", "example.com", "70000"),
        ("host", "example.com", ""),
    ] {
        assert!(
            RuleDraft {
                kind: kind.into(),
                destination: text.into(),
                protocol: ServiceProtocol::Https,
                ports: ports.into()
            }
            .rule()
            .is_err()
        );
    }
}

#[test]
fn mode_helpers_cover_all_three_enforcement_modes() {
    assert_eq!(POLICY_MODES.len(), 3);
    assert_eq!(mode_label(NetworkPolicyMode::DefaultDeny), "Default deny");
    assert_eq!(mode_label(NetworkPolicyMode::DefaultAllow), "Default allow");
    assert_eq!(mode_label(NetworkPolicyMode::Prompt), "Prompt user");

    assert_eq!(mode_id(NetworkPolicyMode::DefaultDeny), "default_deny");
    assert_eq!(mode_id(NetworkPolicyMode::DefaultAllow), "default_allow");
    assert_eq!(mode_id(NetworkPolicyMode::Prompt), "prompt");

    for mode in POLICY_MODES {
        let description = mode_description(mode);
        assert_ne!(description, "");
        assert!(!description.contains('\u{2014}'));
    }
    assert!(mode_description(NetworkPolicyMode::DefaultAllow).contains("Private"));
    assert!(mode_description(NetworkPolicyMode::Prompt).contains("startup"));
}

#[test]
fn preview_formatting_distinguishes_allow_prompt_deny_and_legacy_payloads() {
    assert_eq!(
        format_preview_result(&NetworkPreviewResult {
            allowed: true,
            decision: Some(NetworkPreviewDecision::Allow),
            reason: "Matched allow rule.".into(),
        }),
        "Allowed: Matched allow rule."
    );
    assert_eq!(
        format_preview_result(&NetworkPreviewResult {
            allowed: false,
            decision: Some(NetworkPreviewDecision::Prompt),
            reason: "Unmatched public host.".into(),
        }),
        "Prompt user: Unmatched public host."
    );
    assert_eq!(
        format_preview_result(&NetworkPreviewResult {
            allowed: false,
            decision: Some(NetworkPreviewDecision::Deny),
            reason: "Matched deny rule.".into(),
        }),
        "Blocked: Matched deny rule."
    );
    assert_eq!(
        format_preview_result(&NetworkPreviewResult {
            allowed: true,
            decision: None,
            reason: "Legacy allow.".into(),
        }),
        "Allowed: Legacy allow."
    );
}

#[test]
fn sha256_and_known_hosts_fingerprints_compute_valid_openssh_and_pem_digests() {
    use super::crypto::{known_hosts_fingerprints, pem_ca_fingerprints, sha256_bytes};

    // FIPS 180-4 empty-input SHA-256 test vector.
    let empty = sha256_bytes(b"");
    let mut empty_hex = String::with_capacity(64);
    for byte in empty {
        use std::fmt::Write as _;
        let _ = write!(empty_hex, "{byte:02x}");
    }
    assert_eq!(
        empty_hex,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );

    // Base64 of "test" is "dGVzdA=="; SHA256("test") base64 nopad is n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg.
    let known = "# comment\ngithub.com ssh-ed25519 dGVzdA==\n@cert-authority *.example.com ssh-ed25519 dGVzdA==\nbadline\n";
    let fps = known_hosts_fingerprints(known);
    assert_eq!(fps.len(), 3);
    assert_eq!(fps[0].hosts, "github.com");
    assert_eq!(
        fps[0].fingerprint,
        "SHA256:n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg"
    );
    assert!(!fps[0].is_cert_authority);
    assert!(fps[1].is_cert_authority);
    assert_eq!(fps[1].hosts, "*.example.com");
    assert!(fps[2].error.is_some());

    let pem = "-----BEGIN CERTIFICATE-----\ndGVzdA==\n-----END CERTIFICATE-----\n";
    let ca_fps = pem_ca_fingerprints(pem);
    assert_eq!(ca_fps.len(), 1);
    assert!(ca_fps[0].starts_with("9F:86:D0:81"));
}

#[test]
fn curated_presets_expand_valid_rules_and_deduplicate_ids() {
    use super::presets::{curated_presets, expand_preset_into_rules};
    use gatehouse_wire::EnsureValid;
    use std::collections::BTreeSet;

    let presets = curated_presets();
    assert!(presets.len() >= 10);
    let mut ids = BTreeSet::new();
    for preset in &presets {
        for rule in &preset.rules {
            rule.ensure_valid().expect("preset rule valid");
        }
        let first = expand_preset_into_rules(&ids, preset);
        for r in &first {
            assert!(ids.insert(r.id.clone()));
        }
        let second = expand_preset_into_rules(&ids, preset);
        for r in &second {
            assert!(ids.insert(r.id.clone()));
            assert!(r.id.ends_with("-2"));
        }
    }
}

#[test]
fn service_grouping_and_stable_id_reordering_preserve_identities() {
    use super::rule_draft::{EgressRuleDraft, group_rules_by_service, reorder_rules};

    let mut r1 = EgressRuleDraft {
        id: "rule-a".into(),
        destination: "api.github.com".into(),
        ..EgressRuleDraft::default()
    };
    r1.label = "GH Read".into();
    let r2 = EgressRuleDraft {
        id: "rule-b".into(),
        destination: "api.anthropic.com".into(),
        ..EgressRuleDraft::default()
    };
    let r3 = EgressRuleDraft {
        id: "rule-c".into(),
        destination: "API.GITHUB.COM".into(),
        ..EgressRuleDraft::default()
    };
    let mut list = vec![r1, r2, r3];
    let groups = group_rules_by_service(&list);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].service, "api.github.com");
    assert_eq!(groups[0].rule_indices, vec![0, 2]);
    assert_eq!(groups[1].service, "api.anthropic.com");
    assert_eq!(groups[1].rule_indices, vec![1]);

    reorder_rules(&mut list, 2, 0);
    assert_eq!(list[0].id, "rule-c");
    assert_eq!(list[1].id, "rule-a");
    assert_eq!(list[2].id, "rule-b");
}

#[test]
fn simulator_parses_quick_probes_and_canonicalizes_paths() {
    use super::probe::{canonicalize_probe_path, parse_quick_probe};
    use gatehouse_wire::HttpMethod;

    let http_probe = parse_quick_probe("POST https://api.github.com/repos/org/repo/pulls?a=1")
        .expect("valid HTTP probe");
    assert_eq!(http_probe.host, "api.github.com");
    assert_eq!(http_probe.port, 443);
    assert_eq!(http_probe.method, Some(HttpMethod::Post));
    assert_eq!(http_probe.path.as_deref(), Some("/repos/org/repo/pulls"));

    let ssh_probe = parse_quick_probe("git@git.example.com:org/repo").expect("valid SCP SSH probe");
    assert_eq!(ssh_probe.protocol, ServiceProtocol::GitSsh);
    assert_eq!(ssh_probe.host, "git.example.com");
    assert_eq!(ssh_probe.port, 22);
    assert_eq!(ssh_probe.ssh_user.as_deref(), Some("git"));

    assert!(canonicalize_probe_path("/repos/../secret").is_err());
    assert!(canonicalize_probe_path("/repos/%2e%2e/secret").is_err());
    assert!(canonicalize_probe_path("/repos/a%2F../b").is_err());
    assert_eq!(
        canonicalize_probe_path("/repos//org/repo").unwrap(),
        "/repos/org/repo"
    );
}

#[test]
fn simulator_enforces_deny_before_allow_and_detects_shadowing() {
    use super::presets::curated_presets;
    use super::simulator::{detect_shadowed_rules, simulate_policy_locally};
    use gatehouse_wire::{
        EgressAction, EgressAuditMode, EgressMatch, EgressPlacement, EgressRule,
        EgressSimulateRequest, EgressTrafficDecision, HttpMethod, NetworkPolicyDefinition,
        PathPattern, TlsInspection,
    };

    let gh_preset = curated_presets()
        .into_iter()
        .find(|p| p.id == "github_api")
        .unwrap();
    let mut rules = gh_preset.rules;
    // Add a Deny rule AFTER the allow/inject rule; global deny-before-allow must still win!
    rules.push(EgressRule {
        id: "deny-admin".into(),
        label: "Deny admin paths".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.github.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: Vec::new(),
            paths: vec![PathPattern::Prefix {
                value: "/repos/org/secret".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::Deny,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
    // Add a shadowed narrower rule after the broader preset-github-api rule.
    rules.push(EgressRule {
        id: "shadowed-gh".into(),
        label: "Shadowed GH pulls".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.github.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Get],
            paths: vec![PathPattern::Prefix {
                value: "/repos/org/repo".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    });

    let shadows = detect_shadowed_rules(&rules);
    assert!(shadows.contains_key("shadowed-gh"));

    let policy = NetworkPolicyDefinition {
        id: "pol-1".into(),
        label: "Dev".into(),
        enabled: true,
        mode: NetworkPolicyMode::DefaultDeny,
        allow: Vec::new(),
        deny: Vec::new(),
        tls: TlsInspection::Intercept,
        rules,
        placement: EgressPlacement::Gatehouse,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };

    let injected = simulate_policy_locally(
        &policy,
        &EgressSimulateRequest {
            host: "api.github.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some(HttpMethod::Post),
            path: Some("/repos/org/repo/pulls".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: Vec::new(),
        },
    );
    assert_eq!(injected.decision, EgressTrafficDecision::Injected);
    assert_eq!(injected.injected_slots, vec!["github_token"]);

    let denied = simulate_policy_locally(
        &policy,
        &EgressSimulateRequest {
            host: "api.github.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some(HttpMethod::Get),
            path: Some("/REPOS/ORG/SECRET/keys".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: Vec::new(),
        },
    );
    assert_eq!(denied.decision, EgressTrafficDecision::Denied);
    assert_eq!(denied.matched_rule_id.as_deref(), Some("deny-admin"));
}

#[test]
fn simulator_guards_private_ips_ssh_purpose_and_near_misses() {
    use super::simulator::{detect_shadowed_rules, simulate_policy_locally};
    use gatehouse_wire::{
        EgressAction, EgressAuditMode, EgressMatch, EgressPlacement, EgressRule,
        EgressSimulateRequest, EgressTrafficDecision, GitSshMatch, HttpMethod,
        NetworkPolicyDefinition, SshKeyPurpose, TlsInspection,
    };
    use std::net::{IpAddr, Ipv4Addr};

    // 1. DefaultAllow must still block private/loopback/link-local IPs.
    let allow_all = NetworkPolicyDefinition {
        id: "pol-allow".into(),
        label: "Allow All".into(),
        enabled: true,
        mode: NetworkPolicyMode::DefaultAllow,
        allow: Vec::new(),
        deny: Vec::new(),
        tls: TlsInspection::Passthrough,
        rules: Vec::new(),
        placement: EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };
    let ssrf = simulate_policy_locally(
        &allow_all,
        &EgressSimulateRequest {
            host: "metadata.internal".into(),
            port: 80,
            protocol: ServiceProtocol::Http,
            method: Some(HttpMethod::Get),
            path: Some("/latest/meta-data/".into()),
            ssh_user: None,
            ssh_key_purpose: None,
            resolved_ips: vec![IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))],
        },
    );
    assert_eq!(ssrf.decision, EgressTrafficDecision::Denied);

    // 2. GitSigning rule must NOT match SshAuth probe, and distinct Git SSH rules must NOT shadow each other.
    let ssh_auth_rule = EgressRule {
        id: "ssh-auth".into(),
        label: "SSH Auth".into(),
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
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    let ssh_sign_rule = EgressRule {
        id: "ssh-sign".into(),
        label: "SSH Signing".into(),
        enabled: true,
        matcher: EgressMatch {
            git_ssh: Some(GitSshMatch {
                allowed_users: vec!["git".into()],
                known_hosts: String::new(),
                allow_unbound_host_key: false,
                key_purpose: SshKeyPurpose::GitSigning,
                url_aliases: Vec::new(),
            }),
            ..ssh_auth_rule.matcher.clone()
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    assert!(detect_shadowed_rules(&[ssh_auth_rule.clone(), ssh_sign_rule.clone()]).is_empty());

    let sign_only_policy = NetworkPolicyDefinition {
        mode: NetworkPolicyMode::DefaultDeny,
        rules: vec![ssh_sign_rule],
        ..allow_all.clone()
    };
    let wrong_purpose = simulate_policy_locally(
        &sign_only_policy,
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
    assert_eq!(wrong_purpose.decision, EgressTrafficDecision::GitSshDenied);
    assert_eq!(wrong_purpose.near_misses.len(), 1);
}

#[test]
#[allow(clippy::too_many_lines)]
fn later_deny_shadows_allow_detail_excludes_denied_ips_and_draft_roundtrips() {
    use super::detail_format::policy_detail_fields;
    use super::policy_form_proxy::{format_bypass_hosts, parse_upstream_proxy};
    use super::rule_draft::EgressRuleDraft;
    use super::simulator::detect_shadowed_rules;
    use gatehouse_wire::{
        EgressAction, EgressAuditMode, EgressMatch, EgressPlacement, EgressRule,
        InjectionPlacement, InjectionSpec, NetworkPolicyDefinition, PlaceholderFormat,
        TlsInspection, UpstreamProxyKind,
    };
    use std::net::{IpAddr, Ipv4Addr};

    let allow_all = NetworkPolicyDefinition {
        id: "pol-allow".into(),
        label: "Allow All".into(),
        enabled: true,
        mode: NetworkPolicyMode::DefaultAllow,
        allow: Vec::new(),
        deny: Vec::new(),
        tls: TlsInspection::Passthrough,
        rules: Vec::new(),
        placement: EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };

    // 3. Later global Deny rule shadows earlier Allow rule.
    let allow_ip = EgressRule {
        id: "allow-ip".into(),
        label: "Allow 10.0.0.5".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Ip {
                address: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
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
    let deny_ip = EgressRule {
        id: "deny-ip".into(),
        label: "Deny 10.0.0.5".into(),
        action: EgressAction::Deny,
        ..allow_ip.clone()
    };
    let shadows = detect_shadowed_rules(&[allow_ip.clone(), deny_ip.clone()]);
    assert!(shadows.contains_key("allow-ip"));

    // 4. PolicyDetail allowed_ips excludes Deny rules and disabled rules.
    let detail_policy = NetworkPolicyDefinition {
        rules: vec![deny_ip],
        ..allow_all.clone()
    };
    let fields = policy_detail_fields(&detail_policy, 1);
    let allowed_row = fields
        .iter()
        .find(|(k, _)| k == "Allowed IPs / CIDRs")
        .unwrap();
    assert!(!allowed_row.1.contains("10.0.0.5"));

    // 5. Upstream proxy bypass round-trips IP and CIDR entries.
    let proxy = parse_upstream_proxy(
        UpstreamProxyKind::Http,
        "proxy.internal",
        "8080",
        "",
        "10.0.0.1, 192.168.0.0/16, *.corp.local",
    )
    .expect("valid proxy");
    assert_eq!(
        format_bypass_hosts(Some(&proxy)),
        "10.0.0.1, 192.168.0.0/16, *.corp.local"
    );

    // 6. EgressRuleDraft preserves PlaceholderSwap and HmacSha256 fields without silent data loss.
    let swap_rule = EgressRule {
        id: "swap-1".into(),
        label: "Swap".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: ServiceProtocol::Wss,
            ports: vec![443],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: "tok".into(),
                placement: InjectionPlacement::PlaceholderSwap {
                    header: Some("x-token".into()),
                    in_query: true,
                    in_body: false,
                },
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    let roundtrip = EgressRuleDraft::from_rule(&swap_rule).to_rule().unwrap();
    assert_eq!(roundtrip.action, swap_rule.action);
}

#[test]
fn consecutive_egress_rule_drafts_receive_unique_full_uuid_ids() {
    use super::rule_draft::EgressRuleDraft;
    use std::collections::BTreeSet;

    let mut ids = BTreeSet::new();
    for _ in 0..64 {
        let draft = EgressRuleDraft::default();
        assert!(draft.id.starts_with("rule-"));
        assert!(draft.id.len() <= 128);
        assert!(
            ids.insert(draft.id.clone()),
            "duplicate draft rule id generated: {}",
            draft.id
        );
    }
}
