use crate::{Error, ssrf::OutboundHttpPolicy};
use url::Url;

/// Validates a forge repository name or owner slug to block path traversal and encoding tricks.
pub fn is_valid_repo_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Checks that two forge URLs share host affinity (same host or known API/web provider pair).
pub fn is_clone_host_affinity_valid(api_base: &Url, target_url: &Url) -> bool {
    let Some(api_host) = api_base.host_str() else {
        return false;
    };
    let Some(target_host) = target_url.host_str() else {
        return false;
    };
    gatehouse_wire::is_git_host_affinity(api_host, target_host)
}

/// Validates and sanitizes an optional forge `web_url` against XSS schemes and host redirects.
pub(super) fn sanitize_web_url(
    policy: &OutboundHttpPolicy,
    api_base: &Url,
    clone_url: &Url,
    raw: Option<&str>,
) -> Option<String> {
    let candidate = raw?.trim();
    let parsed = Url::parse(candidate).ok()?;
    let scheme_ok =
        parsed.scheme() == "https" || (policy.allow_insecure_http && parsed.scheme() == "http");
    if !scheme_ok
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port() == Some(0)
    {
        return None;
    }
    if !(is_clone_host_affinity_valid(clone_url, &parsed)
        || is_clone_host_affinity_valid(api_base, &parsed))
    {
        return None;
    }
    Some(parsed.to_string())
}

pub(super) fn finish_created(
    policy: &OutboundHttpPolicy,
    api_base: &Url,
    raw_clone_url: &str,
    raw_api_url: &str,
    raw_web_url: Option<&str>,
) -> Result<super::CreatedRepository, Error> {
    let canonical_clone =
        gatehouse_wire::canonical_git_repository(raw_clone_url).map_err(|_| Error::Response)?;
    let clone_parsed = Url::parse(&canonical_clone).map_err(|_| Error::Response)?;
    if clone_parsed.scheme() != "https"
        || !is_clone_host_affinity_valid(api_base, &clone_parsed)
        || crate::ssrf::validate_https_url(&clone_parsed, policy).is_err()
    {
        return Err(Error::Response);
    }
    let api_parsed = Url::parse(raw_api_url).map_err(|_| Error::Response)?;
    if !is_clone_host_affinity_valid(api_base, &api_parsed)
        || crate::ssrf::validate_https_url(&api_parsed, policy).is_err()
    {
        return Err(Error::Response);
    }
    let web_url = sanitize_web_url(policy, api_base, &clone_parsed, raw_web_url);
    Ok(super::CreatedRepository {
        clone_url: canonical_clone,
        api_url: api_parsed.to_string(),
        web_url,
    })
}
