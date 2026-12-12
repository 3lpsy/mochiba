use crate::config::{
    ensure_template_shape, parse_worker_config, runtime_layers, validate_description,
};
use mochiba_state::{Gatehouse, ServerError, workers::Template};
use wire_workers::{StoredWorkerTemplate, WorkerTemplate};

pub(super) const KIND: &str = "worker_templates";

/// The template a lease names: a file template, or a stored one built on its file base.
pub(crate) async fn resolve(server: &Gatehouse, id: &str) -> Result<Option<Template>, ServerError> {
    if let Some(template) = server.workers.templates.get(id) {
        return Ok(Some(template.clone()));
    }
    mochiba_state::service::ensure_name(id)?;
    let Some(document) = server.store.get(KIND, id).await? else {
        return Ok(None);
    };
    let value: StoredWorkerTemplate =
        serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
    // A base removed from the file leaves the stored template unusable until it returns.
    match build(server, value) {
        Ok(template) => Ok(Some(template)),
        Err(ServerError::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Applies the file loader's checks, then binds the record to its base's backend driver.
pub(super) fn build(
    server: &Gatehouse,
    value: StoredWorkerTemplate,
) -> Result<Template, ServerError> {
    ensure_template_shape(
        &value.id,
        value.capacity,
        value.lifetime_seconds,
        value.profile_id,
    )?;
    let description = validate_description(value.description)?;
    if value.worker_config.is_empty() || value.worker_config.len() > 65536 {
        return Err(ServerError::Invalid);
    }
    let parsed = parse_worker_config(&value.worker_config)?;
    let base = server
        .workers
        .templates
        .get(&value.base_template_id)
        .ok_or(ServerError::NotFound)?;
    // The base's driver was built for its lifetime (AWS limits, boat.dev TTL); never exceed it.
    if value.lifetime_seconds > base.summary.lifetime_seconds {
        return Err(ServerError::Invalid);
    }
    let (runtime_backend, placement) = runtime_layers(&parsed, base.summary.backend);
    Ok(Template {
        summary: WorkerTemplate {
            id: value.id,
            profile_id: value.profile_id,
            backend: base.summary.backend,
            display_provider: base.summary.display_provider.clone(),
            capacity: value.capacity,
            lifetime_seconds: value.lifetime_seconds,
            runtime_backend,
            placement,
            description,
        },
        driver: base.driver.clone(),
        fingerprint: base.fingerprint.clone(),
        config: value.worker_config,
    })
}
