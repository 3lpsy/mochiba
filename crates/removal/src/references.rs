use mochiba_state::{
    Gatehouse, ServerError,
    references::{is_any_document, is_live_session, is_named},
};
use serde_json::Value;

/// Fields whose holder cannot work without the credential; each refuses the credential's delete.
const CREDENTIAL_DEPENDENTS: &[(&str, &[&str])] = &[
    ("provider_accounts", &["credential_id"]),
    ("profiles", &["credential_id"]),
    (
        "git_connections",
        &["api_credential_id", "push_credential_id"],
    ),
    ("skills", &["credential_id"]),
    ("mcp_servers", &["credential_id"]),
    ("notification_destinations", &["credential_id"]),
    ("workspaces", &["credential_id"]),
];

/// Fields whose holder cannot work without the profile; each refuses the profile's delete.
/// Allow-lists (`allowed_profiles` on credentials, tunnels and workspaces, and agent tools'
/// `allowed_target_profiles`) are permissions keyed by id: they never block a delete.
const PROFILE_DEPENDENTS: &[(&str, &[&str])] = &[
    ("provider_accounts", &["allowed_profiles"]),
    ("git_connections", &["profile"]),
    ("worker_templates", &["profile_id"]),
];

pub(crate) async fn is_provider_referenced(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    Ok(is_any_document(server, "provider_accounts", |v| {
        is_named(v, &["provider_id"], id)
    })
    .await?
        || is_any_document(server, "credentials", |v| {
            v.pointer("/policy/metadata/ai/provider_id")
                .and_then(Value::as_str)
                == Some(id)
        })
        .await?
        || is_live_session_provider(server, "provider_id", id).await?)
}

pub(crate) async fn is_account_referenced(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    is_live_session_provider(server, "account_id", id).await
}

pub(crate) async fn is_profile_referenced(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    for (kind, keys) in PROFILE_DEPENDENTS {
        if is_any_document(server, kind, |v| is_named(v, keys, id)).await? {
            return Ok(true);
        }
    }
    let now = mochiba_state::now();
    let is_static = server
        .workers
        .templates
        .values()
        .any(|template| template.summary.profile_id.to_string() == id)
        || server
            .forges
            .entries()
            .any(|(_, connection)| connection.profile.to_string() == id);
    Ok(is_static
        || is_any_document(server, "machines", |v| {
            is_field(v, "profile_id", id) && v.get("is_revoked") != Some(&Value::Bool(true))
        })
        .await?
        || is_any_document(server, "enrollments", |v| {
            is_field(v, "profile_id", id) && v.get("expires_at").and_then(Value::as_u64) > Some(now)
        })
        .await?
        || is_any_document(server, "worker_leases", |v| {
            serde_json::from_value::<mochiba_state::workers::Record>(v.clone()).is_ok_and(
                |record| record.is_live(now) && record.lease.profile_id.to_string() == id,
            )
        })
        .await?
        || is_any_document(server, "sessions", |v| {
            is_live_session(v)
                && v.pointer("/start/request/profile_id")
                    .and_then(Value::as_str)
                    == Some(id)
        })
        .await?)
}

/// Unexpired leases are checked by the vault under its own lock.
pub(crate) async fn is_credential_referenced(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    for (kind, keys) in CREDENTIAL_DEPENDENTS {
        if is_any_document(server, kind, |v| is_named(v, keys, id)).await? {
            return Ok(true);
        }
    }
    is_any_document(server, "sessions", |v| {
        is_live_session(v) && is_named(v, &["credential_id", "egress_credential_ids"], id)
    })
    .await
}

/// A live session launched through a provider account pins the account and its provider.
/// Bindings are keyed by session id.
async fn is_live_session_provider(
    server: &Gatehouse,
    field: &str,
    id: &str,
) -> Result<bool, ServerError> {
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("session_providers", after.as_deref(), 100)
            .await?;
        for document in page.documents {
            if is_field(&document.value, field, id)
                && server
                    .store
                    .get("sessions", &document.id)
                    .await?
                    .is_some_and(|session| is_live_session(&session.value))
            {
                return Ok(true);
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(false);
        }
    }
}

fn is_field(value: &Value, field: &str, id: &str) -> bool {
    value.get(field).and_then(Value::as_str) == Some(id)
}
