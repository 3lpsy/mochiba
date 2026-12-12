use std::path::Path;

use gatehouse_wire::{ExecutionTarget, SessionIdentity};
use orch_runtime::{BackendKind, LaunchSpec, RuntimeIdentity};

use crate::DriverError;

pub(crate) fn apply_execution(
    spec: &mut LaunchSpec,
    execution: &ExecutionTarget,
    backend: BackendKind,
) -> Result<(), DriverError> {
    match (execution, backend) {
        (ExecutionTarget::Firemage, BackendKind::Firemage)
        | (ExecutionTarget::Bwrap, BackendKind::Bwrap) => {
            spec.identity = RuntimeIdentity::Current;
        }
        (ExecutionTarget::Local { identity }, BackendKind::Local) => {
            spec.identity = runtime_identity(identity);
        }
        (ExecutionTarget::Docker { image, uid, gid }, BackendKind::Docker)
        | (ExecutionTarget::Podman { image, uid, gid }, BackendKind::Podman)
        | (ExecutionTarget::Kubernetes { image, uid, gid }, BackendKind::Kubernetes) => {
            spec.identity = RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            };
            spec.container_image = Some(image.clone());
        }
        (ExecutionTarget::Libvirt { image, uid, gid }, BackendKind::Libvirt)
        | (ExecutionTarget::Firecracker { image, uid, gid }, BackendKind::Firecracker) => {
            spec.identity = RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            };
            spec.container_image.clone_from(image);
        }
        _ => {
            return Err(DriverError::context(
                "execution",
                "does not match the selected runtime backend",
            ));
        }
    }
    Ok(())
}

pub(crate) fn insert_base_environment(spec: &mut LaunchSpec) -> Result<(), DriverError> {
    let home = path_text(&spec.home_directory, "home")?;
    spec.environment.insert_plain("HOME", home)?;
    spec.environment
        .insert_plain("PATH", "/usr/local/bin:/usr/bin:/bin")?;
    Ok(())
}

fn runtime_identity(identity: &SessionIdentity) -> RuntimeIdentity {
    match identity {
        SessionIdentity::Daemon => RuntimeIdentity::Current,
        SessionIdentity::Unix {
            uid,
            gid,
            supplementary_groups,
        } => RuntimeIdentity::Unix {
            uid: *uid,
            gid: *gid,
            supplementary_groups: supplementary_groups.clone(),
        },
    }
}

fn path_text<'a>(path: &'a Path, field: &'static str) -> Result<&'a str, DriverError> {
    path.to_str()
        .ok_or_else(|| DriverError::context(field, "must be valid UTF-8"))
}
