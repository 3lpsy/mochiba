use std::sync::Arc;
use std::time::Duration;

use crate::settings::TracingSettings;
use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::{
    Resource,
    trace::{Sampler, SdkTracerProvider},
};

use crate::{
    Statistics, StatisticsSnapshot,
    processor::{Processor, State},
    transport::ExportClient,
};

pub struct TracingRuntime {
    provider: Option<SdkTracerProvider>,
    statistics: Arc<Statistics>,
}

impl TracingRuntime {
    pub fn new(
        settings: &TracingSettings,
        version: &'static str,
        revision: Option<&str>,
    ) -> Result<Self, String> {
        if !settings.enabled {
            return Ok(Self {
                provider: None,
                statistics: Arc::default(),
            });
        }
        settings.validate()?;
        let headers = crate::headers::read(settings.headers_file.as_deref())?;
        let state = Arc::new(State {
            endpoint_host: endpoint_host(&settings.endpoint),
            ..State::default()
        });
        let exporter = ExportClient::new(&settings.endpoint, headers, settings.ca_file.as_deref())?;
        let mut attributes = vec![
            KeyValue::new("service.name", settings.service_name.clone()),
            KeyValue::new("service.version", version),
            KeyValue::new("deployment.environment.name", settings.environment.clone()),
        ];
        if let Some(revision) = revision
            .filter(|value| value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            attributes.push(KeyValue::new(
                "vcs.ref.head.revision",
                revision.to_ascii_lowercase(),
            ));
        }
        let resource = Resource::builder_empty()
            .with_attributes(attributes)
            .build();
        let processor = Processor::new(exporter, &resource, state.clone())?;
        let provider = SdkTracerProvider::builder()
            .with_sampler(Sampler::TraceIdRatioBased(settings.sample_rate))
            .with_max_attributes_per_span(8)
            .with_max_events_per_span(0)
            .with_max_links_per_span(0)
            .with_resource(resource)
            .with_span_processor(processor)
            .build();
        global::set_tracer_provider(provider.clone());
        Ok(Self {
            provider: Some(provider),
            statistics: state.statistics.clone(),
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.provider.is_some()
    }

    pub fn statistics(&self) -> StatisticsSnapshot {
        self.statistics.snapshot()
    }

    pub fn shutdown(&mut self) {
        if let Some(provider) = self.provider.take() {
            if provider
                .shutdown_with_timeout(Duration::from_secs(5))
                .is_err()
            {
                tracing::warn!("Telemetry shutdown did not finish cleanly");
            }
            let stats = self.statistics();
            tracing::info!(
                queued_spans = stats.queued,
                exported_spans = stats.exported,
                dropped_spans = stats.dropped,
                failed_batches = stats.failed_batches,
                failed_batch_spans = stats.failed_batch_spans,
                pending_spans = stats.pending_spans,
                shutdown_timeouts = stats.shutdown_timeouts,
                "Telemetry stopped"
            );
        }
    }
}

impl Drop for TracingRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The collector's host and port, which a failure line names. Never the path or a header.
fn endpoint_host(endpoint: &str) -> String {
    let rest = endpoint.strip_prefix("https://").unwrap_or(endpoint);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // `validate` refused an endpoint with credentials; this holds if that ever changes.
    let host = authority.rsplit('@').next().unwrap_or_default();
    host.to_owned()
}
