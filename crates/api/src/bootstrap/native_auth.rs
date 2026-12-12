use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct Snapshot<'a> {
    #[serde(rename = "claudeAiOauth", borrow)]
    oauth: Tokens<'a>,
}

#[derive(Deserialize)]
struct Tokens<'a> {
    #[serde(rename = "expiresAt")]
    expires_at: Option<u64>,
    #[serde(rename = "refreshToken", borrow)]
    refresh_token: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Diagnostic {
    pub expires_at_unix_ms: Option<u64>,
    pub is_access_token_expired: Option<bool>,
    pub has_refresh_token: bool,
}

pub(super) fn inspect(value: &str, now_unix_ms: u128) -> Option<Diagnostic> {
    let snapshot: Snapshot<'_> = serde_json::from_str(value).ok()?;
    Some(Diagnostic {
        expires_at_unix_ms: snapshot.oauth.expires_at,
        is_access_token_expired: snapshot
            .oauth
            .expires_at
            .map(|expires| u128::from(expires) <= now_unix_ms),
        has_refresh_token: snapshot
            .oauth
            .refresh_token
            .is_some_and(|token| !token.is_empty()),
    })
}

pub(super) fn report(value: &str) {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return;
    };
    if let Some(state) = inspect(value, now.as_millis()) {
        tracing::info!(expires_at_unix_ms = ?state.expires_at_unix_ms,
            is_access_token_expired = ?state.is_access_token_expired,
            has_refresh_token = state.has_refresh_token,
            "Claude subscription snapshot import metadata");
    } else {
        tracing::info!("Claude subscription snapshot import metadata unavailable");
    }
}
