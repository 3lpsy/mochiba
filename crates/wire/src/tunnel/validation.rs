use super::model::{
    MAX_TUNNEL_CHUNK_BYTES, MAX_TUNNEL_CREDIT_BYTES, MIN_PREVIEW_PORT, TunnelEvent,
    TunnelOperation, TunnelRequest, TunnelTarget,
};
use crate::{EnsureValid, ServiceProtocol, ValidationErrors};

fn is_ascii_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

impl EnsureValid for TunnelTarget {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        match self {
            Self::SessionLoopback { port, protocol } => {
                validation.require(
                    *port >= MIN_PREVIEW_PORT,
                    "port",
                    "invalid_port",
                    "session loopback port must be between 1024 and 65535",
                );
                validation.require(
                    matches!(protocol, ServiceProtocol::Http | ServiceProtocol::Tcp),
                    "protocol",
                    "invalid_protocol",
                    "session loopback protocol must be http or tcp",
                );
            }
            Self::ServiceGrant {
                tunnel_id,
                policy_id,
                policy_revision,
                port,
                protocol: _,
            } => {
                validation.require(
                    is_ascii_identifier(tunnel_id),
                    "tunnel_id",
                    "invalid",
                    "tunnel_id must be a valid ASCII identifier",
                );
                validation.require(
                    is_ascii_identifier(policy_id),
                    "policy_id",
                    "invalid",
                    "policy_id must be a valid ASCII identifier",
                );
                validation.require(
                    *policy_revision > 0,
                    "policy_revision",
                    "invalid",
                    "policy_revision must be positive",
                );
                validation.require(*port > 0, "port", "invalid_port", "port must be positive");
            }
        }
        validation.finish()
    }
}

impl EnsureValid for TunnelOperation {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        match self {
            Self::Open {
                grant_id,
                target,
                expires_at_unix_ms,
            } => {
                validation.merge(grant_id.ensure_valid(), "grant_id");
                validation.merge(target.ensure_valid(), "target");
                validation.require(
                    *expires_at_unix_ms > 0,
                    "expires_at_unix_ms",
                    "invalid",
                    "expires_at_unix_ms must be positive",
                );
            }
            Self::Opened => {}
            Self::Data { bytes } => {
                validation.require(
                    !bytes.is_empty() && bytes.len() <= MAX_TUNNEL_CHUNK_BYTES,
                    "bytes",
                    "invalid_size",
                    "tunnel chunks must contain 1 to 65536 bytes",
                );
            }
            Self::Credit { bytes } => {
                validation.require(
                    *bytes > 0 && *bytes <= MAX_TUNNEL_CREDIT_BYTES,
                    "bytes",
                    "invalid_credit",
                    "tunnel credit must be between 1 and 1048576 bytes",
                );
            }
            Self::Close { reason } => {
                if let Some(reason) = reason {
                    validation.require(
                        !reason.is_empty()
                            && reason.len() <= 256
                            && !reason.chars().any(char::is_control),
                        "reason",
                        "invalid",
                        "close reason must be 1 to 256 non-control characters",
                    );
                }
            }
            Self::Revoke { grant_id } => {
                validation.merge(grant_id.ensure_valid(), "grant_id");
            }
        }
        validation.finish()
    }
}

impl EnsureValid for TunnelRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        validation.merge(self.actor_id.ensure_valid(), "actor_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.merge(self.stream_id.ensure_valid(), "stream_id");
        validation.require(
            !matches!(self.operation, TunnelOperation::Opened),
            "operation",
            "invalid_direction",
            "tunnel request cannot carry opened event",
        );
        validation.merge(self.operation.ensure_valid(), "operation");
        validation.finish()
    }
}

impl EnsureValid for TunnelEvent {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.merge(self.stream_id.ensure_valid(), "stream_id");
        validation.require(
            matches!(
                self.operation,
                TunnelOperation::Opened
                    | TunnelOperation::Data { .. }
                    | TunnelOperation::Credit { .. }
                    | TunnelOperation::Close { .. }
            ),
            "operation",
            "invalid_direction",
            "tunnel event may only carry opened, data, credit, or close operations",
        );
        validation.merge(self.operation.ensure_valid(), "operation");
        validation.finish()
    }
}
