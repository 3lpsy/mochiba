use gatehouse_wire::HarnessCapabilities;
use orch_driver::{DriverError, DriverLaunchContext};
use orch_opencode_wire::ModelRef;

use crate::{error, http::OpenCodeHttp};

pub(super) struct DiscoveredModels {
    pub model: Option<ModelRef>,
    pub capabilities: HarnessCapabilities,
    pub is_model_defaulted: bool,
    pub efforts: std::collections::BTreeMap<String, Vec<gatehouse_wire::Effort>>,
}

pub(super) async fn discover(
    http: &OpenCodeHttp,
    context: &DriverLaunchContext,
    directory: &str,
) -> Result<DiscoveredModels, DriverError> {
    let (models, plan) = tokio::join!(
        discover_models(http, context, directory),
        http.is_plan_available(directory)
    );
    let mut models = models?;
    models.capabilities.planning_method =
        matches!(plan, Ok(true)).then_some(gatehouse_wire::PlanningMethod::PlanAgent);
    if context.options.is_plan_requested && !plan? {
        return Err(error::protocol(
            "the workspace does not expose a primary plan agent",
        ));
    }
    Ok(models)
}

async fn discover_models(
    http: &OpenCodeHttp,
    context: &DriverLaunchContext,
    directory: &str,
) -> Result<DiscoveredModels, DriverError> {
    let selected = context.options.provider_id.as_deref();
    let is_model_defaulted = selected.is_some() && context.options.model.is_none();
    let catalog = if let Some(endpoint) = &context.options.provider_endpoint {
        let models = endpoint
            .models
            .iter()
            .map(|model| {
                format!(
                    "gatehouse/{}",
                    model.strip_prefix("gatehouse/").unwrap_or(model)
                )
            })
            .collect();
        crate::http::ModelCatalog {
            models,
            ..Default::default()
        }
    } else {
        match http.models(directory, selected).await {
            Ok(catalog) => catalog,
            Err(error) if is_model_defaulted => return Err(error),
            Err(error) => {
                tracing::warn!(session_id = %context.session_id, %error, "OpenCode model discovery unavailable; retaining configured model");
                crate::http::ModelCatalog::default()
            }
        }
    };
    let mut model_text = context.options.model.clone();
    if let Some(provider) = selected {
        if model_text.is_none() {
            model_text = catalog
                .defaults
                .get(provider)
                .cloned()
                .or_else(|| catalog.models.first().cloned());
        }
        if model_text
            .as_ref()
            .is_none_or(|model| !model.starts_with(&format!("{provider}/")))
        {
            return Err(error::protocol(
                "OpenCode has no usable model for the selected provider account",
            ));
        }
    }
    let model = model_text
        .as_deref()
        .map(ModelRef::parse)
        .transpose()
        .map_err(error::wire)?;
    let mut capabilities = super::probe::capabilities();
    capabilities.models = catalog.models;
    if let Some(value) = model_text
        && !capabilities.models.contains(&value)
    {
        capabilities.models.truncate(999);
        capabilities.models.push(value);
    }
    Ok(DiscoveredModels {
        model,
        capabilities,
        is_model_defaulted,
        efforts: catalog.efforts,
    })
}
