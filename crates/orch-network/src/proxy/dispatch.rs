use super::connect::{ConnectRequest, handle_connect};
use super::policy_server::PolicyProxyState;
use super::streaming::{
    ForwardTarget, ProxyBody, forward_streaming, proxy_auth_required, text_response,
};
use super::target::{ParsedTarget, parse_proxy_target};
use crate::policy::PolicyDecision;
use crate::prompt::{PromptGrant, SessionGrantKey};
use crate::{NetworkError, Resolver};
use http::header::PROXY_AUTHORIZATION;
use http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, watch};

pub(super) async fn handle_request(
    mut req: Request<Incoming>,
    state: Arc<PolicyProxyState>,
    shutdown: watch::Receiver<bool>,
    single_use_exhausted: Arc<AtomicBool>,
    conn_permit: Arc<Mutex<Option<OwnedSemaphorePermit>>>,
) -> Response<ProxyBody> {
    if single_use_exhausted.load(Ordering::Acquire) {
        return text_response(
            StatusCode::FORBIDDEN,
            "single-use network grant exhausted",
            true,
        );
    }
    let supplied = req
        .headers_mut()
        .remove(PROXY_AUTHORIZATION)
        .and_then(|value| value.to_str().ok().map(str::to_owned))
        .unwrap_or_default();
    if !is_ct_equal(supplied.as_bytes(), state.authorization.as_bytes()) {
        return proxy_auth_required();
    }
    let Ok(parsed) = parse_proxy_target(&req) else {
        return text_response(StatusCode::BAD_REQUEST, "invalid proxy target", true);
    };
    let addresses = match resolve_once(&state.resolver, &parsed.host).await {
        Ok(addresses) if !addresses.is_empty() => addresses,
        Ok(_) | Err(_) => {
            return text_response(StatusCode::BAD_GATEWAY, "DNS resolution failed", true);
        }
    };
    let grant = match authorize(&state, &parsed, &addresses).await {
        Ok(grant) => grant,
        Err(NetworkError::Denied | NetworkError::Timeout | NetworkError::Capacity) => {
            return text_response(StatusCode::FORBIDDEN, "network access denied", true);
        }
        Err(_) => return text_response(StatusCode::BAD_GATEWAY, "policy evaluation failed", true),
    };
    let (dial_addresses, dial_port) = resolve_dial_target(&state, addresses, parsed.port);
    if parsed.is_connect {
        let Some(permit) = conn_permit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return text_response(StatusCode::FORBIDDEN, "connection permit unavailable", true);
        };
        return handle_connect(
            req,
            ConnectRequest {
                host: parsed.host,
                port: parsed.port,
                dial_port,
                addresses: dial_addresses,
                grant,
            },
            state,
            shutdown,
            permit,
        );
    }
    let close_after = grant == PromptGrant::Once;
    if close_after {
        single_use_exhausted.store(true, Ordering::Release);
    }
    let target = ForwardTarget {
        scheme: "http",
        host: parsed.host,
        port: parsed.port,
        dial_port,
        path_and_query: parsed.path_and_query.unwrap_or_else(|| "/".into()),
        addresses: dial_addresses,
    };
    match forward_streaming(req, target, &state.upstream_roots, close_after).await {
        Ok(response) => response,
        Err(NetworkError::Denied) => {
            text_response(StatusCode::FORBIDDEN, "network access denied", close_after)
        }
        Err(NetworkError::Timeout) => {
            text_response(StatusCode::GATEWAY_TIMEOUT, "upstream timeout", close_after)
        }
        Err(_) => text_response(
            StatusCode::BAD_GATEWAY,
            "upstream request failed",
            close_after,
        ),
    }
}

fn resolve_dial_target(
    state: &PolicyProxyState,
    addresses: Vec<IpAddr>,
    port: u16,
) -> (Vec<IpAddr>, u16) {
    #[cfg(test)]
    if let Some(override_addr) = state.test_connect_override {
        return (vec![override_addr.ip()], override_addr.port());
    }
    #[cfg(not(test))]
    let _ = state;
    (addresses, port)
}

async fn resolve_once(
    resolver: &Arc<dyn Resolver>,
    host: &str,
) -> Result<Vec<IpAddr>, NetworkError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    resolver.resolve(host).await
}

async fn authorize(
    state: &PolicyProxyState,
    target: &ParsedTarget,
    addresses: &[IpAddr],
) -> Result<PromptGrant, NetworkError> {
    match state
        .policy
        .evaluate(&target.host, addresses, target.port, target.protocol)
    {
        PolicyDecision::Allow => Ok(PromptGrant::Policy),
        PolicyDecision::Deny => Err(NetworkError::Denied),
        PolicyDecision::Prompt => {
            let broker = state.prompt_broker.as_ref().ok_or(NetworkError::Denied)?;
            let key = SessionGrantKey {
                host: target.host.clone(),
                port: target.port,
                protocol: target.protocol,
            };
            broker.request_access(key, addresses).await
        }
    }
}

pub fn parse_upstream_roots(pems: &[Vec<u8>]) -> Result<Vec<reqwest::Certificate>, NetworkError> {
    use tokio_rustls::rustls::RootCertStore;
    use tokio_rustls::rustls::pki_types::{CertificateDer, pem::PemObject};

    if pems.len() > 16 {
        return Err(NetworkError::Capacity);
    }
    let mut certificates = Vec::new();
    let mut verifier = RootCertStore::empty();
    for pem in pems {
        if pem.len() > 65_536 {
            return Err(NetworkError::Capacity);
        }
        let mut found = 0_usize;
        for entry in CertificateDer::pem_slice_iter(pem) {
            let der = entry
                .map_err(|_| NetworkError::Invalid("upstream CA file is not valid PEM".into()))?;
            verifier
                .add(der.clone())
                .map_err(|_| NetworkError::Invalid("upstream CA certificate is invalid".into()))?;
            certificates
                .push(reqwest::Certificate::from_der(der.as_ref()).map_err(NetworkError::Http)?);
            found += 1;
            if certificates.len() > 64 {
                return Err(NetworkError::Capacity);
            }
        }
        if found == 0 {
            return Err(NetworkError::Invalid(
                "upstream CA file contains no PEM certificates".into(),
            ));
        }
    }
    Ok(certificates)
}

fn is_ct_equal(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(left.ct_eq(right))
}
