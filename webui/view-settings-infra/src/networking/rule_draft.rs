//! Stable-ID rule draft state, service-centric grouping, and ordering helpers.

use std::collections::BTreeMap;

use gatehouse_wire::{
    HttpMethod, InjectionSpec, PathPattern, PlaceholderFormat, RequestId, ServiceProtocol,
    SshKeyPurpose, UpstreamProxyConfig,
};

pub const ALL_HTTP_METHODS: [HttpMethod; 7] = [
    HttpMethod::Get,
    HttpMethod::Post,
    HttpMethod::Put,
    HttpMethod::Patch,
    HttpMethod::Delete,
    HttpMethod::Head,
    HttpMethod::Options,
];

/// Editable draft for one ordered `EgressRule`, keyed strictly by stable `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // Independent rule form checkbox flags.
pub struct EgressRuleDraft {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub dest_kind: String,
    pub destination: String,
    pub protocol: ServiceProtocol,
    pub ports: String,
    pub methods: Vec<HttpMethod>,
    pub paths: Vec<PathPattern>,
    pub action_kind: String,
    pub credential_slot: String,
    pub placement_kind: String,
    pub header_name: String,
    pub header_prefix: String,
    pub basic_username: String,
    pub query_param: String,
    pub placeholder_in_query: bool,
    pub placeholder_in_body: bool,
    pub hmac_timestamp_header: String,
    pub aws_service: String,
    pub aws_region: String,
    pub placeholder_format: PlaceholderFormat,
    pub scrub_response: bool,
    pub extra_injections: Vec<InjectionSpec>,
    pub git_allowed_users: String,
    pub git_known_hosts: String,
    pub git_allow_unbound_host_key: bool,
    pub git_key_purpose: SshKeyPurpose,
    pub git_url_aliases: String,
    pub upstream_ca_pem: String,
    pub upstream_proxy: Option<UpstreamProxyConfig>,
    pub is_new_blank: bool,
}

impl Default for EgressRuleDraft {
    fn default() -> Self {
        Self {
            id: format!("rule-{}", RequestId::new()),
            label: String::new(),
            enabled: true,
            dest_kind: "host".into(),
            destination: String::new(),
            protocol: ServiceProtocol::Https,
            ports: "443".into(),
            methods: Vec::new(),
            paths: Vec::new(),
            action_kind: "allow".into(),
            credential_slot: String::new(),
            placement_kind: "bearer".into(),
            header_name: "x-api-key".into(),
            header_prefix: String::new(),
            basic_username: String::new(),
            query_param: "api_key".into(),
            placeholder_in_query: false,
            placeholder_in_body: true,
            hmac_timestamp_header: String::new(),
            aws_service: "bedrock".into(),
            aws_region: "us-east-1".into(),
            placeholder_format: PlaceholderFormat::Opaque,
            scrub_response: true,
            extra_injections: Vec::new(),
            git_allowed_users: "git".into(),
            git_known_hosts: String::new(),
            git_allow_unbound_host_key: false,
            git_key_purpose: SshKeyPurpose::SshAuth,
            git_url_aliases: String::new(),
            upstream_ca_pem: String::new(),
            upstream_proxy: None,
            is_new_blank: true,
        }
    }
}

impl EgressRuleDraft {
    /// True when this rule requires HTTPS/WSS TLS interception (L7 methods/paths or HTTP injection).
    pub fn is_tls_interception_required(&self) -> bool {
        self.enabled
            && matches!(self.protocol, ServiceProtocol::Https | ServiceProtocol::Wss)
            && (!self.paths.is_empty() || !self.methods.is_empty() || self.action_kind == "inject")
    }

    /// Service grouping key for service-centric display.
    pub fn service_group_key(&self) -> String {
        let dest = self.destination.trim().to_ascii_lowercase();
        if dest.is_empty() {
            "Unassigned destination".into()
        } else {
            dest
        }
    }
}

/// Service-centric group preserving the original ordered indices for drag/reorder operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRuleGroup {
    pub service: String,
    pub rule_indices: Vec<usize>,
}

/// Groups ordered rules by destination service in first-seen order.
pub fn group_rules_by_service(rules: &[EgressRuleDraft]) -> Vec<ServiceRuleGroup> {
    let mut order = Vec::<String>::new();
    let mut map = BTreeMap::<String, Vec<usize>>::new();
    for (idx, rule) in rules.iter().enumerate() {
        let key = rule.service_group_key();
        if !map.contains_key(&key) {
            order.push(key.clone());
        }
        map.entry(key).or_default().push(idx);
    }
    order
        .into_iter()
        .map(|service| ServiceRuleGroup {
            rule_indices: map.remove(&service).unwrap_or_default(),
            service,
        })
        .collect()
}

/// Moves an item from `from` to `to` while preserving stable rule IDs.
pub fn reorder_rules(rules: &mut Vec<EgressRuleDraft>, from: usize, to: usize) {
    if from < rules.len() && to < rules.len() && from != to {
        let item = rules.remove(from);
        rules.insert(to, item);
    }
}
