use axum::{
    Json,
    extract::{Path, State},
};
use mochiba_extractors::Actor;
use mochiba_providers::{Provider, ProviderAccount};
use mochiba_providers::{ProviderAvailability, ProviderBindings, ProviderService};
use mochiba_sessions::{SessionAdmission, SessionProviderLaunch};
use mochiba_state::{Gatehouse, Revision, ServerError, Versioned};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn providers(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Value>, ServerError> {
    let providers = server.providers(&actor).await?;
    let locked_providers = server.provider_destination_locks().await?;
    let mut output = Vec::with_capacity(providers.len());
    for record in providers {
        let locked = locked_providers.contains(&record.value.id);
        let mut value = serde_json::to_value(record).map_err(|_| ServerError::Unavailable)?;
        value["value"]["is_destination_locked"] = json!(locked);
        output.push(value);
    }
    Ok(Json(json!(output)))
}

pub async fn accounts(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Value>, ServerError> {
    let records = server.provider_accounts(&actor).await?;
    let mut output = Vec::with_capacity(records.len());
    for record in records {
        output.push(server.provider_account_view(&actor, record).await?);
    }
    Ok(Json(json!(output)))
}

/// Administrator read of one provider, in the shape its list and PUT answer.
pub async fn provider(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    mochiba_state::ensure_name(&id)?;
    provider_view(&server, &id).await
}

/// Administrator read of one provider account, whoever owns it.
pub async fn account(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    mochiba_state::ensure_name(&id)?;
    account_view(&server, &actor, &id).await
}

pub async fn put_provider(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<Provider>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    server
        .put_provider(&actor, request.expected_revision, request.value)
        .await?;
    provider_view(&server, &id).await
}

async fn provider_view(server: &Gatehouse, id: &str) -> Result<Json<Value>, ServerError> {
    let (document, value): (_, Provider) = server.document("providers", id).await?;
    let mut value = serde_json::to_value(value).map_err(|_| ServerError::Unavailable)?;
    value["is_destination_locked"] = json!(server.is_provider_destination_locked(id).await?);
    Ok(Json(json!({"revision":document.revision,"value":value})))
}

pub async fn put_account(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<ProviderAccount>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    server
        .put_provider_account(&actor, request.expected_revision, request.value)
        .await?;
    account_view(&server, &actor, &id).await
}

async fn account_view(
    server: &Gatehouse,
    actor: &mochiba_state::Principal,
    id: &str,
) -> Result<Json<Value>, ServerError> {
    let (document, value): (_, ProviderAccount) = server.document("provider_accounts", id).await?;
    Ok(Json(
        server
            .provider_account_view(
                actor,
                Versioned {
                    revision: document.revision,
                    value,
                },
            )
            .await?,
    ))
}

pub async fn models(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    let account = server.visible_provider_account(&actor, &id).await?;
    let (document, provider): (_, Provider) = server
        .document("providers", &account.value.provider_id)
        .await?;
    let credential = server
        .vault()?
        .get(
            mochiba_providers::access(&actor),
            &account.value.credential_id,
        )
        .await?;
    provider.ensure_credential(&credential.metadata, true)?;
    if !account.value.enabled || !provider.enabled || !credential.metadata.is_active {
        return Err(ServerError::Forbidden);
    }
    let is_usable = server
        .is_account_credential_usable(&actor, &account.value)
        .await?;
    Ok(Json(
        json!({"account_id":id,"provider_id":provider.id,"revision":document.revision,"source":"configured","models":provider.models,"is_launch_supported":is_usable && provider.kind.environment_name().is_some() && (provider.kind != mochiba_providers::ProviderKind::Bedrock || provider.bedrock.is_some())}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    envelope: gatehouse_wire::StartSessionEnvelope,
    account_id: String,
}

pub async fn start(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Launch>,
) -> Result<Json<Value>, ServerError> {
    server
        .start_with_provider(&actor, &id, request.envelope, &request.account_id)
        .await?;
    Ok(Json(json!({"accepted":true})))
}

pub async fn session_provider(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    server.session(&actor, &id).await?;
    let record = server.store.get("session_providers", &id).await?;
    Ok(Json(json!({"provider":record.map(|value| value.value)})))
}
