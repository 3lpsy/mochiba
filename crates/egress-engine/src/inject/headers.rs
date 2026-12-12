use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gatehouse_wire::{InjectionPlacement, InjectionSpec, ServiceProtocol, SessionId};
use http::{HeaderMap, HeaderName, HeaderValue};
use zeroize::Zeroizing;

use super::placeholder::{ActivePlaceholders, contains_subslice};
use super::sigv4::extract_aws_sub_secrets;
use crate::{EgressError, ResolvedSecret, SecretResolver};

/// Secrets injected on an outbound request, retained transiently for response scrubbing.
#[derive(Default)]
pub struct AppliedInjections {
    pub scrub_secrets: Vec<ResolvedSecret>,
    pub injected_slots: Vec<String>,
    pub requires_body_signing: Vec<(InjectionSpec, ResolvedSecret)>,
    pub body_placeholder_swaps: Vec<(Zeroizing<String>, ResolvedSecret)>,
    pub should_scrub_response: bool,
}

/// Ensures cleartext HTTP/WS injection only happens when the rule explicitly targets HTTP/WS.
pub fn ensure_cleartext_injection_allowed(
    actual_protocol: ServiceProtocol,
    rule_protocol: ServiceProtocol,
) -> Result<(), EgressError> {
    let is_cleartext = matches!(actual_protocol, ServiceProtocol::Http | ServiceProtocol::Ws);
    if is_cleartext && rule_protocol != actual_protocol {
        return Err(EgressError::Denied(
            "refusing credential injection over cleartext transport without explicit HTTP/WS rule"
                .into(),
        ));
    }
    Ok(())
}

/// Applies header, Bearer, Basic, query-param, and placeholder-swap injections to an HTTP request.
pub async fn apply_request_injections(
    session_id: SessionId,
    resolver: &dyn SecretResolver,
    injections: &[InjectionSpec],
    placeholders: &ActivePlaceholders,
    headers: &mut HeaderMap,
    query: &mut Option<String>,
) -> Result<AppliedInjections, EgressError> {
    let mut applied = AppliedInjections::default();

    for spec in injections {
        if matches!(spec.placement, InjectionPlacement::GitSshAgent) {
            continue;
        }
        let secret = resolver.resolve(session_id, &spec.credential_slot).await?;
        let secret_str = secret.as_str()?;
        applied.injected_slots.push(spec.credential_slot.clone());
        if spec.scrub_response {
            applied.should_scrub_response = true;
            applied.scrub_secrets.push(secret.clone());
        }

        match &spec.placement {
            InjectionPlacement::Header { name, prefix } => {
                let full = match prefix {
                    Some(p) => Zeroizing::new(format!("{p}{secret_str}")),
                    None => Zeroizing::new(secret_str.to_owned()),
                };
                insert_sensitive_header(headers, name, &full)?;
            }
            InjectionPlacement::Bearer => {
                let full = Zeroizing::new(format!("Bearer {secret_str}"));
                insert_sensitive_header(headers, "authorization", &full)?;
            }
            InjectionPlacement::Basic { username } => {
                let encoded = match username {
                    Some(user) => {
                        let pair = Zeroizing::new(format!("{user}:{secret_str}"));
                        if spec.scrub_response {
                            applied
                                .scrub_secrets
                                .push(ResolvedSecret::from_string(pair.as_str().to_owned()));
                        }
                        Zeroizing::new(STANDARD.encode(pair.as_bytes()))
                    }
                    None if secret_str.contains(':') => {
                        Zeroizing::new(STANDARD.encode(secret_str.as_bytes()))
                    }
                    None => Zeroizing::new(secret_str.to_owned()),
                };
                let full = Zeroizing::new(format!("Basic {}", encoded.as_str()));
                insert_sensitive_header(headers, "authorization", &full)?;
            }
            InjectionPlacement::QueryParam { name } => {
                let encoded_val = percent_encode_query(secret_str);
                let mut pairs: Vec<String> = query
                    .as_deref()
                    .unwrap_or("")
                    .split('&')
                    .filter(|p| !p.is_empty())
                    .filter(|p| p.split_once('=').map_or(*p, |(k, _)| k) != name)
                    .map(ToOwned::to_owned)
                    .collect();
                pairs.push(format!("{name}={encoded_val}"));
                *query = Some(pairs.join("&"));
            }
            InjectionPlacement::PlaceholderSwap {
                header,
                in_query,
                in_body,
            } => {
                let Some(ph) = placeholders.get(&spec.credential_slot) else {
                    return Err(EgressError::SecretUnavailable(format!(
                        "missing placeholder for slot {}",
                        spec.credential_slot
                    )));
                };
                if let Some(header_name) = header {
                    swap_in_header(headers, header_name, ph, secret_str)?;
                } else if !*in_query && !*in_body {
                    swap_in_header(headers, "authorization", ph, secret_str)?;
                }
                if *in_query && let Some(q) = query.as_mut() {
                    let encoded = percent_encode_query(secret_str);
                    *q = q.replace(ph, &encoded);
                }
                if *in_body {
                    applied
                        .body_placeholder_swaps
                        .push((Zeroizing::new(ph.to_owned()), secret));
                }
            }
            InjectionPlacement::HmacSha256 { .. } => {
                applied.requires_body_signing.push((spec.clone(), secret));
            }
            InjectionPlacement::AwsSigV4 { .. } => {
                if spec.scrub_response {
                    for sub in extract_aws_sub_secrets(secret_str) {
                        applied.scrub_secrets.push(sub);
                    }
                }
                applied.requires_body_signing.push((spec.clone(), secret));
            }
            InjectionPlacement::GitSshAgent => {}
        }
    }

    Ok(applied)
}

fn insert_sensitive_header(
    headers: &mut HeaderMap,
    name: &str,
    value: &str,
) -> Result<(), EgressError> {
    let header_name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| EgressError::InvalidPolicy(format!("invalid header name: {name}")))?;
    let mut header_val = HeaderValue::from_str(value)
        .map_err(|_| EgressError::InvalidRequest("secret contains invalid header bytes".into()))?;
    header_val.set_sensitive(true);
    headers.insert(header_name, header_val);
    Ok(())
}

fn swap_in_header(
    headers: &mut HeaderMap,
    header_name: &str,
    placeholder: &str,
    secret: &str,
) -> Result<(), EgressError> {
    let name = HeaderName::from_bytes(header_name.as_bytes())
        .map_err(|_| EgressError::InvalidPolicy(format!("invalid header name: {header_name}")))?;
    let values: Vec<HeaderValue> = headers.get_all(&name).iter().cloned().collect();
    if values.is_empty() {
        return Ok(());
    }
    let mut changed = false;
    let mut updated = Vec::with_capacity(values.len());
    for existing in values {
        if !contains_subslice(existing.as_bytes(), placeholder.as_bytes()) {
            updated.push(existing);
            continue;
        }
        let Ok(raw) = existing.to_str() else {
            return Err(EgressError::InvalidRequest(
                "placeholder present in non-UTF8 header value".into(),
            ));
        };
        let replaced = Zeroizing::new(raw.replace(placeholder, secret));
        let mut val = HeaderValue::from_str(&replaced).map_err(|_| {
            EgressError::InvalidRequest("swapped secret contains invalid header bytes".into())
        })?;
        val.set_sensitive(true);
        updated.push(val);
        changed = true;
    }
    if changed {
        headers.remove(&name);
        for val in updated {
            headers.append(&name, val);
        }
    }
    Ok(())
}

fn percent_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
