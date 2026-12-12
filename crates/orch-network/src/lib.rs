//! Session-scoped egress enforcement. Host packet isolation is a separate runtime requirement.
mod backend;
mod enforcer;
mod error;
mod gateway;
mod http;
mod policy;
mod policy_match;
mod prompt;
mod proxy;
mod resolver;

pub use backend::{
    EgressBackendOptions, EgressProxyBackend, EgressProxyLease, PolicyIsolationOptions,
    PolicyProxyBackend, ProxyBackend, is_ssh_socket_reachable,
};
pub use enforcer::{
    AppliedRuleHandle, EnforcementTarget, EnforcerStatus, FirewallCommandOutput,
    FirewallCommandRunner, FirewallEngine, HostPacketEnforcer, NetworkEnforcer,
    SystemFirewallCommandRunner,
};
pub use error::NetworkError;
pub use gateway::ServiceGateway;
pub use http::{HttpRequest, HttpResponse};
pub use policy::{PolicyDecision, PolicyEvaluator};
pub use prompt::{
    NetworkPromptBroker, NetworkPromptHandle, PromptBrokerConfig, PromptGrant, SessionGrantKey,
};
pub use proxy::{
    CertificateAuthority, PolicyProxyConfig, PolicyProxyLease, ProxyLease, parse_upstream_roots,
};
pub use resolver::{Resolver, SystemResolver};

#[cfg(test)]
mod tests;
