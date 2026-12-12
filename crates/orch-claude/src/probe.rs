use std::sync::Arc;

use gatehouse_wire::{HarnessCapabilities, HarnessKind};
use orch_driver::{DriverError, ProbeReport, ProbeRequest};
use orch_runtime::{ExecutionBackend, RunningProcess};

use crate::ClaudeDriverConfig;
use crate::version::parse_version;

const MAX_VERSION_OUTPUT_BYTES: usize = 4_096;

pub(crate) async fn probe_claude(
    backend: Arc<dyn ExecutionBackend>,
    request: ProbeRequest,
    config: &ClaudeDriverConfig,
) -> Result<ProbeReport, DriverError> {
    config.ensure_valid()?;
    let timeout = request.timeout;
    let mut spec = request.launch_spec(backend.kind(), config.executable.clone())?;
    spec.arguments.push("--version".to_owned());
    spec.ensure_valid()?;
    let process = backend.spawn(spec).await?;
    let process_id = process.id().clone();
    drain_stderr(process.clone());
    let _ = process.close_stdin().await;
    let output = match tokio::time::timeout(timeout, read_version(process.clone())).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            let _ = backend.destroy(&process_id).await;
            return Err(error);
        }
        Err(_) => {
            let _ = backend.destroy(&process_id).await;
            return Err(DriverError::Timeout(HarnessKind::Claude));
        }
    };
    let version = parse_version(&output)?;
    Ok(ProbeReport {
        harness: HarnessKind::Claude,
        executable: config.executable.clone(),
        version: Some(version.to_string()),
        capabilities: HarnessCapabilities {
            planning_method: Some(gatehouse_wire::PlanningMethod::PermissionMode),
            is_resume_supported: true,
            is_steering_supported: true,
            is_resize_supported: false,
            models: Vec::new(),
        },
        warnings: Vec::new(),
    })
}

fn drain_stderr(process: Arc<dyn RunningProcess>) {
    tokio::spawn(async move { while let Ok(Some(_)) = process.read_stderr().await {} });
}

async fn read_version(process: Arc<dyn RunningProcess>) -> Result<String, DriverError> {
    let mut output = Vec::new();
    while let Some(chunk) = process.read_stdout().await? {
        if output.len().saturating_add(chunk.len()) > MAX_VERSION_OUTPUT_BYTES {
            return Err(DriverError::protocol(
                HarnessKind::Claude,
                "version output exceeded its configured limit",
            ));
        }
        output.extend_from_slice(&chunk);
    }
    let exit = process.wait().await?;
    if !exit.is_success {
        return Err(DriverError::protocol(
            HarnessKind::Claude,
            "version probe exited unsuccessfully",
        ));
    }
    let output = std::str::from_utf8(&output).map_err(|_| {
        DriverError::protocol(HarnessKind::Claude, "version output was not valid UTF-8")
    })?;
    Ok(output.trim().to_owned())
}
