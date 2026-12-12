//! Transport-agnostic credentialless egress engine, policy compiler, and tunnel forwarder.

mod ca;
mod engine;
mod error;
mod forwarder;
mod frame;
mod http;
mod inject;
mod local_listeners;
mod local_listeners_ssh;
mod policy;
mod presets;
mod resolver;
mod socks5;
mod ssh;
mod telemetry;
mod traits;
mod tunnel;

#[cfg(test)]
mod tests;

pub use ca::SessionCaBundle;
pub use engine::{EgressEngine, EgressSessionContext, serve_egress_tunnel};
pub use error::EgressError;
pub use forwarder::{EgressTunnelForwarder, ForwarderConfig, ForwarderEndpoints};
pub use frame::{TunnelFrame, TunnelFrameKind, TunnelProtocol};
pub use http::{
    ForwardTarget, UpstreamDialSpec, build_tls_client_config, compute_websocket_accept,
    dial_upstream, ensure_authority_consistent, ensure_sni_matches, is_sensitive_header,
    sanitize_path_for_telemetry,
};
pub use inject::{
    ActivePlaceholders, PlaceholderScanBody, ResponseScrubber, ScrubbedBody,
    ensure_cleartext_injection_allowed,
};
pub use local_listeners::{LocalEgressListeners, LocalListenerConfig};
pub use policy::{
    CompiledEgressPolicy, EgressEvalInput, EgressEvalOutcome, EvalMethod, ShadowedRuleWarning,
    canonical_path, compile_policy, fully_percent_decoded, is_path_match, simulate_policy,
};
pub use presets::{EgressPreset, preset_rules};
pub use resolver::{EgressResolver, SystemEgressResolver, enumerate_host_ips, resolve_and_pin};
pub use ssh::{
    GeneratedGitSshFiles, GitSshTunnelBinding, KnownHosts, SshSigningKey, collect_git_ssh_targets,
    probe_ssh_host_key, probe_ssh_stream, ssh_fingerprint_sha256, validate_sshsig_git,
    verify_ssh_signature, write_git_ssh_files,
};
pub use telemetry::{BatchingEventSink, EgressTrafficBatchPayload, NullEventSink};
pub use traits::{
    EgressEventSink, EgressTunnelTransport, PromptDecider, PromptDecisionRequest, ResolvedSecret,
    SecretResolver,
};
pub use tunnel::{serve_tunnel_loop, start_forwarder};
