use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressPlacement, EgressTrafficDecision, EgressTrafficEvent,
    EnsureValid, HttpMethod, InjectionPlacement, PathPattern, ServiceProtocol, SessionId,
};

use crate::{
    ProtocolFilter, QuickRuleAction, TrafficFilter, TrafficRing, TrafficSummary, VerdictFilter,
    build_rule_from_event, format_bytes, format_time_hms, verdict_pill,
};

fn sample_event(
    id: &str,
    host: &str,
    protocol: ServiceProtocol,
    decision: EgressTrafficDecision,
    status_code: Option<u16>,
) -> EgressTrafficEvent {
    EgressTrafficEvent {
        event_id: id.into(),
        session_id: SessionId::new(),
        timestamp_unix_ms: 1_781_533_800_123,
        host: host.into(),
        port: if protocol == ServiceProtocol::GitSsh {
            22
        } else {
            443
        },
        protocol,
        method: (protocol == ServiceProtocol::Https).then(|| "POST".into()),
        path: (protocol == ServiceProtocol::Https).then(|| "/repos/org/repo/pulls".into()),
        decision,
        matched_rule_id: Some("rule-1".into()),
        matched_rule_label: Some("GitHub API".into()),
        credential_slot: (decision == EgressTrafficDecision::Injected)
            .then(|| "github_token".into()),
        status_code,
        bytes_sent: 512,
        bytes_received: 2_048,
        latency_ms: 38,
        reason: Some("Policy check".into()),
        ssh_user: (protocol == ServiceProtocol::GitSsh).then(|| "git".into()),
        ssh_key_fingerprint: (protocol == ServiceProtocol::GitSsh)
            .then(|| "SHA256:abcdef123456".into()),
        placement: EgressPlacement::Gatehouse,
    }
}

#[test]
fn pause_buffer_freezes_feed_deduplicates_and_flushes_in_order() {
    let mut ring = TrafficRing::default();
    let first = sample_event(
        "ev-1",
        "api.anthropic.com",
        ServiceProtocol::Https,
        EgressTrafficDecision::Injected,
        Some(200),
    );
    ring.push_incoming(first.clone());
    // Duplicate replay on SSE reconnect is ignored.
    ring.push_incoming(first);
    assert_eq!(ring.events.len(), 1);
    assert_eq!(ring.last_event_id.as_deref(), Some("ev-1"));

    ring.set_paused(true);
    ring.push_incoming(sample_event(
        "ev-2",
        "api.github.com",
        ServiceProtocol::Https,
        EgressTrafficDecision::Denied,
        Some(403),
    ));
    ring.push_incoming(sample_event(
        "ev-3",
        "github.com",
        ServiceProtocol::GitSsh,
        EgressTrafficDecision::GitSshSigned,
        None,
    ));
    assert_eq!(ring.events.len(), 1);
    assert_eq!(ring.buffered_count(), 2);

    ring.set_paused(false);
    assert_eq!(ring.buffered_count(), 0);
    assert_eq!(ring.events.len(), 3);
    assert_eq!(ring.events[0].event_id, "ev-3");
    assert_eq!(ring.events[1].event_id, "ev-2");
    assert_eq!(ring.events[2].event_id, "ev-1");
}

#[test]
fn filters_and_summary_cover_403_denied_socks5_git_ssh_and_leak_blocked() {
    let events = [
        sample_event(
            "ev-deny-403",
            "evil.example",
            ServiceProtocol::Https,
            EgressTrafficDecision::Denied,
            Some(403),
        ),
        sample_event(
            "ev-socks",
            "proxy.example",
            ServiceProtocol::Socks5,
            EgressTrafficDecision::Allowed,
            None,
        ),
        sample_event(
            "ev-leak",
            "pastebin.example",
            ServiceProtocol::Https,
            EgressTrafficDecision::PlaceholderLeakBlocked,
            Some(403),
        ),
        sample_event(
            "ev-ssh",
            "github.com",
            ServiceProtocol::GitSsh,
            EgressTrafficDecision::GitSshSigned,
            None,
        ),
    ];

    let summary = TrafficSummary::from_events(events.iter());
    assert_eq!(summary.denied, 1);
    assert_eq!(summary.allowed, 1);
    assert_eq!(summary.leak_blocked, 1);
    assert_eq!(summary.git_ssh_signed, 1);

    // 403 Denied renders unmistakable red Denied pill, Leak Blocked renders bright red pill.
    assert_eq!(
        verdict_pill(EgressTrafficDecision::Denied),
        ("Denied", "verdict-denied")
    );
    assert_eq!(
        verdict_pill(EgressTrafficDecision::PlaceholderLeakBlocked),
        ("Leak Blocked", "verdict-leak-blocked")
    );

    let mut filter = TrafficFilter {
        protocol: ProtocolFilter::Socks5,
        ..TrafficFilter::default()
    };
    assert_eq!(events.iter().filter(|ev| filter.is_match(ev)).count(), 1);

    filter.protocol = ProtocolFilter::All;
    filter.verdicts.insert(VerdictFilter::LeakBlocked);
    assert_eq!(
        events
            .iter()
            .filter(|ev| filter.is_match(ev))
            .map(|ev| ev.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["ev-leak"]
    );

    filter.verdicts.clear();
    filter.search = "github".into();
    assert_eq!(
        events.iter().filter(|ev| filter.is_match(ev)).count(),
        4 // matched_rule_label is "GitHub API" on all sample events
    );
}

#[test]
fn build_rule_from_event_produces_valid_allow_deny_and_inject_rules() {
    let https_event = sample_event(
        "ev-42",
        "api.github.com",
        ServiceProtocol::Https,
        EgressTrafficDecision::Denied,
        Some(403),
    );
    let allow = build_rule_from_event(&https_event, QuickRuleAction::Allow);
    allow.ensure_valid().expect("valid allow rule");
    assert_eq!(
        allow.matcher.destination,
        DestinationPattern::Host {
            name: "api.github.com".into()
        }
    );
    assert_eq!(allow.matcher.methods, vec![HttpMethod::Post]);
    assert_eq!(
        allow.matcher.paths,
        vec![PathPattern::Prefix {
            value: "/repos/org/repo/pulls".into()
        }]
    );

    let inject = build_rule_from_event(
        &https_event,
        QuickRuleAction::BindCredential {
            slot: "github_token".into(),
            placement: InjectionPlacement::Bearer,
        },
    );
    inject.ensure_valid().expect("valid inject rule");
    assert!(matches!(
        inject.action,
        EgressAction::InterceptAndInject { ref injections } if injections[0].credential_slot == "github_token"
    ));

    let ssh_event = sample_event(
        "ev-ssh",
        "github.com",
        ServiceProtocol::GitSsh,
        EgressTrafficDecision::GitSshDenied,
        None,
    );
    let ssh_allow = build_rule_from_event(&ssh_event, QuickRuleAction::Allow);
    ssh_allow.ensure_valid().expect("valid ssh rule");
    assert_eq!(
        ssh_allow.matcher.git_ssh.as_ref().unwrap().allowed_users,
        vec!["git"]
    );

    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2_048), "2.0 KB");
    assert!(format_time_hms(1_781_533_800_123).ends_with(".123"));
}
