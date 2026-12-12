use std::time::Duration;

use mochiba_state::{RemoteAssetFetchPolicy, ServerError};
use orch_runtime::SecretString;
use reqwest::header::WWW_AUTHENTICATE;
use serde::Deserialize;
use url::Url;

use crate::{
    fetch::{FetchFailure, ensure_success_status},
    http::fetch_http,
    source_url::ensure_url,
};

const MAX_TOKEN_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
struct OciTokenResponse {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    access_token: Option<String>,
}

/// Fetch an OCI registry endpoint, performing SSRF-validated Bearer token exchange on 401.
pub(crate) async fn fetch_with_registry_auth(
    policy: &RemoteAssetFetchPolicy,
    url: &Url,
    accept: Option<&str>,
    bearer_token: Option<&SecretString>,
    limit: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, Option<SecretString>), FetchFailure> {
    let response = fetch_http(policy, url, accept, bearer_token, limit, timeout).await?;
    if response.status != reqwest::StatusCode::UNAUTHORIZED {
        ensure_success_status(response.status)?;
        return Ok((response.body, None));
    }
    let Some(header) = response
        .headers
        .get(WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
    else {
        return Err(FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "OCI registry rejected authorization",
        ));
    };
    let token_url = parse_bearer_challenge(header, policy)?;
    // Forward Vault token only when scheme, host, and port all match the registry origin.
    let realm_token = if token_url.scheme() == url.scheme()
        && token_url.host_str() == url.host_str()
        && token_url.port_or_known_default() == url.port_or_known_default()
    {
        bearer_token
    } else {
        None
    };
    let token_response = fetch_http(
        policy,
        &token_url,
        None,
        realm_token,
        MAX_TOKEN_BYTES,
        timeout,
    )
    .await?;
    ensure_success_status(token_response.status)?;
    let parsed: OciTokenResponse = serde_json::from_slice(&token_response.body).map_err(|_| {
        FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "Invalid OCI bearer token response",
        )
    })?;
    let raw_token = parsed.token.or(parsed.access_token).ok_or_else(|| {
        FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "OCI bearer token response missing token",
        )
    })?;
    let exchanged = SecretString::new(raw_token);
    let retried = fetch_http(policy, url, accept, Some(&exchanged), limit, timeout).await?;
    ensure_success_status(retried.status)?;
    Ok((retried.body, Some(exchanged)))
}

pub(crate) fn parse_bearer_challenge(
    header: &str,
    policy: &RemoteAssetFetchPolicy,
) -> Result<Url, FetchFailure> {
    let trimmed = header.trim();
    if trimmed.len() < 7 || !trimmed[..7].eq_ignore_ascii_case("bearer ") {
        return Err(FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "Unsupported OCI authentication challenge",
        ));
    }
    let mut realm = None;
    let mut service = None;
    let mut scope = None;
    for (key, value) in parse_auth_params(&trimmed[7..]) {
        if key.eq_ignore_ascii_case("realm") {
            realm = Some(value);
        } else if key.eq_ignore_ascii_case("service") {
            service = Some(value);
        } else if key.eq_ignore_ascii_case("scope") {
            scope = Some(value);
        }
    }
    let realm = realm.ok_or_else(|| {
        FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "OCI Bearer challenge missing realm",
        )
    })?;
    let mut url = ensure_url(&realm, policy).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_url",
            "OCI Bearer realm violates fetch policy",
        )
    })?;
    if service.is_some() || scope.is_some() {
        let mut query = url.query_pairs_mut();
        if let Some(service) = service {
            query.append_pair("service", &service);
        }
        if let Some(scope) = scope {
            query.append_pair("scope", &scope);
        }
    }
    Ok(url)
}

/// Quote-aware parser for RFC 7235 `auth-param` lists (preserves commas inside quoted values).
fn parse_auth_params(input: &str) -> Vec<(String, String)> {
    let mut params = Vec::new();
    let mut chars = input.chars().peekable();
    while chars.peek().is_some() {
        while chars
            .peek()
            .is_some_and(|ch| ch.is_whitespace() || *ch == ',')
        {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&ch) = chars.peek() {
            if ch == '=' || ch == ',' {
                break;
            }
            key.push(ch);
            chars.next();
        }
        if chars.peek() != Some(&'=') {
            continue;
        }
        chars.next();
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(escaped) = chars.next() {
                        value.push(escaped);
                    }
                } else if ch == '"' {
                    break;
                } else {
                    value.push(ch);
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch == ',' {
                    break;
                }
                value.push(ch);
                chars.next();
            }
            let trimmed = value.trim().to_owned();
            value = trimmed;
        }
        let key = key.trim().to_owned();
        if !key.is_empty() {
            params.push((key, value));
        }
    }
    params
}
