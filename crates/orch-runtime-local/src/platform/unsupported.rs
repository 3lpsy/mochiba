use orch_runtime::{HostIdentity, ProcessSignal, ResourceLimits, RuntimeError, RuntimeIdentity};
use tokio::process::Command;

// Nothing here can change identity or apply limits, so a launch that asks for either is refused.
pub(crate) fn configure_command(
    _command: &mut Command,
    identity: RuntimeIdentity,
    limits: &ResourceLimits,
) -> Result<(), RuntimeError> {
    if identity != RuntimeIdentity::Current {
        return Err(RuntimeError::Unsupported("portable runtime identity"));
    }
    if *limits != ResourceLimits::default() {
        return Err(RuntimeError::Unsupported("portable resource limits"));
    }
    Ok(())
}

pub(crate) fn host_identity(_identity: &RuntimeIdentity) -> Option<HostIdentity> {
    None
}

pub(crate) fn signal_process(_pid: u32, _signal: ProcessSignal) -> Result<(), RuntimeError> {
    Err(RuntimeError::Unsupported("portable process signalling"))
}

pub(crate) fn kill_process_group_if_present(_pid: u32) -> Result<(), RuntimeError> {
    Ok(())
}
