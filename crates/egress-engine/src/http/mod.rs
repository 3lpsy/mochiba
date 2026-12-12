mod authority;
mod connect;
mod connect_parse;
mod forward;
mod forward_body;
mod forward_upstream;
mod redact;
mod sni;
mod upstream_proxy;
mod upstream_socks;
mod websocket;
mod websocket_frames;

#[cfg(test)]
mod tests;

pub use authority::ensure_authority_consistent;
pub(crate) use authority::install_session_allow_rule;
pub use connect::{serve_connect_tunnel, serve_decrypted_http, serve_proxy_connection};
pub use forward::ForwardTarget;
pub use redact::{is_sensitive_header, sanitize_path_for_telemetry};
pub(crate) use redact::{
    sanitize_telemetry_host, sanitize_telemetry_reason, sanitize_telemetry_ssh_user,
};
pub use sni::ensure_sni_matches;
pub use upstream_proxy::{UpstreamDialSpec, build_tls_client_config, dial_upstream};
pub use websocket::compute_websocket_accept;
