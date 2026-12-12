use super::model::{DockerBackend, is_missing_container};
use super::network::cleanup_isolated_network;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessInspection, RuntimeError, RuntimeReconcileOutcome,
};

pub(super) async fn reconcile_container(
    backend: &DockerBackend,
    expected_name: &str,
    identity: &PersistedRuntimeIdentity,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    identity.ensure_valid()?;
    let PersistedRuntimeIdentity::Container {
        container_name,
        network_name,
        firewall_handle,
    } = identity
    else {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "expected container runtime identity",
        ));
    };
    if container_name != expected_name {
        return Err(RuntimeError::invalid(
            "process_id",
            "does not match persisted container name",
        ));
    }
    let outcome = match inspect_container(backend, container_name).await? {
        ProcessInspection::Missing => RuntimeReconcileOutcome::AlreadyExited,
        ProcessInspection::Exited(_) => {
            backend.remove_container(container_name).await?;
            RuntimeReconcileOutcome::AlreadyExited
        }
        ProcessInspection::Running => {
            backend.remove_container(container_name).await?;
            RuntimeReconcileOutcome::Terminated
        }
    };
    cleanup_isolated_network(backend, network_name.as_deref(), firewall_handle.as_deref()).await?;
    Ok(outcome)
}

pub(super) async fn inspect_container(
    backend: &DockerBackend,
    name: &str,
) -> Result<ProcessInspection, RuntimeError> {
    let output = backend
        .output(
            &[
                "inspect",
                "--format",
                "{{.State.Running}} {{.State.ExitCode}}",
                name,
            ],
            "inspect Docker container",
        )
        .await?;
    if !output.is_success {
        return if is_missing_container(&output.stderr) {
            Ok(ProcessInspection::Missing)
        } else {
            Err(RuntimeError::Backend(
                "inspect Docker container was rejected".to_owned(),
            ))
        };
    }
    parse_inspection(&output.stdout)
}

fn parse_inspection(output: &[u8]) -> Result<ProcessInspection, RuntimeError> {
    let state = std::str::from_utf8(output)
        .map_err(|_| RuntimeError::Backend("Docker returned invalid state".to_owned()))?;
    let mut parts = state.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some("true"), _) => Ok(ProcessInspection::Running),
        (Some("false"), Some(code)) => {
            let code = code
                .parse()
                .map_err(|_| RuntimeError::Backend("Docker returned invalid state".to_owned()))?;
            Ok(ProcessInspection::Exited(orch_runtime::ProcessExit {
                code: Some(code),
                signal: None,
                is_success: code == 0,
            }))
        }
        _ => Err(RuntimeError::Backend(
            "Docker returned incomplete state".to_owned(),
        )),
    }
}
