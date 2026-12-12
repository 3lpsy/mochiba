use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::{ApprovalPolicy, HarnessCapabilities, HarnessKind};
use orch_acp_wire::Capabilities;
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
};
use orch_runtime::{BackendKind, ExecutionBackend, RuntimeError, RuntimeIdentity};
use tokio::time::timeout;

use crate::config::{AcpAgentSpec, AcpDriverConfig};
use crate::handshake;
use crate::session::AcpSession;
use crate::transport::{HARNESS, Transport};

/// Generic ACP v1 stdio harness driver resolving agents strictly against immutable startup config.
pub struct AcpDriver {
    config: AcpDriverConfig,
}

impl AcpDriver {
    pub fn new(config: AcpDriverConfig) -> Result<Self, DriverError> {
        config.ensure_valid()?;
        Ok(Self { config })
    }

    /// Probes one specific operator-registered ACP agent by ID using a private isolated temp home.
    pub async fn probe_agent(
        &self,
        agent_id: &str,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        let agent = self.resolve_agent(agent_id)?;
        probe_spec(agent, backend, request).await
    }

    fn resolve_agent(&self, agent_id: &str) -> Result<&AcpAgentSpec, DriverError> {
        self.config.agents.get(agent_id).ok_or_else(|| {
            DriverError::context(
                "options.acp_agent_id",
                "ACP agent is not registered or enabled on this orchestrator",
            )
        })
    }
}

pub(crate) fn capabilities(value: &Capabilities, models: Vec<String>) -> HarnessCapabilities {
    HarnessCapabilities {
        is_resume_supported: value.restoration.is_some(),
        is_steering_supported: false,
        is_resize_supported: false,
        models,
        planning_method: None,
    }
}

async fn probe_spec(
    agent: &AcpAgentSpec,
    backend: Arc<dyn ExecutionBackend>,
    request: ProbeRequest,
) -> Result<ProbeReport, DriverError> {
    let mut spec = request.launch_spec(backend.kind(), &agent.executable)?;
    spec.arguments.clone_from(&agent.args);
    let _private_home = if backend.kind() == BackendKind::Local {
        let dir = tempfile::tempdir()
            .map_err(|e| RuntimeError::io("create private ACP probe directory", e))?;
        #[cfg(unix)]
        if let RuntimeIdentity::Unix { uid, gid, .. } = spec.identity {
            std::os::unix::fs::chown(dir.path(), Some(uid), Some(gid))
                .map_err(|e| RuntimeError::io("set ACP probe directory owner", e))?;
        }
        spec.working_directory = dir.path().into();
        spec.home_directory = dir.path().into();
        spec.environment.insert_plain(
            "HOME",
            dir.path()
                .to_str()
                .ok_or_else(|| DriverError::context("home", "expected UTF-8"))?,
        )?;
        Some(dir)
    } else {
        None
    };
    let process = backend.spawn(spec).await?;
    let id = process.id().clone();
    let io = Transport::new(process)?;
    let result = timeout(request.timeout, handshake::initialize(&io)).await;
    backend.destroy(&id).await?;
    let caps = result.map_err(|_| DriverError::Timeout(HARNESS))??;
    Ok(ProbeReport {
        harness: HARNESS,
        executable: agent.executable.clone(),
        version: caps.version.clone(),
        capabilities: capabilities(&caps, Vec::new()),
        warnings: Vec::new(),
    })
}

#[async_trait]
impl HarnessDriver for AcpDriver {
    fn kind(&self) -> HarnessKind {
        HARNESS
    }

    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        let agent = self.config.agents.values().next().ok_or_else(|| {
            DriverError::context(
                "acp.agents",
                "no ACP agents are enabled on this orchestrator",
            )
        })?;
        probe_spec(agent, backend, request).await
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        context.ensure_valid()?;
        if context.harness != HARNESS {
            return Err(DriverError::context(
                "harness",
                "must select the Generic ACP harness",
            ));
        }
        let agent_id = context.options.acp_agent_id.as_deref().ok_or_else(|| {
            DriverError::context("options.acp_agent_id", "missing ACP agent identifier")
        })?;
        let agent = self.resolve_agent(agent_id)?;
        if context.options.approval_policy == ApprovalPolicy::Auto
            || (context.options.approval_policy == ApprovalPolicy::FullAccess
                && !context
                    .options
                    .allowed_approval_policies
                    .contains(&ApprovalPolicy::FullAccess))
        {
            return Err(DriverError::context(
                "approval_policy",
                "unavailable ACP approval policy or missing profile grant",
            ));
        }
        let mut spec = context.launch_spec(backend.kind(), &agent.executable)?;
        let cwd = spec
            .working_directory
            .to_str()
            .ok_or_else(|| DriverError::context("workspace", "expected a UTF-8 workspace"))?
            .to_owned();
        spec.arguments.clone_from(&agent.args);
        if let Some(flag) = &agent.add_dir_flag {
            for path in &context.options.additional_directories {
                spec.arguments.extend([flag.clone(), path.clone()]);
            }
        }
        spec.ensure_valid()?;
        let process = backend.spawn(spec).await?;
        let id = process.id().clone();
        let io = Transport::new(process)?;
        let started = timeout(agent.startup_timeout, handshake::start(&io, &context, &cwd))
            .await
            .map_err(|_| DriverError::Timeout(HARNESS))
            .and_then(std::convert::identity);
        match started {
            Ok(start) => Ok(Arc::new(AcpSession::new(
                io,
                &context,
                start,
                self.config.termination_grace,
            ))),
            Err(error) => {
                let _ = backend.destroy(&id).await;
                Err(error)
            }
        }
    }
}
