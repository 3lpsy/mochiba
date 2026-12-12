use crate::{
    handshake,
    session::Session,
    transport::{HARNESS, Transport},
};
use async_trait::async_trait;
use gatehouse_wire::{ApprovalPolicy, HarnessCapabilities, HarnessKind};
use orch_acp_wire::Capabilities;
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
};
use orch_runtime::{BackendKind, ExecutionBackend, RuntimeError, RuntimeIdentity};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

pub struct AntigravityDriver {
    executable: String,
    grace: Duration,
}
impl AntigravityDriver {
    pub fn new(executable: String, grace: Duration) -> Result<Self, DriverError> {
        if executable.trim().is_empty()
            || executable.len() > 4096
            || executable.chars().any(char::is_control)
            || grace.is_zero()
            || grace > Duration::from_mins(5)
        {
            return Err(DriverError::context(
                "antigravity",
                "invalid executable or shutdown grace",
            ));
        }
        Ok(Self { executable, grace })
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
#[async_trait]
impl HarnessDriver for AntigravityDriver {
    fn kind(&self) -> HarnessKind {
        HARNESS
    }
    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        let mut spec = request.launch_spec(backend.kind(), &self.executable)?;
        spec.arguments = vec![
            "acp".into(),
            "--sandbox".into(),
            "--disable-telemetry".into(),
        ];
        let _private_home = if backend.kind() == BackendKind::Local {
            let dir = tempfile::tempdir()
                .map_err(|e| RuntimeError::io("create private probe directory", e))?;
            if let RuntimeIdentity::Unix { uid, gid, .. } = spec.identity {
                std::os::unix::fs::chown(dir.path(), Some(uid), Some(gid))
                    .map_err(|e| RuntimeError::io("set probe directory owner", e))?;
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
            executable: self.executable.clone(),
            version: caps.version.clone(),
            capabilities: capabilities(&caps, vec![]),
            warnings: vec![],
        })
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
                "unsupported Antigravity launch mode",
            ));
        }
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
        let mut spec = context.launch_spec(backend.kind(), &self.executable)?;
        let cwd = spec
            .working_directory
            .to_str()
            .ok_or_else(|| DriverError::context("workspace", "expected a UTF-8 workspace"))?
            .to_owned();
        spec.arguments = vec![
            "acp".into(),
            "--sandbox".into(),
            "--disable-telemetry".into(),
        ];
        for path in &context.options.additional_directories {
            spec.arguments
                .extend(["--add-dir".to_owned(), path.clone()]);
        }
        spec.ensure_valid()?;
        let process = backend.spawn(spec).await?;
        let id = process.id().clone();
        let io = Transport::new(process)?;
        let started = timeout(
            Duration::from_secs(45),
            handshake::start(&io, &context, &cwd),
        )
        .await
        .map_err(|_| DriverError::Timeout(HARNESS))
        .and_then(std::convert::identity);
        match started {
            Ok(start) => Ok(Arc::new(Session::new(io, &context, start, self.grace))),
            Err(error) => {
                let _ = backend.destroy(&id).await;
                Err(error)
            }
        }
    }
}
