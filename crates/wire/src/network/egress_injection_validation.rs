use super::egress::{InjectionPlacement, InjectionSpec, ResolvedEgressBinding};
use crate::profile_secrets::is_valid_credential_slot;
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors, is_valid_aws_region};

fn is_valid_header_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn is_forbidden_injection_header(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "upgrade"
            | "expect"
    )
}

fn is_valid_env_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 256
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl EnsureValid for InjectionPlacement {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        match self {
            Self::Header { name, prefix } => {
                v.require(
                    is_valid_header_name(name) && !is_forbidden_injection_header(name),
                    "name",
                    "invalid",
                    "must be a valid non-framing HTTP header token",
                );
                if let Some(prefix) = prefix {
                    v.require(
                        prefix.len() <= 128 && !prefix.chars().any(char::is_control),
                        "prefix",
                        "invalid",
                        "must be at most 128 bytes without control characters",
                    );
                }
            }
            Self::Basic { username } => {
                if let Some(user) = username {
                    v.require(
                        user.len() <= 256
                            && !user.contains(':')
                            && !user.chars().any(char::is_control),
                        "username",
                        "invalid",
                        "must not contain ':' or control characters",
                    );
                }
            }
            Self::QueryParam { name } => {
                v.require(
                    !name.is_empty()
                        && name.len() <= 128
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
                    "name",
                    "invalid",
                    "must be an ASCII query parameter name",
                );
            }
            Self::PlaceholderSwap { header, .. } => {
                if let Some(name) = header {
                    v.require(
                        is_valid_header_name(name) && !is_forbidden_injection_header(name),
                        "header",
                        "invalid",
                        "must be a valid non-framing HTTP header token",
                    );
                }
            }
            Self::HmacSha256 {
                header,
                timestamp_header,
            } => {
                v.require(
                    is_valid_header_name(header) && !is_forbidden_injection_header(header),
                    "header",
                    "invalid",
                    "must be a valid non-framing HTTP header token",
                );
                if let Some(ts) = timestamp_header {
                    v.require(
                        is_valid_header_name(ts) && !is_forbidden_injection_header(ts),
                        "timestamp_header",
                        "invalid",
                        "must be a valid non-framing HTTP header token",
                    );
                }
            }
            Self::AwsSigV4 { service, region } => {
                v.require(
                    !service.is_empty()
                        && service.len() <= 64
                        && service
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                    "service",
                    "invalid",
                    "must be a lowercase ASCII AWS service name",
                );
                v.require(
                    is_valid_aws_region(region),
                    "region",
                    "invalid",
                    "must be a valid AWS region identifier",
                );
            }
            Self::Bearer | Self::GitSshAgent => {}
        }
        v.finish()
    }
}

impl EnsureValid for InjectionSpec {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_valid_credential_slot(&self.credential_slot),
            "credential_slot",
            "invalid",
            "must match [a-z0-9_-]{1,64}",
        );
        v.merge(self.placement.ensure_valid(), "placement");
        v.finish()
    }
}

impl EnsureValid for ResolvedEgressBinding {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_valid_credential_slot(&self.credential_slot),
            "credential_slot",
            "invalid",
            "must match [a-z0-9_-]{1,64}",
        );
        v.text(&self.credential_id, "credential_id", 128);
        v.require(
            self.credential_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "credential_id",
            "invalid",
            "must be an ASCII identifier",
        );
        v.require(
            self.credential_version > 0,
            "credential_version",
            "invalid",
            "must be positive",
        );
        if let Some(env_name) = &self.environment_name {
            v.require(
                is_valid_env_name(env_name),
                "environment_name",
                "invalid",
                "must be a portable environment identifier",
            );
        }
        if let Some(placeholder) = &self.placeholder {
            v.require(
                (16..=256).contains(&placeholder.len())
                    && !placeholder.chars().any(char::is_control),
                "placeholder",
                "invalid",
                "must be 16 to 256 non-control bytes",
            );
        }
        v.require(
            self.extra_env.len() <= 8,
            "extra_env",
            "too_many",
            "at most 8 extra placeholder environment variables",
        );
        for (idx, (name, value)) in self.extra_env.iter().enumerate() {
            v.require(
                is_valid_env_name(name),
                &format!("extra_env[{idx}].name"),
                "invalid",
                "must be a portable environment identifier",
            );
            v.require(
                (16..=256).contains(&value.len()) && !value.chars().any(char::is_control),
                &format!("extra_env[{idx}].value"),
                "invalid",
                "must be 16 to 256 non-control bytes",
            );
        }
        if let Some(pub_key) = &self.ssh_public_key {
            v.require(
                !pub_key.trim().is_empty()
                    && pub_key.len() <= 16_384
                    && !pub_key.chars().any(char::is_control),
                "ssh_public_key",
                "invalid",
                "must be a non-empty OpenSSH public key up to 16384 bytes without control chars",
            );
        }
        if let Some(lease) = &self.lease {
            v.merge(lease.ensure_valid(), "lease");
        }
        v.finish()
    }
}
