use gatehouse_wire::{
    DestinationPattern, EnsureValid, NetworkPolicyMode, NetworkRule, ServiceProtocol,
};

pub const POLICY_MODES: [NetworkPolicyMode; 3] = [
    NetworkPolicyMode::DefaultDeny,
    NetworkPolicyMode::DefaultAllow,
    NetworkPolicyMode::Prompt,
];

pub fn mode_label(mode: NetworkPolicyMode) -> &'static str {
    match mode {
        NetworkPolicyMode::DefaultDeny => "Default deny",
        NetworkPolicyMode::DefaultAllow => "Default allow",
        NetworkPolicyMode::Prompt => "Prompt user",
    }
}

pub fn mode_id(mode: NetworkPolicyMode) -> &'static str {
    match mode {
        NetworkPolicyMode::DefaultDeny => "default_deny",
        NetworkPolicyMode::DefaultAllow => "default_allow",
        NetworkPolicyMode::Prompt => "prompt",
    }
}

pub fn mode_description(mode: NetworkPolicyMode) -> &'static str {
    match mode {
        NetworkPolicyMode::DefaultDeny => {
            "Allow only matching allow rules. Deny rules always win. Unmatched destinations are blocked."
        }
        NetworkPolicyMode::DefaultAllow => {
            "Allow unmatched public destinations. Deny rules always win. Private, loopback, and link-local IPs remain blocked unless explicitly allowed."
        }
        NetworkPolicyMode::Prompt => {
            "Allow matching allow rules and block matching deny rules. Unmatched public destinations hold and prompt the session user to allow once, allow for the session, or deny. Allowlist any endpoints needed during agent startup."
        }
    }
}
#[derive(Clone, PartialEq)]
pub(super) struct RuleDraft {
    pub kind: String,
    pub destination: String,
    pub protocol: ServiceProtocol,
    pub ports: String,
}
impl Default for RuleDraft {
    fn default() -> Self {
        Self {
            kind: "host".into(),
            destination: String::new(),
            protocol: ServiceProtocol::Https,
            ports: "443".into(),
        }
    }
}
impl RuleDraft {
    pub fn from_rule(rule: &NetworkRule) -> Self {
        let (kind, destination) = match &rule.destination {
            DestinationPattern::Host { name } => ("host", name.clone()),
            DestinationPattern::Subdomains { suffix } => ("subdomains", suffix.clone()),
            DestinationPattern::Ip { address } => ("ip", address.to_string()),
            DestinationPattern::Cidr { address, prefix } => ("cidr", format!("{address}/{prefix}")),
        };
        Self {
            kind: kind.into(),
            destination,
            protocol: rule.protocol,
            ports: rule
                .ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
    pub fn rule(&self) -> Result<NetworkRule, String> {
        let text = self.destination.trim().to_lowercase();
        let invalid =
            || "Enter a valid destination and comma-separated ports (1 to 65535).".to_owned();
        let destination = match self.kind.as_str() {
            "host" => DestinationPattern::Host { name: text },
            "subdomains" => DestinationPattern::Subdomains { suffix: text },
            "ip" => DestinationPattern::Ip {
                address: text.parse().map_err(|_| invalid())?,
            },
            "cidr" => {
                let (address, prefix) = text.split_once('/').ok_or_else(invalid)?;
                DestinationPattern::Cidr {
                    address: address.parse().map_err(|_| invalid())?,
                    prefix: prefix.parse().map_err(|_| invalid())?,
                }
            }
            _ => return Err(invalid()),
        };
        let ports = self
            .ports
            .split(',')
            .map(|port| port.trim().parse::<u16>().map_err(|_| invalid()))
            .collect::<Result<Vec<_>, _>>()?;
        let rule = NetworkRule {
            destination,
            protocol: self.protocol,
            ports,
        };
        rule.ensure_valid().map_err(|_| invalid())?;
        Ok(rule)
    }
}
pub fn protocol_name(protocol: ServiceProtocol) -> &'static str {
    match protocol {
        ServiceProtocol::Tcp => "tcp",
        ServiceProtocol::Http => "http",
        ServiceProtocol::Https => "https",
        ServiceProtocol::Ws => "ws",
        ServiceProtocol::Wss => "wss",
        ServiceProtocol::Socks5 => "socks5",
        ServiceProtocol::GitSsh => "git_ssh",
    }
}
pub fn protocol(value: &str) -> ServiceProtocol {
    match value {
        "http" => ServiceProtocol::Http,
        "https" => ServiceProtocol::Https,
        "ws" => ServiceProtocol::Ws,
        "wss" => ServiceProtocol::Wss,
        "socks5" => ServiceProtocol::Socks5,
        "git_ssh" => ServiceProtocol::GitSsh,
        _ => ServiceProtocol::Tcp,
    }
}
