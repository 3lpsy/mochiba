use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{HarnessKind, ProviderSessionId};
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
};
use orch_opencode_wire::CreateSessionRequest;
use orch_runtime::{BackendKind, ExecutionBackend, RunningProcess};

use super::launch;
use super::output;
use super::probe;
use crate::OpenCodeConfig;
use crate::auth::BasicCredentials;
use crate::error;
use crate::http::OpenCodeHttp;
use crate::session::{OpenCodeSession, SessionParts};

#[derive(Default)]
pub struct OpenCodeDriver {
    config: OpenCodeConfig,
}

impl OpenCodeDriver {
    pub fn new(executable: impl Into<String>) -> Result<Self, DriverError> {
        Self::from_config(OpenCodeConfig::new(executable))
    }

    pub fn from_config(config: OpenCodeConfig) -> Result<Self, DriverError> {
        config.ensure_valid()?;
        Ok(Self { config })
    }

    async fn establish(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        let credentials = BasicCredentials::generate()?;
        let plan = launch::build(backend.kind(), &context, &self.config, &credentials)?;
        let directory = plan.directory;
        let process = backend.spawn(plan.spec).await?;
        let process_id = process.id().clone();
        output::drain_stderr(process.clone());
        let started = std::time::Instant::now();
        let mut stage = "endpoint discovery";
        tracing::debug!(session_id = %context.session_id, "OpenCode process launched; awaiting HTTP readiness");
        let result: Result<Arc<dyn HarnessSession>, DriverError> = async {
            let endpoint =
                discover_endpoint(backend.kind(), process.as_ref(), self.config.startup_timeout)
                    .await?;
            output::drain_stdout(process.clone());
            stage = "health readiness";
            let http = Arc::new(OpenCodeHttp::new(
                endpoint,
                credentials,
                self.config.request_timeout,
            )?);
            let remaining = self.config.startup_timeout.saturating_sub(started.elapsed());
            let version = http.await_ready(remaining).await?;
            tracing::debug!(session_id = %context.session_id, %version, "OpenCode HTTP ready; initializing workspace session");
            stage = "workspace session initialization";
            let provider = if let Some(provider_id) = &context.resume_provider_session_id {
                http.get_session(&directory, provider_id.as_str()).await?
            } else {
                let request =
                    CreateSessionRequest::new(format!("gatehouse-{}", context.session_id), None)
                        .map_err(error::wire)?;
                http.create_session(&directory, &request).await?
            };
            if provider.directory != directory {
                return Err(error::protocol(
                    "OpenCode session belongs to a different workspace",
                ));
            }
            if context
                .resume_provider_session_id
                .as_ref()
                .is_some_and(|expected| expected.as_str() != provider.id)
            {
                return Err(error::protocol(
                    "OpenCode returned a different resumed session",
                ));
            }
            let provider_id = ProviderSessionId::parse(provider.id.clone())?;
            stage = "model discovery";
            let discovered = super::models::discover(&http, &context, &directory).await?;
            stage = "event subscription";
            let stream = http.subscribe(&directory).await?;
            tracing::debug!(session_id = %context.session_id, elapsed_ms = started.elapsed().as_millis(), model_count = discovered.capabilities.models.len(), "OpenCode session initialized");
            let session: Arc<dyn HarnessSession> = Arc::new(OpenCodeSession::new(SessionParts {
                is_plan_requested: context.options.is_plan_requested,
                allowed_policies: context.options.allowed_approval_policies.iter().copied().chain([context.options.approval_policy]).collect(),
                session_id: context.session_id,
                provider_id,
                directory,
                model: discovered.model,
                is_model_defaulted: discovered.is_model_defaulted,
                efforts: discovered.efforts,
                registered_models: context.options.provider_endpoint.as_ref().map(|endpoint| {
                    endpoint
                        .models
                        .iter()
                        .map(|model| {
                            format!(
                                "gatehouse/{}",
                                model.strip_prefix("gatehouse/").unwrap_or(model)
                            )
                        })
                        .chain(context.options.model.clone())
                        .collect()
                }),
                capabilities: discovered.capabilities,
                config: self.config.clone(),
                backend: backend.clone(),
                process: process.clone(),
                http,
                stream,
            }));
            Ok(session)
        }
        .await;
        if let Err(error) = &result {
            tracing::warn!(session_id = %context.session_id, stage, elapsed_ms = started.elapsed().as_millis(), %error, "OpenCode startup failed");
            let inspection = backend.inspect(&process_id).await;
            let _ = backend.destroy(&process_id).await;
            if let Ok(orch_runtime::ProcessInspection::Exited(exit)) = inspection {
                return Err(error::protocol(format!(
                    "OpenCode exited during startup: code {:?}, signal {:?}",
                    exit.code, exit.signal
                )));
            }
        }
        result
    }
}

// A local OpenCode names the port it bound on stdout; a container's port is the one its runtime published.
async fn discover_endpoint(
    kind: BackendKind,
    process: &dyn RunningProcess,
    timeout: Duration,
) -> Result<SocketAddr, DriverError> {
    if kind.is_guest_or_local_process() {
        return output::listening_address(process, timeout).await;
    }
    process
        .endpoints()
        .iter()
        .find(|endpoint| endpoint.name == "opencode-http")
        .map(|endpoint| endpoint.address)
        .ok_or_else(|| error::protocol("runtime did not publish the OpenCode HTTP endpoint"))
}

#[async_trait]
impl HarnessDriver for OpenCodeDriver {
    fn kind(&self) -> HarnessKind {
        HarnessKind::OpenCode
    }

    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        probe::probe(&self.config, backend, request).await
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        context.ensure_valid()?;
        if context.harness != HarnessKind::OpenCode {
            return Err(DriverError::context(
                "harness",
                "must select the OpenCode harness",
            ));
        }
        self.establish(backend, context).await
    }
}
