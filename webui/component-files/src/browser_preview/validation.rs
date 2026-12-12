use gatehouse_webui_api::{ApiError, CreatePreviewRequest, PreviewTunnel};
use gatehouse_wire::{EnsureValid, MIN_PREVIEW_PORT, RequestId, is_valid_preview_url};

pub(super) const QUICK_PORTS: [u16; 4] = [3000, 5173, 8000, 8080];

/// Defense-in-depth check ensuring preview URLs bound to iframes and links use safe schemes only.
pub(super) fn is_safe_preview_url(url: &str) -> bool {
    is_valid_preview_url(url)
}

/// Builds the keyed fragment identifier that forces Dioxus to remount the iframe on reload.
pub(super) fn preview_frame_key(preview_id: RequestId, reload_nonce: u32) -> String {
    format!("{preview_id}-{reload_nonce}")
}

/// Validates user-entered port and relative path before calling the preview API.
pub(super) fn build_preview_request(
    port_input: &str,
    path_input: &str,
) -> Result<CreatePreviewRequest, String> {
    let trimmed_port = port_input.trim();
    let port: u16 = trimmed_port
        .parse()
        .map_err(|_| format!("Enter a port between {MIN_PREVIEW_PORT} and 65535."))?;
    if port < MIN_PREVIEW_PORT {
        return Err(format!(
            "Enter a port between {MIN_PREVIEW_PORT} and 65535."
        ));
    }

    let trimmed_path = path_input.trim();
    let path = if trimmed_path.is_empty() {
        None
    } else {
        Some(trimmed_path.to_owned())
    };
    let request = CreatePreviewRequest { port, path };
    request.ensure_valid().map_err(|_| {
        "Enter a relative path starting with / without spaces, //, or .. segments.".to_owned()
    })?;
    Ok(request)
}

/// Formats preview API failures into concise, actionable messages.
pub(super) fn format_preview_error(port: u16, error: ApiError) -> String {
    match error {
        ApiError::Unavailable => format!(
            "Could not connect to port {port}. Start a server on 127.0.0.1:{port} and try again."
        ),
        ApiError::Forbidden => "Preview access is denied for this session.".to_owned(),
        ApiError::RuntimeUnavailable => {
            "Session runtime is no longer available. Start a new session.".to_owned()
        }
        ApiError::Invalid => {
            "Enter a port between 1024 and 65535 and a clean relative path starting with /."
                .to_owned()
        }
        other => other.to_string(),
    }
}

/// Resolves the selected preview lease or falls back to the first active lease.
pub(super) fn resolve_active_preview(
    items: &[PreviewTunnel],
    active_id: Option<RequestId>,
) -> Option<&PreviewTunnel> {
    active_id
        .and_then(|id| items.iter().find(|item| item.preview_id == id))
        .or_else(|| items.first())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::SessionId;

    #[test]
    fn build_preview_request_accepts_valid_ports_and_paths() {
        let req = build_preview_request(" 5173 ", "").expect("default root path");
        assert_eq!(req.port, 5173);
        assert_eq!(req.normalized_path(), "/");

        let with_path = build_preview_request("3000", "/app?tab=1").expect("valid query path");
        assert_eq!(with_path.port, 3000);
        assert_eq!(with_path.normalized_path(), "/app?tab=1");
    }

    #[test]
    fn build_preview_request_rejects_privileged_ports_and_unsafe_paths() {
        assert!(build_preview_request("80", "/").is_err());
        assert!(build_preview_request("0", "/").is_err());
        assert!(build_preview_request("abc", "/").is_err());
        assert!(build_preview_request("3000", "no-leading-slash").is_err());
        assert!(build_preview_request("3000", "//evil.example").is_err());
        assert!(build_preview_request("3000", "/../secret").is_err());
        assert!(build_preview_request("3000", "/bad path").is_err());
    }

    #[test]
    fn resolve_active_preview_prefers_selected_and_falls_back_to_first() {
        let session = SessionId::new();
        let first = PreviewTunnel {
            preview_id: RequestId::new(),
            session_id: session,
            port: 3000,
            path: "/".into(),
            url: "about:blank".into(),
            created_at: 100,
            expires_at: 400,
        };
        let second = PreviewTunnel {
            preview_id: RequestId::new(),
            session_id: session,
            port: 5173,
            path: "/docs".into(),
            url: "about:blank".into(),
            created_at: 101,
            expires_at: 401,
        };
        let list = vec![first.clone(), second.clone()];
        assert_eq!(
            resolve_active_preview(&list, Some(second.preview_id)),
            Some(&second)
        );
        assert_eq!(
            resolve_active_preview(&list, Some(RequestId::new())),
            Some(&first)
        );
        assert_eq!(resolve_active_preview(&[], None), None);
    }

    #[test]
    fn preview_url_and_frame_key_helpers_enforce_safe_schemes_and_reload_uniqueness() {
        assert!(is_safe_preview_url("about:blank"));
        assert!(is_safe_preview_url("http://localhost:8082/p/abc/"));
        assert!(is_safe_preview_url("https://preview.example/p/abc/app"));
        assert!(!is_safe_preview_url("javascript:alert(1)"));
        assert!(!is_safe_preview_url(
            "data:text/html,<script>alert(1)</script>"
        ));
        assert!(!is_safe_preview_url("blob:https://preview.example/123"));

        let id = RequestId::new();
        assert_ne!(preview_frame_key(id, 0), preview_frame_key(id, 1));
    }
}
