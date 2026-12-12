use gatehouse_webui_api::{SessionEndStatus, SessionSummary};

/// Returns true when the viewport is narrower than the mobile shell breakpoint.
pub fn is_phone() -> bool {
    web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .is_some_and(|w| w < 760.0)
}

/// Computes the display title for a session row or topbar header.
pub fn session_label(session: &SessionSummary) -> String {
    if !session.title.trim().is_empty() {
        return session.title.clone();
    }
    session.workspace_label.clone().unwrap_or_else(|| {
        session
            .workspace
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("Session")
            .to_owned()
    })
}

/// Reconciles observed server end status with optimistic local end status.
pub fn effective_end_status(
    observed: Option<SessionEndStatus>,
    local: Option<SessionEndStatus>,
) -> Option<SessionEndStatus> {
    if observed == Some(SessionEndStatus::Ended) {
        observed
    } else {
        local.or(observed)
    }
}
