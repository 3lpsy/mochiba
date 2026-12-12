use super::input::{Source, sources};
use crate::{ApiError, Client};
use gatehouse_cli::BootstrapArgs;
use gatehouse_wire::{ActorId, CredentialOwner, ProfileId};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Principal {
    actor_id: ActorId,
    is_admin: bool,
}
#[derive(Deserialize)]
struct Versioned {
    value: Value,
}
#[derive(Deserialize)]
struct Page {
    items: Vec<Versioned>,
    next: Option<String>,
}

pub(crate) async fn run(client: &Client, args: &BootstrapArgs) -> Result<Value, ApiError> {
    provision(
        client,
        args,
        sources(args, |name| std::env::var(name).ok())?,
    )
    .await
}

pub(super) async fn provision(
    client: &Client,
    args: &BootstrapArgs,
    inputs: Vec<Source>,
) -> Result<Value, ApiError> {
    let principal: Principal =
        serde_json::from_value(client.request(Method::GET, "/api/v1/me", None).await?)?;
    if !principal.is_admin {
        return Err(ApiError::Invalid(
            "development provisioning requires an administrator",
        ));
    }
    let profile = profile(client, &args.profile).await?;
    let accounts: Vec<Versioned> = serde_json::from_value(
        client
            .request(Method::GET, "/api/v1/provider-accounts", None)
            .await?,
    )?;
    let mut created = Vec::new();
    let mut existing = Vec::new();
    let mut needs_configuration = Vec::new();
    for input in inputs {
        let id = format!("development-{}-{}", input.name, principal.actor_id);
        if let super::input::Material::File(path) = &input.material {
            tracing::info!(harness = input.recipient, auth_source = ?path, "native subscription auth source configured");
        }
        if accounts.iter().any(|account| account.value["id"] == id) {
            if input.is_native() {
                tracing::info!(
                    harness = input.recipient,
                    "existing native account retained; source file was not reimported"
                );
            }
            existing.push(input.label);
            continue;
        }
        provision_source(client, &input, &id, principal.actor_id, profile).await?;
        created.push(input.label);
        if !input.is_enabled {
            needs_configuration.push(input.label);
        }
    }
    Ok(json!({"created":created,"existing":existing,"needs_configuration":needs_configuration}))
}
async fn provision_source(
    client: &Client,
    source: &Source,
    id: &str,
    actor: ActorId,
    profile: ProfileId,
) -> Result<(), ApiError> {
    let provider_id = format!("development-{}", source.provider);
    let providers: Vec<Versioned> = serde_json::from_value(
        client
            .request(Method::GET, "/api/v1/providers", None)
            .await?,
    )?;
    let is_enabled = if let Some(provider) = providers
        .iter()
        .find(|provider| provider.value["id"] == provider_id)
    {
        if provider.value["kind"] != source.kind {
            return Err(ApiError::Invalid(
                "development provider has a different kind; resolve it in Providers",
            ));
        }
        source.is_enabled && provider.value["enabled"] == true
    } else {
        client.request(Method::PUT, &format!("/api/v1/providers/{provider_id}"), Some(&json!({
            "expected_revision":null,"value":{"id":provider_id,"label":source.provider_label,"kind":source.kind,
            "enabled":source.is_enabled,"models":source.models.iter().map(|id|json!({"id":id,"label":id})).collect::<Vec<_>>(),
            "endpoint":if source.provider=="opencode-compatible"{None}else{source.endpoint.as_ref()},
            "endpoints":if source.provider=="opencode-compatible"{vec![json!({"protocol":"open_ai_chat_completions","url":source.endpoint})]}else{vec![]}}
        }))).await?;
        source.is_enabled
    };
    match client
        .request(Method::GET, &format!("/api/v1/credentials/{id}"), None)
        .await
    {
        Ok(_) => {}
        Err(ApiError::Http { status: 404, .. }) => {
            let value = source.value()?;
            client.request(Method::PUT, &format!("/api/v1/credentials/{id}"), Some(&json!({
                "expected_revision":null,
                "metadata":{"ai":{"provider_id":provider_id,"kind":match source.kind{"claude_subscription"=>"claude_subscription","codex_subscription"=>"codex_subscription","open_code_zen"=>"open_code_zen",_=>"api_key"}},"id":id,"label":source.label,"owner":CredentialOwner::User(actor),"is_active":true,
                    "allowed_profiles":[profile],"allowed_harnesses":source.harnesses,
                    "allowed_environment_names":[source.environment],
                    "allowed_deliveries":[{"purpose":if source.is_native(){"harness_auth_file"}else{"harness_environment"},"recipient":source.recipient}]},
                "value":value.as_str()
            }))).await?;
        }
        Err(error) => return Err(error),
    }
    client.request(Method::PUT, &format!("/api/v1/provider-accounts/{id}"), Some(&json!({
        "expected_revision":null,"value":{"id":id,"label":source.label,"provider_id":provider_id,
            "owner":CredentialOwner::User(actor),"enabled":is_enabled,"credential_id":id,"allowed_profiles":[profile]}
    }))).await?;
    Ok(())
}
async fn profile(client: &Client, name: &str) -> Result<ProfileId, ApiError> {
    let mut cursor = None;
    let mut matches = Vec::new();
    for _ in 0..100 {
        let path = cursor.as_ref().map_or_else(
            || "/api/v1/catalog/profiles".to_owned(),
            |cursor: &String| {
                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("after", cursor)
                    .finish();
                format!("/api/v1/catalog/profiles?{query}")
            },
        );
        let page: Page = serde_json::from_value(client.request(Method::GET, &path, None).await?)?;
        for item in page.items {
            if item.value["id"] == name || item.value["name"] == name {
                matches.push(serde_json::from_value::<ProfileId>(
                    item.value["id"].clone(),
                )?);
            }
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    if cursor.is_some() {
        return Err(ApiError::Invalid(
            "profile catalog exceeds provisioning limit; narrow server access",
        ));
    }
    match matches.as_slice() {
        [id] => Ok(*id),
        [] => Err(ApiError::Invalid(
            "provisioning profile is unavailable; set --profile to an authorized profile",
        )),
        _ => Err(ApiError::Invalid("profile name is ambiguous; use its ID")),
    }
}
