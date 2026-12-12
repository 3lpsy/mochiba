use crate::ApiRequest;

/// Anti-CSRF header sent with every mutating browser request.
pub(crate) const CSRF_HEADER: &str = "X-CSRF-Token";

/// Normalizes a server base URL by stripping trailing slashes.
pub(crate) fn base(url: &str) -> String {
    url.trim_end_matches('/').to_owned()
}

/// Joins `base` with the request's path and optional query string.
pub(crate) fn join(base: &str, request: &ApiRequest) -> String {
    let suffix = request.path_and_query();
    if base.is_empty() {
        return suffix;
    }
    if suffix.starts_with('/') {
        format!("{base}{suffix}")
    } else {
        format!("{base}/{suffix}")
    }
}
