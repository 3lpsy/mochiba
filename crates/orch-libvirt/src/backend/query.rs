use std::time::Duration;

use orch_runtime::{ProcessExit, ProcessInspection, RuntimeError};
use uuid::Uuid;

use crate::config::LibvirtBackendConfig;
use crate::runner::{CommandRunner, is_missing_domain, virsh_args};

const INSPECT_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) async fn query_domain_uuid(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    target: &str,
) -> Result<Option<Uuid>, RuntimeError> {
    let args = virsh_args(&config.connection_uri, &["domuuid", target]);
    let output = runner
        .run(&config.tools.virsh, &args, None, INSPECT_TIMEOUT)
        .await?;
    if !output.is_success() {
        return if is_missing_domain(&output.stderr) {
            Ok(None)
        } else {
            Err(RuntimeError::Backend(
                "virsh domuuid failed for libvirt domain".to_owned(),
            ))
        };
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| RuntimeError::Backend("virsh returned non-UTF-8 domain UUID".to_owned()))?
        .trim();
    let uuid = Uuid::parse_str(text)
        .map_err(|_| RuntimeError::Backend("virsh returned invalid domain UUID".to_owned()))?;
    Ok(Some(uuid))
}

pub(super) async fn query_domain_state(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    target: &str,
) -> Result<ProcessInspection, RuntimeError> {
    let args = virsh_args(&config.connection_uri, &["domstate", target]);
    let output = runner
        .run(&config.tools.virsh, &args, None, INSPECT_TIMEOUT)
        .await?;
    if !output.is_success() {
        return if is_missing_domain(&output.stderr) {
            Ok(ProcessInspection::Missing)
        } else {
            Err(RuntimeError::Backend(
                "virsh domstate failed for libvirt domain".to_owned(),
            ))
        };
    }
    parse_domain_state(&output.stdout)
}

pub(crate) fn parse_domain_state(stdout: &[u8]) -> Result<ProcessInspection, RuntimeError> {
    let state = std::str::from_utf8(stdout)
        .map_err(|_| RuntimeError::Backend("virsh returned non-UTF-8 domain state".to_owned()))?
        .trim()
        .to_ascii_lowercase();
    match state.as_str() {
        "running" | "idle" | "paused" | "in shutdown" => Ok(ProcessInspection::Running),
        "shut off" | "crashed" | "pmsuspended" => Ok(ProcessInspection::Exited(ProcessExit {
            code: None,
            signal: None,
            is_success: false,
        })),
        _ => Err(RuntimeError::Backend(
            "virsh returned unrecognized domain state".to_owned(),
        )),
    }
}
