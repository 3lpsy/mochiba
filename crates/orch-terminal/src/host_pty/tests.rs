#![allow(unsafe_code)]
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use orch_runtime::PtySession;

use super::{HostPtyProcess, PtyHardeningOptions};

fn dup_without_cloexec(file: &std::fs::File) -> OwnedFd {
    let fd = unsafe { libc::dup(file.as_raw_fd()) };
    assert!(fd >= 0);
    unsafe { OwnedFd::from_raw_fd(fd) }
}

#[tokio::test]
async fn spawn_hardened_keeps_only_allowlisted_fds_and_sets_no_new_privs() {
    let mut kept_file = tempfile::tempfile().unwrap();
    kept_file.write_all(b"ok").unwrap();
    let leaked_file = tempfile::tempfile().unwrap();
    let kept_fd = dup_without_cloexec(&kept_file);
    let leaked_fd = dup_without_cloexec(&leaked_file);
    let script = format!(
        "test -e /proc/self/fd/{} && echo KEPT_OK; test -e /proc/self/fd/{} && echo LEAKED || echo CLOSED_OK; grep '^NoNewPrivs:' /proc/self/status",
        kept_fd.as_raw_fd(),
        leaked_fd.as_raw_fd()
    );
    let pty = HostPtyProcess::spawn_hardened(
        Path::new("/bin/sh"),
        &["-c".to_owned(), script],
        &[("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
        Some(Path::new("/tmp")),
        80,
        24,
        PtyHardeningOptions {
            keep_fds: vec![kept_fd.as_raw_fd()],
            memory_bytes: None,
            pids: None,
            no_new_privs: true,
        },
    )
    .unwrap();
    drop(kept_fd);
    drop(leaked_fd);

    let mut output = String::new();
    while let Some(chunk) = pty.read().await.unwrap() {
        output.push_str(&String::from_utf8_lossy(&chunk));
    }
    pty.close().await.unwrap();
    assert!(output.contains("KEPT_OK"), "output={output}");
    assert!(output.contains("CLOSED_OK"), "output={output}");
    assert!(output.contains("NoNewPrivs:\t1"), "output={output}");
}
