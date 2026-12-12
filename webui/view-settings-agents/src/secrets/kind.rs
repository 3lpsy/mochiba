use gatehouse_wire::{CredentialPurpose, is_valid_credential_slot};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SecretKind {
    Environment,
    EgressProxy,
    McpServer,
    Git,
    GitHosting,
    Notification,
    Registry,
    Asset,
    Tunnel,
    Observer,
}

impl SecretKind {
    pub(super) const ALL: [(Self, &'static str); 10] = [
        (Self::EgressProxy, "Egress proxy"),
        (Self::Environment, "Environment"),
        (Self::Git, "Git repository"),
        (Self::GitHosting, "Git hosting"),
        (Self::Notification, "Notification"),
        (Self::Registry, "Registry"),
        (Self::Asset, "Asset download"),
        (Self::Tunnel, "Tunnel"),
        (Self::Observer, "Usage observer"),
        (Self::McpServer, "External MCP server"),
    ];

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::EgressProxy => "egress_proxy",
            Self::Environment => "environment",
            Self::McpServer => "mcp_server",
            Self::Git => "git",
            Self::GitHosting => "git_hosting",
            Self::Notification => "notification",
            Self::Registry => "registry",
            Self::Asset => "asset",
            Self::Tunnel => "tunnel",
            Self::Observer => "observer",
        }
    }

    pub(super) fn purpose(self) -> CredentialPurpose {
        match self {
            Self::EgressProxy => CredentialPurpose::EgressInjection,
            Self::Environment => CredentialPurpose::HarnessEnvironment,
            Self::McpServer => CredentialPurpose::McpServer,
            Self::GitHosting => CredentialPurpose::GitHosting,
            Self::Notification => CredentialPurpose::Notification,
            Self::Registry => CredentialPurpose::RegistryPull,
            Self::Asset | Self::Git => CredentialPurpose::AssetFetch,
            Self::Tunnel => CredentialPurpose::Tunnel,
            Self::Observer => CredentialPurpose::AccountObserver,
        }
    }

    pub(super) fn is_harness_scoped(self) -> bool {
        !matches!(self, Self::Git | Self::GitHosting | Self::Notification)
    }

    pub(super) fn is_profile_scoped(self) -> bool {
        self != Self::Notification
    }

    pub(super) fn reference_name(self) -> &'static str {
        match self {
            Self::EgressProxy => "EGRESS_SLOT_SECRET",
            Self::GitHosting => "GIT_HOSTING_AUTH",
            Self::Notification => "NOTIFICATION_AUTH",
            Self::Registry => "REGISTRY_AUTH",
            Self::Asset => "ASSET_AUTH",
            Self::Git => "GIT_AUTH",
            Self::Tunnel => "TUNNEL_AUTH",
            Self::Observer => "OBSERVER_AUTH",
            Self::Environment | Self::McpServer => "",
        }
    }
}

/// Normalizes an egress or Git SSH proxy slot recipient to the Vault delivery contract.
pub(super) fn normalize_slot_recipient(
    raw: &str,
    purpose: CredentialPurpose,
) -> Result<String, String> {
    let trimmed = raw.trim();
    match purpose {
        CredentialPurpose::EgressInjection => {
            if trimmed == "*" || trimmed.eq_ignore_ascii_case("egress:*") {
                return Ok("egress:*".into());
            }
            let bare = trimmed
                .strip_prefix("egress:")
                .or_else(|| trimmed.strip_prefix("slot:"))
                .unwrap_or(trimmed);
            let normalized = bare.to_ascii_lowercase();
            if !is_valid_credential_slot(&normalized) {
                return Err("Credential slot must match [a-z0-9_-]{1,64} or *.".into());
            }
            Ok(format!("egress:{normalized}"))
        }
        CredentialPurpose::GitSshProxy => {
            if let Some(host) = trimmed
                .strip_prefix("forge:")
                .or_else(|| trimmed.strip_prefix("FORGE:"))
            {
                return gatehouse_wire::forge_host_recipient(host).map_err(str::to_owned);
            }
            let bare = trimmed
                .strip_prefix("git-ssh:")
                .or_else(|| trimmed.strip_prefix("slot:"))
                .unwrap_or(trimmed);
            let normalized = bare.to_ascii_lowercase();
            if !is_valid_credential_slot(&normalized) {
                return Err("Git SSH slot must match [a-z0-9_-]{1,64} or forge:<host>.".into());
            }
            Ok(format!("git-ssh:{normalized}"))
        }
        _ => Err("Unsupported slot delivery purpose.".into()),
    }
}

/// Strips `egress:`, `git-ssh:`, or legacy `slot:` prefixes while preserving `forge:<host>`.
pub(super) fn strip_slot_prefix(recipient: &str) -> &str {
    recipient
        .strip_prefix("egress:")
        .or_else(|| recipient.strip_prefix("git-ssh:"))
        .or_else(|| recipient.strip_prefix("slot:"))
        .unwrap_or(recipient)
}

/// Derives a valid `[a-z0-9_-]` credential slot identifier from a label, host, or env var.
pub(super) fn derive_slot_slug(raw: &str, fallback: &str) -> String {
    let derived: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if is_valid_credential_slot(&derived) {
        derived
    } else {
        fallback.to_owned()
    }
}

/// Normalizes a Git hosting recipient from `forge:<host>`, bare `<host>`, `https://...`, or `git:<sha256>`.
pub(super) fn normalize_git_hosting_recipient(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter forge:<host> or an HTTPS repository URL.".into());
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("HTTPS://") {
        let canonical = gatehouse_wire::canonical_git_repository(trimmed).map_err(str::to_owned)?;
        return gatehouse_wire::git_credential_recipient(&canonical).map_err(str::to_owned);
    }
    if let Some(digest) = trimmed.strip_prefix("git:") {
        if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(format!("git:{}", digest.to_ascii_lowercase()));
        }
        return Err("Repository digest recipient must be git:<64-hex>.".into());
    }
    let host = trimmed.strip_prefix("forge:").unwrap_or(trimmed);
    gatehouse_wire::forge_host_recipient(host).map_err(str::to_owned)
}
