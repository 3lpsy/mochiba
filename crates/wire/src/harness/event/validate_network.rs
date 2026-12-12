use std::net::IpAddr;

use super::HarnessEvent;
use crate::network::is_host_or_ip;
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, RequestId, TurnId};

pub(super) fn ensure_network_prompt_event(
    validation: &mut ValidationBuilder,
    event: &HarnessEvent,
) {
    match event {
        HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            host,
            port,
            resolved_addresses,
            policy_id,
            policy_revision,
            policy_label,
            expires_at_unix_ms,
            method,
            path,
            git_host_alias,
            ..
        } => {
            ensure_network_prompt_common(validation, *request_id, *turn_id, host, *port);
            validation.require(
                resolved_addresses.len() <= 16,
                "resolved_addresses",
                "too_many",
                "at most 16 resolved addresses",
            );
            for (index, address) in resolved_addresses.iter().enumerate() {
                validation.require(
                    address.parse::<IpAddr>().is_ok(),
                    &format!("resolved_addresses[{index}]"),
                    "invalid",
                    "must be a valid IP address",
                );
            }
            validation.text(policy_id, "policy_id", 128);
            validation.require(
                *policy_revision > 0,
                "policy_revision",
                "invalid",
                "must be positive",
            );
            if let Some(label) = policy_label {
                validation.require(
                    !label.trim().is_empty()
                        && label.len() <= 256
                        && !label.chars().any(char::is_control),
                    "policy_label",
                    "invalid",
                    "must be non-empty, at most 256 bytes, and free of control characters",
                );
            }
            validation.require(
                *expires_at_unix_ms > 0,
                "expires_at_unix_ms",
                "invalid",
                "must be positive",
            );
            if let Some(method) = method {
                validation.require(
                    !method.is_empty()
                        && method.len() <= 16
                        && method.bytes().all(|byte| byte.is_ascii_uppercase()),
                    "method",
                    "invalid",
                    "must be an uppercase ASCII HTTP method",
                );
            }
            if let Some(path) = path {
                validation.require(
                    path.starts_with('/')
                        && path.len() <= 8192
                        && !path.chars().any(char::is_control),
                    "path",
                    "invalid",
                    "must start with '/' and contain no control characters",
                );
            }
            if let Some(alias) = git_host_alias {
                validation.require(
                    !alias.trim().is_empty()
                        && alias.len() <= 256
                        && !alias.chars().any(char::is_control),
                    "git_host_alias",
                    "invalid",
                    "must be non-empty, at most 256 bytes, and free of control characters",
                );
            }
        }
        HarnessEvent::NetworkPromptResolved {
            request_id,
            turn_id,
            host,
            port,
            ..
        } => ensure_network_prompt_common(validation, *request_id, *turn_id, host, *port),
        _ => {}
    }
}

fn ensure_network_prompt_common(
    validation: &mut ValidationBuilder,
    request_id: RequestId,
    turn_id: Option<TurnId>,
    host: &str,
    port: u16,
) {
    validation.merge(request_id.ensure_valid(), "request_id");
    if let Some(turn_id) = turn_id {
        validation.merge(turn_id.ensure_valid(), "turn_id");
    }
    validation.require(
        is_host_or_ip(host),
        "host",
        "invalid",
        "requires an IP or canonical lowercase DNS hostname",
    );
    validation.require(port > 0, "port", "invalid", "must be positive");
}
