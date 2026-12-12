use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{EnsureValid, HarnessEvent};
use orch_driver::DriverError;
use orch_opencode_wire::ModelRef;
use reqwest::{Method, StatusCode};
use serde_json::Value;

use super::OpenCodeHttp;
use crate::error;

// The endpoint includes model metadata for unconnected providers as well.
const MAX_PROVIDER_CATALOG_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct ModelCatalog {
    pub(crate) models: Vec<String>,
    pub(crate) defaults: BTreeMap<String, String>,
    pub(crate) efforts: BTreeMap<String, Vec<gatehouse_wire::Effort>>,
}

impl OpenCodeHttp {
    pub(crate) async fn models(
        &self,
        directory: &str,
        selected: Option<&str>,
    ) -> Result<ModelCatalog, DriverError> {
        let mut url = self.url(&["provider"])?;
        url.query_pairs_mut().append_pair("directory", directory);
        let body = self
            .bounded(
                self.request(Method::GET, url),
                &[StatusCode::OK],
                MAX_PROVIDER_CATALOG_BYTES,
                "model discovery",
            )
            .await?;
        let response: Value = serde_json::from_slice(&body)
            .map_err(|_| error::protocol("invalid model catalog JSON"))?;
        connected_models(&response, selected)
    }
}

fn connected_models(response: &Value, selected: Option<&str>) -> Result<ModelCatalog, DriverError> {
    let connected = response
        .get("connected")
        .and_then(Value::as_array)
        .ok_or_else(|| error::protocol("model catalog has no connected providers"))?
        .iter()
        .map(|id| {
            id.as_str()
                .ok_or_else(|| error::protocol("invalid connected provider ID"))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let providers = response
        .get("all")
        .and_then(Value::as_array)
        .ok_or_else(|| error::protocol("model catalog has no providers"))?;
    let mut models = BTreeSet::new();
    let mut defaults = BTreeMap::new();
    let mut efforts = BTreeMap::new();
    for provider in providers {
        let id = provider
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| error::protocol("model catalog has invalid provider ID"))?;
        if !connected.contains(id) || selected.is_some_and(|value| value != id) {
            continue;
        }
        let entries = provider
            .get("models")
            .and_then(Value::as_object)
            .ok_or_else(|| error::protocol("model catalog has invalid model map"))?;
        if let Some(default) = response
            .get("default")
            .and_then(|value| value.get(id))
            .and_then(Value::as_str)
            && entries.contains_key(default)
        {
            defaults.insert(id.to_owned(), format!("{id}/{default}"));
        }
        for model in entries.keys() {
            let value = format!("{id}/{model}");
            ModelRef::parse(&value).map_err(error::wire)?;
            HarnessEvent::ModelChanged {
                model: value.clone(),
            }
            .ensure_valid()?;
            let variants = entries[model]["variants"]
                .as_object()
                .into_iter()
                .flat_map(|variants| variants.keys())
                .filter_map(|key| {
                    serde_json::from_value::<gatehouse_wire::Effort>(Value::String(key.clone()))
                        .ok()
                })
                .collect::<Vec<_>>();
            if !variants.is_empty() {
                efforts.insert(value.clone(), variants);
            }
            models.insert(value);
            if models.len() > 1000 {
                return Err(error::protocol("model catalog exceeds 1000 models"));
            }
        }
    }
    Ok(ModelCatalog {
        models: models.into_iter().collect(),
        defaults,
        efforts,
    })
}
