use thiserror::Error;

/// Errors surfaced by policy compilation, TLS/HTTP/SSH proxying, and egress tunneling.
#[derive(Debug, Error)]
pub enum EgressError {
    #[error("invalid egress policy: {0}")]
    InvalidPolicy(String),
    #[error("invalid egress request: {0}")]
    InvalidRequest(String),
    #[error("egress denied: {0}")]
    Denied(String),
    #[error("secret unavailable for slot: {0}")]
    SecretUnavailable(String),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("upstream error: {0}")]
    Upstream(String),
    #[error("egress tunnel closed")]
    TunnelClosed,
    #[error("SSH agent protocol error: {0}")]
    SshProtocol(String),
    #[error("interactive prompt denied: {0}")]
    PromptDenied(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
}
