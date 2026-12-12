use std::sync::Arc;

use gatehouse_wire::{HarnessCapabilities, HarnessKind};
use orch_driver::{DriverError, ProbeReport, ProbeRequest};
use orch_runtime::{ExecutionBackend, RunningProcess};
use semver::Version;

use crate::OpenCodeConfig;
use crate::error;

pub(super) async fn probe(
    config: &OpenCodeConfig,
    backend: Arc<dyn ExecutionBackend>,
    request: ProbeRequest,
) -> Result<ProbeReport, DriverError> {
    config.ensure_valid()?;
    let mut spec = request.launch_spec(backend.kind(), &config.executable)?;
    spec.arguments = vec!["--version".to_owned()];
    let process = backend.spawn(spec).await?;
    let process_id = process.id().clone();
    let result = tokio::time::timeout(request.timeout, read_version(process.clone())).await;
    let version = match result {
        Ok(Ok(version)) => version,
        Ok(Err(error)) => {
            let _ = backend.destroy(&process_id).await;
            return Err(error);
        }
        Err(_) => {
            let _ = backend.destroy(&process_id).await;
            return Err(error::timeout());
        }
    };
    Ok(ProbeReport {
        harness: HarnessKind::OpenCode,
        executable: config.executable.clone(),
        version: Some(version),
        capabilities: capabilities(),
        warnings: Vec::new(),
    })
}

async fn read_version(process: Arc<dyn RunningProcess>) -> Result<String, DriverError> {
    let mut output = Vec::new();
    while let Some(chunk) = process.read_stdout().await? {
        if output.len().saturating_add(chunk.len()) > 4_096 {
            return Err(error::protocol("OpenCode version output is too large"));
        }
        output.extend_from_slice(&chunk);
    }
    let exit = process.wait().await?;
    if !exit.is_success {
        return Err(error::protocol("OpenCode version probe failed"));
    }
    let version = std::str::from_utf8(&output)
        .map_err(|_| error::protocol("OpenCode version is not valid UTF-8"))?
        .trim();
    Version::parse(version)
        .map_err(|_| error::protocol("OpenCode returned an invalid semantic version"))?;
    Ok(version.to_owned())
}

pub(super) fn capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        planning_method: Some(gatehouse_wire::PlanningMethod::PlanAgent),
        is_resume_supported: true,
        is_steering_supported: false,
        is_resize_supported: false,
        models: Vec::new(),
    }
}
