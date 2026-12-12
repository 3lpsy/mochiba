use std::collections::BTreeSet;

use orch_runtime::{ExecutionBackend, LaunchSpec, RuntimeIdentity};

use crate::{LocalBackend, LocalBackendConfig};

#[tokio::test]
async fn local_process_has_sanitized_environment_and_round_trips_stdio() {
    let config = LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    };
    let backend = LocalBackend::new(config);
    let mut spec = LaunchSpec::new("/bin/sh", "/tmp", "/tmp");
    spec.arguments = vec![
        "-c".to_owned(),
        "IFS= read -r line; printf '%s:%s\\n' \"${UNTRUSTED-unset}\" \"$line\"".to_owned(),
    ];
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    let process = backend.spawn(spec).await.unwrap();
    let process_id = process.id().clone();
    process.write_stdin(b"hello\n").await.unwrap();
    let output = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(output.as_ref(), b"unset:hello\n");
    assert!(process.wait().await.unwrap().is_success);
    backend.destroy(&process_id).await.unwrap();
}

#[tokio::test]
async fn unapproved_unix_identity_is_rejected() {
    let backend = LocalBackend::new(LocalBackendConfig {
        is_root_allowed: true,
        ..LocalBackendConfig::default()
    });
    let mut spec = LaunchSpec::new("/bin/true", "/tmp", "/tmp");
    spec.identity = RuntimeIdentity::Unix {
        uid: 4242,
        gid: 4242,
        supplementary_groups: Vec::new(),
    };
    assert!(backend.spawn(spec).await.is_err());
}

#[tokio::test]
async fn unapproved_unix_group_is_rejected() {
    let backend = LocalBackend::new(LocalBackendConfig {
        is_root_allowed: true,
        allowed_uids: BTreeSet::from([4_242]),
        allowed_gids: BTreeSet::from([4_242]),
        ..LocalBackendConfig::default()
    });
    let mut spec = LaunchSpec::new("/bin/true", "/tmp", "/tmp");
    spec.identity = RuntimeIdentity::Unix {
        uid: 4_242,
        gid: 4_242,
        supplementary_groups: vec![4_243],
    };
    assert!(backend.spawn(spec).await.is_err());
}

#[tokio::test]
async fn native_auth_snapshot_exists_before_process_starts_without_environment_secret() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = LocalBackend::new(LocalBackendConfig {
        is_root_allowed: true,
        ..LocalBackendConfig::default()
    });
    let mut spec = LaunchSpec::new("/bin/sh", home.path(), home.path());
    spec.environment
        .insert_plain("HOME", home.path().to_str().unwrap())
        .unwrap();
    spec.arguments = vec![
        "-c".into(),
        "test -f \"$HOME/.claude/.credentials.json\" && test -z \"${HARNESS_AUTH_FILE+x}\"".into(),
    ];
    spec.auth_files.push(orch_runtime::HarnessAuthFile {
        harness: gatehouse_wire::HarnessKind::Claude,
        content: orch_runtime::SecretString::new(
            r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"mock-account"}}"#,
        ),
    });
    let process = backend.spawn(spec).await.unwrap();
    assert!(process.wait().await.unwrap().is_success);
}

#[cfg(unix)]
#[tokio::test]
async fn suspended_process_group_preserves_stdio_until_resumed() {
    use orch_runtime::ProcessSignal;
    use std::time::Duration;
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    });
    let mut spec = LaunchSpec::new("/bin/sh", "/tmp", "/tmp");
    spec.arguments = vec!["-c".into(), "cat <&0 & wait".into()];
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    let process = backend.spawn(spec).await.unwrap();
    process.write_stdin(b"ready\n").await.unwrap();
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"ready\n"
    );
    process.signal(ProcessSignal::Suspend).await.unwrap();
    process.write_stdin(b"retained\n").await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), process.read_stdout())
            .await
            .is_err()
    );
    process.signal(ProcessSignal::Resume).await.unwrap();
    let output = tokio::time::timeout(Duration::from_secs(2), process.read_stdout())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(output.as_ref(), b"retained\n");
    process.close_stdin().await.unwrap();
    assert!(process.wait().await.unwrap().is_success);
    backend.destroy(process.id()).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn host_identity_validates_allowlists_before_returning_owner() {
    use orch_runtime::HostIdentity;

    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: false,
        allowed_uids: BTreeSet::from([4_242]),
        allowed_gids: BTreeSet::from([4_242]),
    });
    assert_eq!(
        backend
            .host_identity(&RuntimeIdentity::Current)
            .await
            .unwrap(),
        Some(HostIdentity::current())
    );
    assert_eq!(
        backend
            .host_identity(&RuntimeIdentity::Unix {
                uid: 4_242,
                gid: 4_242,
                supplementary_groups: Vec::new(),
            })
            .await
            .unwrap(),
        Some(HostIdentity {
            uid: 4_242,
            gid: 4_242,
        })
    );
    assert!(
        backend
            .host_identity(&RuntimeIdentity::Unix {
                uid: 4_243,
                gid: 4_242,
                supplementary_groups: Vec::new(),
            })
            .await
            .is_err()
    );
    assert!(
        backend
            .host_identity(&RuntimeIdentity::Unix {
                uid: 0,
                gid: 0,
                supplementary_groups: Vec::new(),
            })
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn proc_stat_parser_handles_spaces_and_parentheses_in_comm() {
    let sample =
        "4242 (my (weird) proc) S 1 4242 4242 0 -1 4194304 0 0 0 0 0 0 0 0 20 0 1 0 987654321 0 0";
    let parsed = crate::reconcile::parse_proc_stat(sample).unwrap();
    assert_eq!(parsed.state, 'S');
    assert_eq!(parsed.pgrp, 4242);
    assert_eq!(parsed.start_time_ticks, 987_654_321);

    let self_stat = crate::reconcile::read_proc_stat(std::process::id())
        .unwrap()
        .unwrap();
    assert!(self_stat.start_time_ticks > 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn reconcile_terminates_verified_orphan_and_refuses_mismatched_start_time() {
    use orch_runtime::{PersistedRuntimeIdentity, RuntimeReconcileOutcome};
    use std::time::Duration;

    let config = LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    };
    let launcher = LocalBackend::new(config.clone());
    let mut spec = LaunchSpec::new("/bin/sh", "/tmp", "/tmp");
    spec.arguments = vec!["-c".into(), "exec sleep 30".into()];
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    let process = launcher.spawn(spec).await.unwrap();
    let process_id = process.id().clone();
    let identity = process.persisted_identity();
    let PersistedRuntimeIdentity::Local {
        pid,
        pgid: process_group,
        start_time_ticks: Some(start_ticks),
    } = identity.clone()
    else {
        panic!("expected Linux local identity with start_time_ticks: {identity:?}");
    };

    // Simulate orchestrator crash by dropping the handle without stopping the child.
    drop(process);
    drop(launcher);

    let restarted = LocalBackend::new(config).with_reconciliation_grace(Duration::from_millis(500));

    // A mismatched start time (recycled PID) must NEVER be signaled.
    let mismatched = PersistedRuntimeIdentity::Local {
        pid,
        pgid: process_group,
        start_time_ticks: Some(start_ticks.wrapping_add(1)),
    };
    assert_eq!(
        restarted
            .reconcile_runtime(&process_id, &mismatched)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::SkippedUnverified
    );
    let still_alive = crate::reconcile::read_proc_stat(pid).unwrap().unwrap();
    assert_eq!(still_alive.start_time_ticks, start_ticks);
    assert!(!matches!(still_alive.state, 'Z' | 'X'));

    // Missing start_time_ticks must also refuse to signal blindly.
    let unverified = PersistedRuntimeIdentity::Local {
        pid,
        pgid: process_group,
        start_time_ticks: None,
    };
    assert_eq!(
        restarted
            .reconcile_runtime(&process_id, &unverified)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::SkippedUnverified
    );

    // Matching start_time_ticks terminates the orphaned process group cleanly.
    assert_eq!(
        restarted
            .reconcile_runtime(&process_id, &identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::Terminated
    );
    assert_eq!(
        restarted
            .reconcile_runtime(&process_id, &identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn reconcile_escalates_to_sigkill_when_orphan_ignores_sigterm() {
    use orch_runtime::RuntimeReconcileOutcome;
    use std::time::Duration;

    let config = LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    };
    let launcher = LocalBackend::new(config.clone());
    let mut spec = LaunchSpec::new("/bin/sh", "/tmp", "/tmp");
    spec.arguments = vec![
        "-c".into(),
        "trap '' TERM; printf 'armed\\n'; sleep 30".into(),
    ];
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    let process = launcher.spawn(spec).await.unwrap();
    let armed = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(armed.as_ref(), b"armed\n");
    let process_id = process.id().clone();
    let identity = process.persisted_identity();
    drop(process);
    drop(launcher);

    let restarted = LocalBackend::new(config).with_reconciliation_grace(Duration::from_millis(150));
    assert_eq!(
        restarted
            .reconcile_runtime(&process_id, &identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::Terminated
    );
}

#[cfg(unix)]
#[tokio::test]
async fn local_launch_closes_inherited_non_cloexec_file_descriptors_and_reports_exec_errors() {
    use std::os::fd::AsRawFd;

    let dir = tempfile::tempdir().unwrap();
    let secret_path = dir.path().join("authority.txt");
    std::fs::write(&secret_path, "orchestrator-authority-secret\n").unwrap();
    let file = std::fs::File::open(&secret_path).unwrap();
    // POSIX dup(2) clears FD_CLOEXEC on the new descriptor, simulating a leaked non-CLOEXEC FD.
    let leaked_fd = crate::platform::dup_without_cloexec(&file).unwrap();
    let fd_num = leaked_fd.as_raw_fd();
    assert!(fd_num > 2);

    // Control check: an unhardened Command inherits the non-CLOEXEC descriptor.
    let control = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            &format!("read -r line <&{fd_num} && printf '%s' \"$line\""),
        ])
        .output()
        .unwrap();
    assert!(
        control.status.success(),
        "control child should inherit dup'd FD"
    );
    assert_eq!(control.stdout, b"orchestrator-authority-secret");

    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    });
    let mut spec = LaunchSpec::new("/bin/sh", dir.path(), dir.path());
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    spec.arguments = vec![
        "-c".to_owned(),
        format!("if (true <&{fd_num}) 2>/dev/null; then exit 42; fi; printf 'clean\\n'"),
    ];
    let process = backend.spawn(spec).await.unwrap();
    let output = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(output.as_ref(), b"clean\n");
    assert!(process.wait().await.unwrap().is_success);
    backend.destroy(process.id()).await.unwrap();

    // Marking FDs >= 3 close-on-exec must preserve Command's exec-error pipe on missing binaries.
    let missing_spec = LaunchSpec::new(
        "/nonexistent/gatehouse-missing-binary",
        dir.path(),
        dir.path(),
    );
    assert!(matches!(
        backend.spawn(missing_spec).await,
        Err(orch_runtime::RuntimeError::Io { .. })
    ));
    drop(leaked_fd);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn local_process_exit_cleans_up_background_process_group_members() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    });
    let mut spec = LaunchSpec::new("/bin/sh", dir.path(), dir.path());
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    spec.arguments = vec![
        "-c".to_owned(),
        "sleep 30 >/dev/null 2>&1 & printf '%s\\n' \"$!\"; exit 0".to_owned(),
    ];
    let process = backend.spawn(spec).await.unwrap();
    let line = process.read_stdout().await.unwrap().unwrap();
    let grandchild_pid: u32 = std::str::from_utf8(&line).unwrap().trim().parse().unwrap();
    assert!(process.wait().await.unwrap().is_success);
    backend.destroy(process.id()).await.unwrap();

    // Wait briefly for the kernel to reap the killed grandchild.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match crate::reconcile::read_proc_stat(grandchild_pid).unwrap() {
                None => break,
                Some(stat) if matches!(stat.state, 'Z' | 'X') => break,
                Some(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .expect("grandchild in child process group should be terminated on leader exit");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn local_process_enforces_no_new_privs_and_separate_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: true,
        allowed_uids: BTreeSet::new(),
        allowed_gids: BTreeSet::new(),
    });
    let parent_pgrp = u32::try_from(nix::unistd::getpgrp().as_raw()).unwrap();
    let mut spec = LaunchSpec::new("/bin/sh", dir.path(), dir.path());
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    spec.arguments = vec![
        "-c".to_owned(),
        "grep '^NoNewPrivs:' /proc/self/status; cut -d' ' -f1,5 /proc/self/stat".to_owned(),
    ];
    let process = backend.spawn(spec).await.unwrap();
    let mut output = Vec::new();
    while let Some(chunk) = process.read_stdout().await.unwrap() {
        output.extend_from_slice(&chunk);
    }
    assert!(process.wait().await.unwrap().is_success);
    let text = String::from_utf8(output).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next().unwrap().trim(), "NoNewPrivs:\t1");
    let ids: Vec<u32> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .map(|part| part.parse().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1], "child must lead its own process group");
    assert_ne!(ids[1], parent_pgrp);
}

#[tokio::test]
async fn local_backend_fails_closed_on_unsupported_capabilities_and_isolation_requests() {
    use gatehouse_wire::RuntimeCapability;
    use orch_runtime::{Mount, NetworkPolicy, ResourceLimits, RuntimeError};

    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("must-not-run");
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: false,
        is_root_allowed: false,
        allowed_uids: BTreeSet::from([4_242]),
        allowed_gids: BTreeSet::from([4_242]),
    });
    assert_eq!(
        backend.capabilities(),
        BTreeSet::from([RuntimeCapability::ProcessExecution, RuntimeCapability::Pty])
    );

    let make_spec = || {
        let mut spec = LaunchSpec::new("/bin/sh", dir.path(), dir.path());
        spec.arguments = vec!["-c".into(), format!("touch '{}'", sentinel.display())];
        spec.identity = RuntimeIdentity::Unix {
            uid: 4_242,
            gid: 4_242,
            supplementary_groups: Vec::new(),
        };
        spec
    };

    for capability in [
        RuntimeCapability::IndependentTermination,
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::SecretIsolation,
        RuntimeCapability::NetworkIsolation,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::ServiceTunnels,
        RuntimeCapability::ResourceLimits,
        RuntimeCapability::DurableReattachment,
    ] {
        let mut spec = make_spec();
        spec.required_capabilities.insert(capability);
        assert!(
            matches!(
                backend.ensure_supported(&spec),
                Err(RuntimeError::Unsupported(_))
            ),
            "capability {capability:?} must fail closed in ensure_supported"
        );
        assert!(
            matches!(backend.spawn(spec).await, Err(RuntimeError::Unsupported(_))),
            "capability {capability:?} must fail closed before spawn"
        );
    }

    for policy in [NetworkPolicy::None, NetworkPolicy::Loopback] {
        let mut spec = make_spec();
        spec.network = policy;
        assert!(matches!(
            backend.spawn(spec).await,
            Err(RuntimeError::Unsupported(_))
        ));
    }

    let mut cpu_spec = make_spec();
    cpu_spec.resource_limits = ResourceLimits {
        cpu_cores: Some(1.0),
        ..ResourceLimits::default()
    };
    assert!(matches!(
        backend.spawn(cpu_spec).await,
        Err(RuntimeError::Unsupported(_))
    ));

    let mut current_spec = make_spec();
    current_spec.identity = RuntimeIdentity::Current;
    assert!(matches!(
        backend.spawn(current_spec).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));

    let mut mount_spec = make_spec();
    mount_spec.mounts.push(Mount {
        source: dir.path().to_path_buf(),
        target: "/workspace".into(),
        is_read_only: false,
    });
    assert!(matches!(
        backend.spawn(mount_spec).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));

    assert!(
        !sentinel.exists(),
        "rejected launches must never execute the target command"
    );
}
