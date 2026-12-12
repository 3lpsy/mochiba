use std::path::{Path, PathBuf};

use gatehouse_wire::{RuntimeBackend, RuntimePlacement};
use mochiba_state::{
    ServerError,
    workers::{Registry, Template},
};
use serde::Deserialize;
use serde_json::Value;
use wire_workers::WorkerTemplate;

use crate::adapters::{LoadedAdapter, build_adapter, default_placement};

const MAX_DESCRIPTION_BYTES: usize = 160;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateCatalog {
    endpoint: url::Url,
    server_ca_file: PathBuf,
    templates: Vec<Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    profile_id: gatehouse_wire::ProfileId,
    capacity: u16,
    lifetime_seconds: u64,
    worker_config_file: PathBuf,
    backend: Value,
    #[serde(default)]
    description: Option<String>,
}

pub(super) async fn load_registry(path: &Path) -> Result<Registry, ServerError> {
    let raw = bounded_file(path, 1_048_576).await?;
    let file: TemplateCatalog = serde_json::from_str(&raw).map_err(|_| ServerError::Invalid)?;
    let origin = &file.endpoint;
    if origin.scheme() != "https"
        || origin.host_str().is_none()
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || file.templates.len() > 64
    {
        return Err(ServerError::Invalid);
    }
    let mut registry = Registry {
        endpoint: origin.origin().ascii_serialization(),
        ca: bounded_file(&file.server_ca_file, 65536).await?,
        ..Registry::default()
    };
    if reqwest::Certificate::from_pem_bundle(registry.ca.as_bytes())
        .map_err(|_| ServerError::Invalid)?
        .is_empty()
    {
        return Err(ServerError::Invalid);
    }
    for row in file.templates {
        ensure_template_shape(&row.id, row.capacity, row.lifetime_seconds, row.profile_id)?;
        let description = validate_description(row.description)?;
        let config = bounded_file(&row.worker_config_file, 65536).await?;
        let parsed = parse_worker_config(&config)?;
        let fingerprint = mochiba_state::service::digest(row.backend.to_string().as_bytes());
        let LoadedAdapter {
            kind,
            display_provider,
            driver,
        } = build_adapter(row.backend, row.lifetime_seconds)?;
        let (runtime_backend, placement) = runtime_layers(&parsed, kind);
        let summary = WorkerTemplate {
            id: row.id.clone(),
            profile_id: row.profile_id,
            backend: kind,
            display_provider,
            capacity: row.capacity,
            lifetime_seconds: row.lifetime_seconds,
            runtime_backend,
            placement,
            description,
        };
        if registry
            .templates
            .insert(
                row.id,
                Template {
                    summary,
                    driver,
                    fingerprint,
                    config,
                },
            )
            .is_some()
        {
            return Err(ServerError::Invalid);
        }
    }
    Ok(registry)
}

/// The per-template limits every template obeys, whether it comes from the file or the API.
pub(crate) fn ensure_template_shape(
    id: &str,
    capacity: u16,
    lifetime_seconds: u64,
    profile_id: gatehouse_wire::ProfileId,
) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(id)?;
    if !id.as_bytes()[0].is_ascii_alphanumeric()
        || id.len() > 60
        || !(1..=64).contains(&capacity)
        || !(60..=86400).contains(&lifetime_seconds)
    {
        return Err(ServerError::Invalid);
    }
    gatehouse_wire::EnsureValid::ensure_valid(&profile_id).map_err(|_| ServerError::Invalid)
}

pub(crate) fn parse_worker_config(
    config: &str,
) -> Result<orch_config::OrchestratorConfig, ServerError> {
    let parsed = orch_config::OrchestratorConfig::parse_template(config)
        .map_err(|_| ServerError::Invalid)?;
    // JIT workers share a trust boundary with the harness and must never run Tier 1 injection.
    if parsed.network.egress_credential_injection || parsed.network.is_tls_interception_enabled {
        return Err(ServerError::Invalid);
    }
    Ok(parsed)
}

/// The session runtime a worker config selects, as the template summary reports it.
pub(crate) fn runtime_layers(
    parsed: &orch_config::OrchestratorConfig,
    kind: wire_workers::WorkerBackend,
) -> (Option<RuntimeBackend>, Option<RuntimePlacement>) {
    (
        Some(RuntimeBackend::from(parsed.backend)),
        parsed
            .placement
            .map(RuntimePlacement::from)
            .or_else(|| default_placement(kind)),
    )
}

pub(crate) fn validate_description(
    description: Option<String>,
) -> Result<Option<String>, ServerError> {
    let Some(raw) = description else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DESCRIPTION_BYTES
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(ServerError::Invalid);
    }
    Ok(Some(trimmed.to_owned()))
}

async fn bounded_file(path: &Path, limit: u64) -> Result<String, ServerError> {
    use tokio::io::AsyncReadExt;
    if !path.is_absolute() {
        return Err(ServerError::Invalid);
    }
    let mut text = String::new();
    tokio::fs::File::open(path)
        .await
        .map_err(|_| ServerError::Invalid)?
        .take(limit + 1)
        .read_to_string(&mut text)
        .await
        .map_err(|_| ServerError::Invalid)?;
    if text.is_empty() || text.len() as u64 > limit {
        Err(ServerError::Invalid)
    } else {
        Ok(text)
    }
}
