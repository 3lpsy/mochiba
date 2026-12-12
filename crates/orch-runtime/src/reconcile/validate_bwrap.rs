use std::path::{Component, Path};

use crate::RuntimeError;

pub(super) fn ensure_bwrap_identity(
    sandbox_id: &str,
    pid: u32,
    process_group_id: u32,
    pasta_pid: Option<u32>,
    pasta_start_time_ticks: Option<u64>,
    state_dir: &str,
) -> Result<(), RuntimeError> {
    let is_valid_id = sandbox_id.starts_with("gatehouse-bwrap-")
        && sandbox_id.len() > "gatehouse-bwrap-".len()
        && sandbox_id.len() <= 128
        && sandbox_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !is_valid_id {
        return Err(RuntimeError::invalid(
            "runtime_identity.sandbox_id",
            "bubblewrap sandbox identifier has an invalid value",
        ));
    }
    if pid <= 1 || process_group_id <= 1 {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "bubblewrap process identifiers must be greater than 1",
        ));
    }
    if process_group_id != pid {
        return Err(RuntimeError::invalid(
            "runtime_identity.pgid",
            "bubblewrap process group identifier must equal pid",
        ));
    }
    match (pasta_pid, pasta_start_time_ticks) {
        (Some(p), _) if p <= 1 => {
            return Err(RuntimeError::invalid(
                "runtime_identity.pasta_pid",
                "pasta PID must be greater than 1",
            ));
        }
        (None, Some(_)) => {
            return Err(RuntimeError::invalid(
                "runtime_identity.pasta_start_time_ticks",
                "must not be set without pasta_pid",
            ));
        }
        _ => {}
    }
    ensure_clean_state_dir(state_dir)
}

fn ensure_clean_state_dir(state_dir: &str) -> Result<(), RuntimeError> {
    if state_dir.is_empty() || state_dir.len() > 4_096 || state_dir.contains('\0') {
        return Err(RuntimeError::invalid(
            "runtime_identity.state_dir",
            "bubblewrap state directory has an invalid value",
        ));
    }
    let path = Path::new(state_dir);
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeError::invalid(
            "runtime_identity.state_dir",
            "bubblewrap state directory must be a clean absolute path",
        ));
    }
    Ok(())
}
