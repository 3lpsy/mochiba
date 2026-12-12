use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::HarnessKind;
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
};
use orch_runtime::ExecutionBackend;

use crate::ClaudeDriverConfig;
use crate::launch::build_launch_spec;
use crate::probe::probe_claude;
use crate::session::ClaudeSession;

#[derive(Default)]
pub struct ClaudeDriver {
    config: ClaudeDriverConfig,
}

impl ClaudeDriver {
    pub fn new(config: ClaudeDriverConfig) -> Result<Self, DriverError> {
        config.ensure_valid()?;
        Ok(Self { config })
    }

    pub fn with_executable(executable: impl Into<String>) -> Result<Self, DriverError> {
        Self::new(ClaudeDriverConfig {
            executable: executable.into(),
            ..ClaudeDriverConfig::default()
        })
    }

    pub fn config(&self) -> &ClaudeDriverConfig {
        &self.config
    }
}

#[async_trait]
impl HarnessDriver for ClaudeDriver {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Claude
    }

    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        probe_claude(backend, request, &self.config).await
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        let spec = build_launch_spec(&context, backend.kind(), &self.config)?;
        let process = backend.spawn(spec).await?;
        let process_id = process.id().clone();
        let session = ClaudeSession::new(
            context.session_id,
            process,
            self.config.max_line_bytes,
            self.config.termination_grace,
        );
        match session {
            Ok(session) => {
                session.configure_controls(&context.options).await;
                if let Err(error) = session.request_catalog().await {
                    let _ = backend.destroy(&process_id).await;
                    return Err(error);
                }
                Ok(Arc::new(session))
            }
            Err(error) => {
                let _ = backend.destroy(&process_id).await;
                Err(error)
            }
        }
    }
}
