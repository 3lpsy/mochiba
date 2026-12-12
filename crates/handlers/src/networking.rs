use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_wire::{
    EgressPresetSummary, EgressSimulateResult, EnsureValid as _, NetworkPolicyDefinition,
    PromoteTrafficRuleRequest, SshHostKeyProbeRequest, SshHostKeyProbeResult, TunnelDefinition,
};
use mochiba_egress_engine::{EgressPreset, probe_ssh_host_key as engine_probe_ssh_host_key};
use mochiba_extractors::Actor;
use mochiba_networking::{
    NetworkCatalog, NetworkPreview, NetworkPromote, NetworkService, PreviewRequest, PreviewResult,
    SimulatePolicyRequest,
};
use mochiba_state::{Gatehouse, Revision, ServerError, Versioned};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn policies(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<Versioned<NetworkPolicyDefinition>>>, ServerError> {
    Ok(Json(server.network_policies(&actor).await?))
}

pub async fn policy(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<NetworkPolicyDefinition>>, ServerError> {
    Ok(Json(server.network_policy(&actor, &id).await?))
}

pub async fn tunnels(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<Versioned<TunnelDefinition>>>, ServerError> {
    Ok(Json(server.network_tunnels(&actor).await?))
}

pub async fn tunnel(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<TunnelDefinition>>, ServerError> {
    Ok(Json(server.network_tunnel(&actor, &id).await?))
}

pub async fn put_policy(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<NetworkPolicyDefinition>>,
) -> Result<Json<Versioned<NetworkPolicyDefinition>>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    server
        .put_network_policy(&actor, request.expected_revision, request.value)
        .await?;
    Ok(Json(server.network_policy(&actor, &id).await?))
}

pub async fn put_tunnel(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<TunnelDefinition>>,
) -> Result<Json<Versioned<TunnelDefinition>>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    server
        .put_network_tunnel(&actor, request.expected_revision, request.value)
        .await?;
    Ok(Json(server.network_tunnel(&actor, &id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteRequest {
    expected_revision: u64,
}

pub async fn delete_policy(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<DeleteRequest>,
) -> Result<Json<Value>, ServerError> {
    server
        .delete_network_policy(&actor, &id, request.expected_revision)
        .await?;
    Ok(Json(json!({"deleted":true})))
}

pub async fn delete_tunnel(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<DeleteRequest>,
) -> Result<Json<Value>, ServerError> {
    server
        .delete_network_tunnel(&actor, &id, request.expected_revision)
        .await?;
    Ok(Json(json!({"deleted":true})))
}

pub async fn preview(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<PreviewRequest>,
) -> Result<Json<PreviewResult>, ServerError> {
    Ok(Json(
        server.preview_network_policy(&actor, &id, request).await?,
    ))
}

pub async fn simulate(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<SimulatePolicyRequest>,
) -> Result<Json<EgressSimulateResult>, ServerError> {
    Ok(Json(server.simulate_network_policy(&actor, request).await?))
}

#[derive(Deserialize)]
pub struct PromoteRuleBody {
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(flatten)]
    pub request: PromoteTrafficRuleRequest,
}

pub async fn promote_rule(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(body): Json<PromoteRuleBody>,
) -> Result<Json<Versioned<NetworkPolicyDefinition>>, ServerError> {
    Ok(Json(
        server
            .promote_rule_from_event(&actor, &id, body.expected_revision, body.request)
            .await?,
    ))
}

#[allow(clippy::unused_async)] // Axum route handlers require async fn.
pub async fn presets(Actor(_actor): Actor) -> Result<Json<Vec<EgressPresetSummary>>, ServerError> {
    Ok(Json(
        EgressPreset::ALL.iter().map(|p| p.summary()).collect(),
    ))
}

/// Admin-only TOFU SSH host key prober for pinning `known_hosts` entries in Git SSH rules.
pub async fn probe_ssh_host_key(
    Actor(actor): Actor,
    Json(request): Json<SshHostKeyProbeRequest>,
) -> Result<Json<SshHostKeyProbeResult>, ServerError> {
    actor.ensure_admin()?;
    request.ensure_valid().map_err(|_| ServerError::Invalid)?;
    let result = engine_probe_ssh_host_key(
        &request.host,
        request.port,
        std::time::Duration::from_secs(5),
    )
    .await
    .map_err(|_| ServerError::Unavailable)?;
    Ok(Json(result))
}
