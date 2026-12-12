#[cfg(target_os = "linux")]
mod memfd;
#[cfg(target_os = "linux")]
mod unix;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use memfd::{create_memfd, create_pipe_cloexec};
#[cfg(target_os = "linux")]
pub(crate) use unix::{
    configure_command, current_host_identity, kill_process_group_if_present, signal_process_group,
};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{
    configure_command, create_memfd, create_pipe_cloexec, current_host_identity,
    kill_process_group_if_present, signal_process_group,
};
