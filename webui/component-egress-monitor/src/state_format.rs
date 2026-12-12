use std::net::IpAddr;

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressPlacement, EgressRule,
    EgressTrafficDecision, EgressTrafficEvent, GitSshMatch, HttpMethod, InjectionPlacement,
    InjectionSpec, PathPattern, PlaceholderFormat, ServiceProtocol, SshKeyPurpose,
};

/// One-click rule action initiated from a live traffic row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickRuleAction {
    Allow,
    Deny,
    BindCredential {
        slot: String,
        placement: InjectionPlacement,
    },
}

/// Builds a least-privilege `EgressRule` pre-filled from an observed `EgressTrafficEvent`.
pub fn build_rule_from_event(event: &EgressTrafficEvent, action: QuickRuleAction) -> EgressRule {
    let destination = if let Ok(address) = event.host.parse::<IpAddr>() {
        DestinationPattern::Ip { address }
    } else {
        DestinationPattern::Host {
            name: event.host.to_ascii_lowercase(),
        }
    };
    let methods = event
        .method
        .as_deref()
        .and_then(|value| value.parse::<HttpMethod>().ok())
        .into_iter()
        .collect::<Vec<_>>();
    let paths = event
        .path
        .as_deref()
        .filter(|path| path.starts_with('/') && !path.contains(['\\', '?', '#']))
        .map(|path| PathPattern::Prefix {
            value: path.to_owned(),
        })
        .into_iter()
        .collect::<Vec<_>>();
    let git_ssh = (event.protocol == ServiceProtocol::GitSsh).then(|| GitSshMatch {
        allowed_users: event.ssh_user.clone().into_iter().collect(),
        known_hosts: String::new(),
        allow_unbound_host_key: false,
        key_purpose: SshKeyPurpose::SshAuth,
        url_aliases: Vec::new(),
    });
    let (prefix, egress_action, label_verb) = match action {
        QuickRuleAction::Allow => ("allow", EgressAction::Allow, "Allow"),
        QuickRuleAction::Deny => ("deny", EgressAction::Deny, "Deny"),
        QuickRuleAction::BindCredential { slot, placement } => {
            let spec = InjectionSpec {
                credential_slot: slot,
                placement,
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            };
            (
                "inject",
                EgressAction::InterceptAndInject {
                    injections: vec![spec],
                },
                "Inject",
            )
        }
    };
    let safe_id: String = event
        .event_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        .take(48)
        .collect();
    let rule_id = if safe_id.is_empty() {
        format!("quick-{prefix}-{}", event.port)
    } else {
        format!("quick-{prefix}-{safe_id}")
    };
    EgressRule {
        id: rule_id,
        label: format!("{label_verb} {}:{}", event.host, event.port),
        enabled: true,
        matcher: EgressMatch {
            destination,
            protocol: event.protocol,
            ports: vec![event.port],
            methods,
            paths,
            git_ssh,
        },
        action: egress_action,
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

/// Returns the `(label, css_class)` for a traffic decision pill.
pub const fn verdict_pill(decision: EgressTrafficDecision) -> (&'static str, &'static str) {
    match decision {
        EgressTrafficDecision::Allowed => ("Allowed", "verdict-allowed"),
        EgressTrafficDecision::Denied => ("Denied", "verdict-denied"),
        EgressTrafficDecision::Prompted => ("Prompted", "verdict-prompted"),
        EgressTrafficDecision::Injected => ("Injected", "verdict-injected"),
        EgressTrafficDecision::Scrubbed => ("Scrubbed", "verdict-scrubbed"),
        EgressTrafficDecision::PlaceholderLeakBlocked => ("Leak Blocked", "verdict-leak-blocked"),
        EgressTrafficDecision::GitSshSigned => ("Git SSH", "verdict-git-ssh"),
        EgressTrafficDecision::GitSshDenied => ("SSH Denied", "verdict-denied"),
    }
}

/// Formats protocol labels consistently across rows and details.
pub const fn protocol_label(protocol: ServiceProtocol) -> &'static str {
    match protocol {
        ServiceProtocol::Tcp => "TCP",
        ServiceProtocol::Http => "HTTP",
        ServiceProtocol::Https => "HTTPS",
        ServiceProtocol::Ws => "WS",
        ServiceProtocol::Wss => "WSS",
        ServiceProtocol::Socks5 => "SOCKS5",
        ServiceProtocol::GitSsh => "Git SSH",
    }
}

/// Formats placement labels consistently.
pub const fn placement_label(placement: EgressPlacement) -> &'static str {
    match placement {
        EgressPlacement::Auto => "Auto",
        EgressPlacement::Orchestrator => "Orchestrator",
        EgressPlacement::Gatehouse => "Gatehouse",
    }
}

/// Formats Unix millisecond timestamps as compact `HH:MM:SS.mmm` UTC.
pub fn format_time_hms(unix_ms: u64) -> String {
    let total_secs = unix_ms / 1_000;
    let ms = unix_ms % 1_000;
    let hours = (total_secs / 3_600) % 24;
    let minutes = (total_secs / 60) % 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{ms:03}")
}

/// Formats compact byte counters.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1_024 {
        format!("{bytes} B")
    } else if bytes < 1_024 * 1_024 {
        let tenths = bytes.saturating_mul(10) / 1_024;
        format!("{}.{} KB", tenths / 10, tenths % 10)
    } else {
        let tenths = bytes.saturating_mul(10) / (1_024 * 1_024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

/// Extracts known credential slot identifiers matching an HTTP or Git SSH protocol.
pub(crate) fn known_slots_for_protocol(
    credentials: &[gatehouse_webui_api::CredentialRecord],
    protocol: ServiceProtocol,
) -> Vec<String> {
    let is_git_ssh = protocol == ServiceProtocol::GitSsh;
    let mut slots = std::collections::BTreeSet::new();
    for rec in credentials {
        for delivery in &rec.metadata.allowed_deliveries {
            let matched = if is_git_ssh {
                delivery.purpose == gatehouse_wire::CredentialPurpose::GitSshProxy
            } else {
                delivery.purpose == gatehouse_wire::CredentialPurpose::EgressInjection
            };
            if matched {
                let raw = delivery
                    .recipient
                    .strip_prefix("egress:")
                    .or_else(|| delivery.recipient.strip_prefix("git-ssh:"))
                    .or_else(|| delivery.recipient.strip_prefix("slot:"))
                    .unwrap_or(&delivery.recipient);
                if raw != "*" && !raw.starts_with("forge:") {
                    slots.insert(raw.to_owned());
                }
            }
        }
    }
    slots.into_iter().collect()
}

/// Maps a verdict filter to its accent class for the interactive counter-chip strip.
pub(crate) const fn verdict_stat_class(verdict: crate::state::VerdictFilter) -> &'static str {
    match verdict {
        crate::state::VerdictFilter::Allowed => "stat-allowed",
        crate::state::VerdictFilter::Injected => "stat-injected",
        crate::state::VerdictFilter::Denied | crate::state::VerdictFilter::LeakBlocked => {
            "stat-danger"
        }
        crate::state::VerdictFilter::Prompted => "stat-prompted",
        crate::state::VerdictFilter::Scrubbed | crate::state::VerdictFilter::GitSsh => "",
    }
}
