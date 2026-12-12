use super::model::{
    CreatePreviewRequest, MAX_PREVIEW_PATH_BYTES, MIN_PREVIEW_PORT, PreviewTunnel,
    PreviewTunnelList,
};
use crate::{EnsureValid, ValidationErrors};

/// Validates a relative preview path against traversal, whitespace, and authority tricks.
pub fn is_valid_preview_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PREVIEW_PATH_BYTES
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.bytes().any(|b| b.is_ascii_whitespace())
        || path.chars().any(char::is_control)
        || path.contains(['\\', '@'])
    {
        return false;
    }
    let path_only = path.split(['?', '#']).next().unwrap_or(path);
    for segment in path_only.split('/') {
        if segment == "." || segment == ".." {
            return false;
        }
        let lower = segment.to_ascii_lowercase();
        if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
            return false;
        }
    }
    true
}

/// Allowlists preview URLs to `about:blank` or canonical `http://`/`https://` origins.
pub fn is_valid_preview_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 || url.chars().any(char::is_control) {
        return false;
    }
    if url == "about:blank" {
        return true;
    }
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
    })
}

impl EnsureValid for CreatePreviewRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        validation.require(
            self.port >= MIN_PREVIEW_PORT,
            "port",
            "invalid_port",
            "preview port must be between 1024 and 65535",
        );
        validation.require(
            is_valid_preview_path(self.normalized_path()),
            "path",
            "invalid_path",
            "preview path must be a clean relative path",
        );
        validation.finish()
    }
}

impl EnsureValid for PreviewTunnel {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        validation.merge(self.preview_id.ensure_valid(), "preview_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.require(
            self.port >= MIN_PREVIEW_PORT,
            "port",
            "invalid_port",
            "preview port must be between 1024 and 65535",
        );
        validation.require(
            is_valid_preview_path(&self.path),
            "path",
            "invalid_path",
            "preview path must be a clean relative path",
        );
        validation.require(
            is_valid_preview_url(&self.url),
            "url",
            "invalid_url",
            "preview URL must be about:blank or an http(s) URL",
        );
        validation.require(
            self.expires_at >= self.created_at,
            "expires_at",
            "invalid_range",
            "preview expiry must not precede creation",
        );
        validation.finish()
    }
}

impl EnsureValid for PreviewTunnelList {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        validation.require(
            self.items.len() <= 64,
            "items",
            "too_many",
            "at most 64 preview tunnels",
        );
        for (index, item) in self.items.iter().enumerate() {
            validation.merge(item.ensure_valid(), &format!("items[{index}]"));
        }
        if let Some(reason) = &self.unavailable_reason {
            validation.require(
                !reason.is_empty() && reason.len() <= 512 && !reason.chars().any(char::is_control),
                "unavailable_reason",
                "invalid",
                "unavailable reason must be 1 to 512 non-control characters",
            );
        }
        validation.finish()
    }
}
