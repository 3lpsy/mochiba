use std::ffi::CStr;
use std::os::fd::{OwnedFd, RawFd};

use orch_runtime::{HostIdentity, ProcessSignal, ResourceLimits, RuntimeError};
use tokio::process::Command;

pub(crate) fn configure_command(
    _command: &mut Command,
    _keep_fds: Vec<RawFd>,
    _limits: &ResourceLimits,
) -> Result<(), RuntimeError> {
    Err(RuntimeError::Unsupported("bubblewrap requires Linux"))
}

pub(crate) fn create_memfd(_name: &CStr, _payload: Vec<u8>) -> Result<OwnedFd, RuntimeError> {
    Err(RuntimeError::Unsupported("bubblewrap requires Linux"))
}

pub(crate) fn create_pipe_cloexec() -> Result<(OwnedFd, OwnedFd), RuntimeError> {
    Err(RuntimeError::Unsupported("bubblewrap requires Linux"))
}

pub(crate) fn current_host_identity() -> Option<HostIdentity> {
    None
}

pub(crate) fn signal_process_group(_pgid: u32, _signal: ProcessSignal) -> Result<(), RuntimeError> {
    Err(RuntimeError::Unsupported("bubblewrap requires Linux"))
}

pub(crate) fn kill_process_group_if_present(_pgid: u32) -> Result<(), RuntimeError> {
    Ok(())
}
