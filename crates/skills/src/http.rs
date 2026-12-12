use gatehouse_trace_context::{Operation, note_host, note_status, operation_result};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use mochiba_state::{RemoteAssetFetchPolicy, ServerError};
use orch_runtime::SecretString;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap};
use url::{Host, Url};

use crate::{
    fetch::{FetchFailure, ensure_success_status},
    source_url::{ensure_url, is_public},
};

pub(crate) struct HttpResponse {
    pub status: reqwest::StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(crate) async fn fetch_url(
    policy: &RemoteAssetFetchPolicy,
    url: &Url,
    bearer_token: Option<&SecretString>,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<u8>, FetchFailure> {
    let response = fetch_http(policy, url, None, bearer_token, limit, timeout).await?;
    ensure_success_status(response.status)?;
    Ok(response.body)
}

pub(crate) async fn fetch_http(
    policy: &RemoteAssetFetchPolicy,
    url: &Url,
    accept: Option<&str>,
    bearer_token: Option<&SecretString>,
    limit: usize,
    timeout: Duration,
) -> Result<HttpResponse, FetchFailure> {
    operation_result(
        Operation::SkillFetch,
        fetch_http_traced(policy, url, accept, bearer_token, limit, timeout),
    )
    .await
}

async fn fetch_http_traced(
    policy: &RemoteAssetFetchPolicy,
    url: &Url,
    accept: Option<&str>,
    bearer_token: Option<&SecretString>,
    limit: usize,
    timeout: Duration,
) -> Result<HttpResponse, FetchFailure> {
    let validated = ensure_url(url.as_str(), policy).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_url",
            "Remote URL violates fetch policy",
        )
    })?;
    if bearer_token.is_some() && validated.scheme() != "https" && !policy.allow_insecure_http {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "insecure_auth",
            "Bearer credentials require HTTPS",
        ));
    }
    note_host(&validated);
    let client = build_pinned_client(policy, &validated, timeout).await?;
    let mut request = client.get(validated);
    if let Some(accept) = accept {
        request = request.header(ACCEPT, accept);
    }
    if let Some(token) = bearer_token {
        request = request.header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()));
    }
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "timeout",
                "Upstream request timed out",
            )
        } else {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "network_error",
                "Upstream connection or TLS handshake failed",
            )
        }
    })?;
    note_status(response.status().as_u16());
    read_bounded_response(response, limit).await
}

async fn build_pinned_client(
    policy: &RemoteAssetFetchPolicy,
    url: &Url,
    timeout: Duration,
) -> Result<reqwest::Client, FetchFailure> {
    let host_str = url.host_str().ok_or_else(|| {
        FetchFailure::new(ServerError::Invalid, "invalid_url", "URL missing host")
    })?;
    let port = url.port_or_known_default().ok_or_else(|| {
        FetchFailure::new(ServerError::Invalid, "invalid_url", "URL missing port")
    })?;
    // Resolve IPv4/IPv6 literals directly to avoid bracketed IPv6 lookup failures.
    let (addresses, pin_domain): (Vec<SocketAddr>, Option<&str>) = match url.host() {
        Some(Host::Ipv4(ip)) => (vec![SocketAddr::new(IpAddr::V4(ip), port)], None),
        Some(Host::Ipv6(ip)) => (vec![SocketAddr::new(IpAddr::V6(ip), port)], None),
        Some(Host::Domain(domain)) => {
            let resolved =
                tokio::time::timeout(policy.dns_timeout, tokio::net::lookup_host((domain, port)))
                    .await
                    .map_err(|_| {
                        FetchFailure::new(
                            ServerError::AssetRefreshFailed,
                            "dns_timeout",
                            "DNS lookup timed out",
                        )
                    })?
                    .map_err(|_| {
                        FetchFailure::new(
                            ServerError::AssetRefreshFailed,
                            "dns_failed",
                            "DNS lookup failed",
                        )
                    })?
                    .collect();
            (resolved, Some(domain))
        }
        None => {
            return Err(FetchFailure::new(
                ServerError::Invalid,
                "invalid_url",
                "URL missing host",
            ));
        }
    };
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|addr| !is_public(addr.ip()) && !policy.is_private_host_allowed(host_str, port))
    {
        tracing::warn!(
            target: "gatehouse_server::skills::fetch",
            reason = "non_public_address",
            "remote asset fetch rejected"
        );
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "private_network_denied",
            "Target resolved to a disallowed private address",
        ));
    }
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);
    if let Some(domain) = pin_domain {
        builder = builder.resolve_to_addrs(domain, &addresses);
    }
    if let Some(pem) = &policy.extra_ca_pem {
        let certs = reqwest::Certificate::from_pem_bundle(pem.as_bytes()).map_err(|_| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_ca",
                "Configured extra CA PEM is invalid",
            )
        })?;
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build().map_err(|_| {
        FetchFailure::new(
            ServerError::AssetRefreshFailed,
            "client_init_failed",
            "Failed to initialize HTTP client",
        )
    })
}

async fn read_bounded_response(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<HttpResponse, FetchFailure> {
    let status = response.status();
    let headers = response.headers().clone();
    if status.is_redirection() {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "redirect_denied",
            "HTTP redirects are not allowed for remote assets",
        ));
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "size_limit",
            "Remote asset exceeds maximum allowed size",
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "timeout",
                "Upstream response body timed out",
            )
        } else {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "read_error",
                "Failed reading upstream response body",
            )
        }
    })? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(FetchFailure::new(
                ServerError::Invalid,
                "size_limit",
                "Remote asset exceeds maximum allowed size",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}
