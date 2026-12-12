use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use orch_runtime::{
    PersistedRuntimeIdentity, ProcessInspection, RuntimeError, RuntimeReconcileOutcome,
};
use tokio::fs;
use uuid::Uuid;

use super::model::LibvirtBackend;
use super::query::{query_domain_state, query_domain_uuid};
use crate::config::{LibvirtBackendConfig, SupervisorTransport};
use crate::nwfilter::LibvirtNwFilterEnforcer;
use crate::runner::{CommandRunner, is_missing_domain, is_not_running_domain, virsh_args};

const DESTROY_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn inspect_domain(
    backend: &LibvirtBackend,
    domain_name: &str,
    expected_uuid: Option<Uuid>,
) -> Result<ProcessInspection, RuntimeError> {
    let target = if let Some(uuid) = expected_uuid {
        uuid.to_string()
    } else {
        let Some(live_uuid) =
            query_domain_uuid(&backend.config, backend.runner.as_ref(), domain_name).await?
        else {
            return Ok(ProcessInspection::Missing);
        };
        live_uuid.to_string()
    };
    query_domain_state(&backend.config, backend.runner.as_ref(), &target).await
}

pub(super) async fn destroy_domain(
    backend: &LibvirtBackend,
    domain_name: &str,
    expected_uuid: Option<Uuid>,
    nwfilter_name: Option<&str>,
) -> Result<(), RuntimeError> {
    destroy_domain_with(
        &backend.config,
        backend.runner.as_ref(),
        domain_name,
        expected_uuid,
        nwfilter_name,
    )
    .await
}

pub(super) async fn destroy_domain_detached(
    config: LibvirtBackendConfig,
    runner: Arc<dyn CommandRunner>,
    domain_name: String,
    domain_uuid: Uuid,
    nwfilter_name: Option<String>,
) {
    let _ = destroy_domain_with(
        &config,
        runner.as_ref(),
        &domain_name,
        Some(domain_uuid),
        nwfilter_name.as_deref(),
    )
    .await;
}

async fn destroy_domain_with(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    domain_name: &str,
    expected_uuid: Option<Uuid>,
    nwfilter_name: Option<&str>,
) -> Result<(), RuntimeError> {
    let target = expected_uuid.map_or_else(|| domain_name.to_owned(), |uuid| uuid.to_string());
    match query_domain_state(config, runner, &target).await? {
        ProcessInspection::Running => {
            let args = virsh_args(&config.connection_uri, &["destroy", &target]);
            let output = runner
                .run(&config.tools.virsh, &args, None, DESTROY_TIMEOUT)
                .await?;
            if !output.is_success()
                && !is_missing_domain(&output.stderr)
                && !is_not_running_domain(&output.stderr)
            {
                return Err(RuntimeError::Backend(
                    "virsh destroy rejected for libvirt domain".to_owned(),
                ));
            }
        }
        ProcessInspection::Exited(_) | ProcessInspection::Missing => {}
    }

    // Undefine if a persistent definition remains after stop/destroy.
    if query_domain_uuid(config, runner, &target).await?.is_some() {
        let args = virsh_args(&config.connection_uri, &["undefine", &target]);
        let output = runner
            .run(&config.tools.virsh, &args, None, DESTROY_TIMEOUT)
            .await?;
        if !output.is_success() && !is_missing_domain(&output.stderr) {
            return Err(RuntimeError::Backend(
                "virsh undefine rejected for persistent libvirt domain".to_owned(),
            ));
        }
    }

    // Undefine managed nwfilter strictly AFTER domain destroy/undefine completes.
    if let Some(filter_name) = nwfilter_name {
        LibvirtNwFilterEnforcer::undefine_filter_with(
            &config.connection_uri,
            &config.tools.virsh,
            runner,
            filter_name,
        )
        .await?;
    }

    // Only delete disks and sockets once the VM is confirmed stopped or absent.
    cleanup_artifacts_with(config, domain_name).await
}

pub(super) async fn reconcile_domain(
    backend: &LibvirtBackend,
    expected_name: &str,
    identity: &PersistedRuntimeIdentity,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    identity.ensure_valid()?;
    let PersistedRuntimeIdentity::LibvirtDomain {
        domain_name,
        domain_uuid,
        artifact_dir,
        nwfilter_name,
    } = identity
    else {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "expected libvirt domain runtime identity",
        ));
    };
    if domain_name != expected_name {
        return Err(RuntimeError::invalid(
            "process_id",
            "does not match persisted libvirt domain name",
        ));
    }
    let expected_artifact_dir = backend.session_dir(domain_name);
    if Path::new(artifact_dir) != expected_artifact_dir {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "persisted libvirt artifact directory is outside managed state directory",
        ));
    }
    let expected_uuid = Uuid::parse_str(domain_uuid).map_err(|_| {
        RuntimeError::invalid("runtime_identity", "persisted libvirt UUID is malformed")
    })?;

    let Some(live_uuid) =
        query_domain_uuid(&backend.config, backend.runner.as_ref(), domain_name).await?
    else {
        if let Some(filter_name) = nwfilter_name.as_deref() {
            LibvirtNwFilterEnforcer::undefine_filter_with(
                &backend.config.connection_uri,
                &backend.config.tools.virsh,
                backend.runner.as_ref(),
                filter_name,
            )
            .await?;
        }
        cleanup_artifacts_with(&backend.config, domain_name).await?;
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    };
    if live_uuid != expected_uuid {
        // Never destroy or clean artifacts if the domain name was reused by another UUID.
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }

    let uuid_str = expected_uuid.to_string();
    match query_domain_state(&backend.config, backend.runner.as_ref(), &uuid_str).await? {
        ProcessInspection::Running => {
            destroy_domain(
                backend,
                domain_name,
                Some(expected_uuid),
                nwfilter_name.as_deref(),
            )
            .await?;
            Ok(RuntimeReconcileOutcome::Terminated)
        }
        ProcessInspection::Exited(_) | ProcessInspection::Missing => {
            destroy_domain(
                backend,
                domain_name,
                Some(expected_uuid),
                nwfilter_name.as_deref(),
            )
            .await?;
            Ok(RuntimeReconcileOutcome::AlreadyExited)
        }
    }
}

async fn cleanup_artifacts_with(
    config: &LibvirtBackendConfig,
    domain_name: &str,
) -> Result<(), RuntimeError> {
    let session_dir = config.state_directory.join(domain_name);
    if session_dir.parent() != Some(config.state_directory.as_path()) {
        return Err(RuntimeError::invalid(
            "artifact_dir",
            "refusing to remove path outside libvirt state directory",
        ));
    }
    match fs::remove_dir_all(&session_dir).await {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(RuntimeError::io("remove libvirt session artifacts", error)),
    }
    if let SupervisorTransport::VirtioSerial { socket_directory } = &config.supervisor_transport {
        let socket_path = socket_directory.join(format!("{domain_name}.sock"));
        match fs::remove_file(&socket_path).await {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(RuntimeError::io("remove libvirt supervisor socket", error)),
        }
    }
    Ok(())
}
