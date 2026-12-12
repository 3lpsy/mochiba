use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, HttpMethod, InjectionPlacement,
    InjectionSpec, PathPattern, PlaceholderFormat, ServiceProtocol,
};
use mochiba_providers::ProviderEgressDescriptor;
use mochiba_state::ServerError;

/// Appends an auto-synthesized `InterceptAndInject` rule for an AI provider if not already defined.
pub(super) fn ensure_provider_rule(
    rules: &mut Vec<EgressRule>,
    descriptor: &ProviderEgressDescriptor,
) {
    let already_defined = rules.iter().any(|rule| {
        rule.enabled
            && matches!(
                &rule.action,
                EgressAction::InterceptAndInject { injections }
                if injections.iter().any(|inj| inj.credential_slot == descriptor.slot)
            )
    });
    if already_defined {
        return;
    }
    rules.push(EgressRule {
        id: format!("auto-provider-{}", descriptor.slot),
        label: format!("Provider ({})", descriptor.slot),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: descriptor.host.clone(),
            },
            protocol: descriptor.protocol,
            ports: vec![descriptor.port],
            methods: vec![HttpMethod::Post, HttpMethod::Get],
            paths: vec![PathPattern::Prefix {
                value: descriptor.path_prefix.clone(),
            }],
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: descriptor.slot.clone(),
                placement: descriptor.placement.clone(),
                placeholder_format: descriptor.placeholder_format,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    });
}

/// Resolves the exact Vault recipient (`git-ssh:<slot>` or host-verified `forge:<host>`) for SSH.
pub(super) fn resolve_git_ssh_recipient(
    deliveries: &[gatehouse_vault::Delivery],
    rules: &[EgressRule],
    slot: &str,
) -> Result<String, ServerError> {
    let slot_recipient = format!("git-ssh:{slot}");
    if deliveries.iter().any(|d| {
        d.purpose == gatehouse_wire::CredentialPurpose::GitSshProxy && d.recipient == slot_recipient
    }) {
        return Ok(slot_recipient);
    }
    // Collect all enabled GitSsh target hosts that reference this credential slot.
    let hosts: Vec<String> = rules
        .iter()
        .filter(|r| {
            r.enabled
                && r.matcher.protocol == ServiceProtocol::GitSsh
                && matches!(
                    &r.action,
                    EgressAction::InterceptAndInject { injections }
                    if injections.iter().any(|inj| {
                        inj.credential_slot == slot
                            && matches!(inj.placement, InjectionPlacement::GitSshAgent)
                    })
                )
        })
        .filter_map(|r| match &r.matcher.destination {
            DestinationPattern::Host { name } => Some(name.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let Some(first_host) = hosts.first() else {
        return Err(ServerError::Forbidden);
    };
    if hosts.iter().any(|h| h != first_host) {
        return Err(ServerError::Forbidden);
    }
    let forge_recipient = format!("forge:{first_host}");
    if deliveries.iter().any(|d| {
        d.purpose == gatehouse_wire::CredentialPurpose::GitSshProxy
            && d.recipient.eq_ignore_ascii_case(&forge_recipient)
    }) {
        return Ok(forge_recipient);
    }
    Err(ServerError::Forbidden)
}

pub(super) fn mint_placeholder(format: PlaceholderFormat) -> Result<String, ServerError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ServerError::Unavailable)?;
    Ok(format!("{}{}", format.prefix(), hex::encode(bytes)))
}
