//! Conversions between `EgressRuleDraft` and wire `EgressRule`, preserving extra injections and proxies.

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, EnsureValid, GitSshMatch,
    InjectionPlacement, InjectionSpec, ServiceProtocol,
};

use super::rule_draft::EgressRuleDraft;

impl EgressRuleDraft {
    /// Builds a draft from an existing `EgressRule`, preserving extra injections and upstream proxy.
    pub fn from_rule(rule: &EgressRule) -> Self {
        let mut draft = Self {
            id: rule.id.clone(),
            label: rule.label.clone(),
            enabled: rule.enabled,
            protocol: rule.matcher.protocol,
            ports: rule
                .matcher
                .ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            methods: rule.matcher.methods.clone(),
            paths: rule.matcher.paths.clone(),
            upstream_ca_pem: rule.upstream_ca_pem.clone().unwrap_or_default(),
            upstream_proxy: rule.upstream_proxy.clone(),
            is_new_blank: false,
            ..Self::default()
        };
        (draft.dest_kind, draft.destination) = match &rule.matcher.destination {
            DestinationPattern::Host { name } => ("host".into(), name.clone()),
            DestinationPattern::Subdomains { suffix } => ("subdomains".into(), suffix.clone()),
            DestinationPattern::Ip { address } => ("ip".into(), address.to_string()),
            DestinationPattern::Cidr { address, prefix } => {
                ("cidr".into(), format!("{address}/{prefix}"))
            }
        };
        if let Some(git) = &rule.matcher.git_ssh {
            draft.git_allowed_users = git.allowed_users.join(", ");
            draft.git_known_hosts.clone_from(&git.known_hosts);
            draft.git_allow_unbound_host_key = git.allow_unbound_host_key;
            draft.git_key_purpose = git.key_purpose;
            draft.git_url_aliases = git.url_aliases.join(", ");
        }
        match &rule.action {
            EgressAction::Allow => draft.action_kind = "allow".into(),
            EgressAction::Deny => draft.action_kind = "deny".into(),
            EgressAction::Prompt => draft.action_kind = "prompt".into(),
            EgressAction::InterceptAndInject { injections } => {
                draft.action_kind = "inject".into();
                if let Some(first) = injections.first() {
                    draft.apply_primary_injection(first);
                }
                if injections.len() > 1 {
                    draft.extra_injections = injections[1..].to_vec();
                }
            }
        }
        draft
    }

    fn apply_primary_injection(&mut self, first: &InjectionSpec) {
        self.credential_slot.clone_from(&first.credential_slot);
        self.placeholder_format = first.placeholder_format;
        self.scrub_response = first.scrub_response;
        match &first.placement {
            InjectionPlacement::Bearer => self.placement_kind = "bearer".into(),
            InjectionPlacement::Header { name, prefix } => {
                self.placement_kind = "header".into();
                self.header_name.clone_from(name);
                self.header_prefix = prefix.clone().unwrap_or_default();
            }
            InjectionPlacement::Basic { username } => {
                self.placement_kind = "basic".into();
                self.basic_username = username.clone().unwrap_or_default();
            }
            InjectionPlacement::QueryParam { name } => {
                self.placement_kind = "query_param".into();
                self.query_param.clone_from(name);
            }
            InjectionPlacement::PlaceholderSwap {
                header,
                in_query,
                in_body,
            } => {
                self.placement_kind = "placeholder_swap".into();
                self.header_name = header.clone().unwrap_or_default();
                self.placeholder_in_query = *in_query;
                self.placeholder_in_body = *in_body;
            }
            InjectionPlacement::HmacSha256 {
                header,
                timestamp_header,
            } => {
                self.placement_kind = "hmac_sha256".into();
                self.header_name.clone_from(header);
                self.hmac_timestamp_header = timestamp_header.clone().unwrap_or_default();
            }
            InjectionPlacement::AwsSigV4 { service, region } => {
                self.placement_kind = "aws_sigv4".into();
                self.aws_service.clone_from(service);
                self.aws_region.clone_from(region);
            }
            InjectionPlacement::GitSshAgent => {
                self.placement_kind = "git_ssh_agent".into();
            }
        }
    }

    /// Validates and converts the draft back into an `EgressRule`.
    pub fn to_rule(&self) -> Result<EgressRule, String> {
        let dest_text = self.destination.trim().to_ascii_lowercase();
        let destination = match self.dest_kind.as_str() {
            "host" => DestinationPattern::Host { name: dest_text },
            "subdomains" => DestinationPattern::Subdomains { suffix: dest_text },
            "ip" => DestinationPattern::Ip {
                address: dest_text
                    .parse()
                    .map_err(|_| "Enter a valid IP address.".to_owned())?,
            },
            "cidr" => {
                let (addr, prefix) = dest_text
                    .split_once('/')
                    .ok_or_else(|| "Enter CIDR as address/prefix.".to_owned())?;
                DestinationPattern::Cidr {
                    address: addr.parse().map_err(|_| "Invalid CIDR IP.".to_owned())?,
                    prefix: prefix
                        .parse()
                        .map_err(|_| "Invalid CIDR prefix.".to_owned())?,
                }
            }
            _ => return Err("Select a destination type.".into()),
        };
        let ports = self
            .ports
            .split(',')
            .filter(|part| !part.trim().is_empty())
            .map(|part| {
                part.trim()
                    .parse::<u16>()
                    .map_err(|_| "Ports must be 1 to 65535.".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let git_ssh = (self.protocol == ServiceProtocol::GitSsh).then(|| GitSshMatch {
            allowed_users: self
                .git_allowed_users
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            known_hosts: self.git_known_hosts.trim().to_owned(),
            allow_unbound_host_key: self.git_allow_unbound_host_key,
            key_purpose: self.git_key_purpose,
            url_aliases: self
                .git_url_aliases
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        });
        let action = match self.action_kind.as_str() {
            "deny" => EgressAction::Deny,
            "prompt" => EgressAction::Prompt,
            "inject" => {
                let mut injections = vec![InjectionSpec {
                    credential_slot: self.credential_slot.trim().to_owned(),
                    placement: self.build_placement(),
                    placeholder_format: self.placeholder_format,
                    scrub_response: self.scrub_response,
                }];
                injections.extend(self.extra_injections.iter().cloned());
                EgressAction::InterceptAndInject { injections }
            }
            _ => EgressAction::Allow,
        };
        let rule = EgressRule {
            id: self.id.trim().to_owned(),
            label: self.label.trim().to_owned(),
            enabled: self.enabled,
            matcher: EgressMatch {
                destination,
                protocol: self.protocol,
                ports,
                methods: if self.protocol == ServiceProtocol::GitSsh {
                    Vec::new()
                } else {
                    self.methods.clone()
                },
                paths: if self.protocol == ServiceProtocol::GitSsh {
                    Vec::new()
                } else {
                    self.paths.clone()
                },
                git_ssh,
            },
            action,
            upstream_ca_pem: (!self.upstream_ca_pem.trim().is_empty())
                .then(|| self.upstream_ca_pem.trim().to_owned()),
            upstream_proxy: self.upstream_proxy.clone(),
        };
        rule.ensure_valid().map_err(|err| err.to_string())?;
        Ok(rule)
    }

    fn build_placement(&self) -> InjectionPlacement {
        if self.protocol == ServiceProtocol::GitSsh {
            return InjectionPlacement::GitSshAgent;
        }
        match self.placement_kind.as_str() {
            "header" => InjectionPlacement::Header {
                name: self.header_name.trim().to_owned(),
                prefix: (!self.header_prefix.is_empty()).then(|| self.header_prefix.clone()),
            },
            "basic" => InjectionPlacement::Basic {
                username: (!self.basic_username.trim().is_empty())
                    .then(|| self.basic_username.trim().to_owned()),
            },
            "query_param" => InjectionPlacement::QueryParam {
                name: self.query_param.trim().to_owned(),
            },
            "placeholder_swap" => InjectionPlacement::PlaceholderSwap {
                header: (!self.header_name.trim().is_empty())
                    .then(|| self.header_name.trim().to_owned()),
                in_query: self.placeholder_in_query,
                in_body: self.placeholder_in_body,
            },
            "hmac_sha256" => InjectionPlacement::HmacSha256 {
                header: self.header_name.trim().to_owned(),
                timestamp_header: (!self.hmac_timestamp_header.trim().is_empty())
                    .then(|| self.hmac_timestamp_header.trim().to_owned()),
            },
            "aws_sigv4" => InjectionPlacement::AwsSigV4 {
                service: self.aws_service.trim().to_owned(),
                region: self.aws_region.trim().to_owned(),
            },
            "git_ssh_agent" => InjectionPlacement::GitSshAgent,
            _ => InjectionPlacement::Bearer,
        }
    }
}
