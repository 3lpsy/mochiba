#[cfg(unix)]
mod unix;
#[cfg(not(unix))]
mod unsupported;

#[cfg(all(test, unix))]
pub(crate) use unix::dup_without_cloexec;
#[cfg(unix)]
pub(crate) use unix::{
    configure_command, host_identity, kill_process_group_if_present, signal_process,
};
#[cfg(not(unix))]
pub(crate) use unsupported::{
    configure_command, host_identity, kill_process_group_if_present, signal_process,
};
