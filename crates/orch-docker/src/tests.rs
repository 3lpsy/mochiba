use std::ffi::OsString;

use orch_runtime::{LaunchSpec, Mount, ResourceLimits, RuntimeIdentity};

use crate::DockerBackendConfig;
use crate::command::CreateCommand;
use crate::env_file::EnvironmentFile;

// Prevent concurrent fork/write ETXTBSY races across tests that execute freshly written scripts.
#[cfg(unix)]
static SCRIPT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn config(path: &std::path::Path) -> DockerBackendConfig {
    DockerBackendConfig {
        identity_mapping: crate::ContainerIdentityMapping::Host,
        executable: "docker".to_owned(),
        state_directory: path.to_path_buf(),
        outbound_network: "bridge".to_owned(),
        default_limits: ResourceLimits {
            memory_bytes: Some(1024 * 1024),
            cpu_cores: Some(1.0),
            pids: Some(64),
        },
        tmpfs_bytes: 1024 * 1024,
    }
}

#[test]
fn create_plan_always_applies_container_hardening() {
    let temporary = tempfile::TempDir::new().unwrap();
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "a".repeat(64)));
    spec.mounts.push(Mount {
        source: temporary.path().to_path_buf(),
        target: "/workspace".into(),
        is_read_only: false,
    });
    let plan = CreateCommand::build(
        &config(temporary.path()),
        orch_runtime::BackendKind::Docker,
        "gatehouse-test",
        &spec,
        None,
        None,
    )
    .unwrap();
    for required in [
        "--cap-drop=ALL",
        "--rm",
        "--security-opt=no-new-privileges:true",
        "--read-only",
        "--pids-limit",
        "--memory",
        "--cpus",
    ] {
        assert!(
            plan.args.contains(&OsString::from(required)),
            "missing {required}"
        );
    }
    assert!(!plan.args.iter().any(|arg| arg == "/var/run/docker.sock"));
}

#[test]
fn secrets_never_enter_docker_command_arguments() {
    let temporary = tempfile::TempDir::new().unwrap();
    let mut spec = LaunchSpec::new("claude", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "b".repeat(64)));
    spec.environment
        .insert_secret("PROVIDER_TOKEN", "never-in-argv")
        .unwrap();
    let env_path = temporary.path().join("private.env");
    let plan = CreateCommand::build(
        &config(temporary.path()),
        orch_runtime::BackendKind::Docker,
        "gatehouse-test",
        &spec,
        Some(&env_path),
        None,
    )
    .unwrap();
    assert!(
        !plan
            .args
            .iter()
            .any(|argument| argument.to_string_lossy().contains("never-in-argv"))
    );
}

#[cfg(unix)]
#[test]
fn container_engine_socket_mounts_are_rejected() {
    let temporary = tempfile::TempDir::new().unwrap();
    let socket = temporary.path().join("docker.sock");
    std::fs::write(&socket, "not really a socket").unwrap();
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "c".repeat(64)));
    spec.mounts.push(Mount {
        source: socket,
        target: "/var/run/docker.sock".into(),
        is_read_only: false,
    });
    assert!(
        CreateCommand::build(
            &config(temporary.path()),
            orch_runtime::BackendKind::Docker,
            "gatehouse-test",
            &spec,
            None,
            None,
        )
        .is_err()
    );
}

#[test]
fn environment_file_collision_does_not_remove_existing_state() {
    let temporary = tempfile::TempDir::new().unwrap();
    let directory = temporary.path().join("environment");
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("gatehouse-existing.env");
    std::fs::write(&path, "owned elsewhere").unwrap();
    let mut environment = orch_runtime::EnvironmentVariables::default();
    environment.insert_plain("HOME", "/home/agent").unwrap();

    assert!(EnvironmentFile::create(&directory, "gatehouse-existing", &environment).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "owned elsewhere");
}

#[cfg(unix)]
#[tokio::test]
async fn registry_pull_uses_ephemeral_engine_config_and_cleans_failure() {
    use gatehouse_wire::{
        ActorId, CredentialLease, CredentialPurpose, HarnessKind, ProfileId, SessionId,
    };
    use orch_runtime::ExecutionBackend;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    struct Broker;
    impl orch_secrets::CredentialBroker for Broker {
        fn redeem(
            &self,
            _: &CredentialLease,
            _: &orch_secrets::SessionCredentialScope,
            _: u64,
        ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
            Ok(orch_runtime::SecretString::new("mock-registry-password"))
        }
    }
    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let temporary = tempfile::TempDir::new().unwrap();
    let script = temporary.path().join("engine");
    let capture = temporary.path().join("config-path");
    std::fs::write(&script, format!("#!/bin/sh\nif [ \"$1\" = context ]; then printf unix:///var/run/docker.sock; exit 0; fi\nif [ \"$1\" = info ]; then printf '[]'; exit 0; fi\n[ \"$1\" = --config ] || exit 91\n[ -f \"$2/config.json\" ] || exit 92\n[ \"$3\" = pull ] || exit 93\nprintf '%s' \"$2\" > '{}'\nexit 1\n", capture.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let scope = orch_secrets::SessionCredentialScope {
        actor_id: ActorId::new(),
        session_id: SessionId::new(),
        orchestrator_id: "orch".into(),
        profile_id: ProfileId::new(),
        harness: HarnessKind::OpenCode,
    };
    let lease = CredentialLease {
        credential_id: "registry".into(),
        version: 1,
        actor_id: scope.actor_id,
        session_id: scope.session_id,
        orchestrator_id: scope.orchestrator_id.clone(),
        profile_id: scope.profile_id,
        harness: scope.harness,
        environment_name: "REGISTRY_TOKEN".into(),
        purpose: CredentialPurpose::RegistryPull,
        recipient: "registry.example.test".into(),
        expires_at_unix_seconds: u64::MAX,
    };
    let mut configuration = config(temporary.path());
    configuration.executable = script.to_string_lossy().into_owned();
    let backend = crate::DockerBackend::new(configuration)
        .unwrap()
        .with_registry_access(Arc::new(Broker), lease, scope, "robot".into())
        .unwrap();
    let mut spec = LaunchSpec::new("agent", "/workspace", "/home/agent");
    spec.container_image = Some(format!(
        "registry.example.test/agent@sha256:{}",
        "a".repeat(64)
    ));
    assert!(backend.spawn(spec).await.is_err());
    let config_path = std::fs::read_to_string(capture).unwrap();
    assert!(!std::path::Path::new(&config_path).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn host_identity_accepts_verified_rootful_engine_and_rejects_remapped_or_remote() {
    use orch_runtime::{ExecutionBackend, HostIdentity, RuntimeError};
    use std::os::unix::fs::PermissionsExt;
    let _guard = SCRIPT_TEST_LOCK.lock().await;

    let make_backend = |dir: &std::path::Path, body: &str| {
        let script = dir.join("docker-mock");
        std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut cfg = config(dir);
        cfg.executable = script.to_string_lossy().into_owned();
        crate::DockerBackend::new(cfg).unwrap()
    };

    let identity = RuntimeIdentity::Unix {
        uid: 1001,
        gid: 1002,
        supplementary_groups: Vec::new(),
    };

    let valid_dir = tempfile::TempDir::new().unwrap();
    let valid = make_backend(
        valid_dir.path(),
        "if [ \"$1\" = context ]; then printf 'unix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then printf '[]\\n'; exit 0; fi\nexit 91",
    );
    assert_eq!(
        valid.host_identity(&identity).await.unwrap(),
        Some(HostIdentity {
            uid: 1001,
            gid: 1002,
        })
    );
    assert!(matches!(
        valid.host_identity(&RuntimeIdentity::Current).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));

    for (case, body) in [
        (
            "rootless",
            "if [ \"$1\" = context ]; then printf 'unix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then printf '[\"name=rootless\"]\\n'; exit 0; fi\nexit 91",
        ),
        (
            "userns",
            "if [ \"$1\" = context ]; then printf 'unix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then printf '[\"name=userns\"]\\n'; exit 0; fi\nexit 91",
        ),
        (
            "remote_context",
            "if [ \"$1\" = context ]; then printf 'ssh://remote.example\\n'; exit 0; fi\nexit 91",
        ),
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let backend = make_backend(dir.path(), body);
        assert!(
            matches!(
                backend.host_identity(&identity).await,
                Err(RuntimeError::Unsupported(_))
            ),
            "Docker case {case} must be rejected"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reconcile_inspects_and_removes_orphaned_containers() {
    use orch_runtime::{
        ExecutionBackend, PersistedRuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
    };
    use std::os::unix::fs::PermissionsExt;

    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let dir = tempfile::TempDir::new().unwrap();
    let calls_log = dir.path().join("calls.log");
    let script = dir.path().join("docker-reconcile");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
if [ "$1" = inspect ]; then
  case "$4" in
    gatehouse-running) printf 'true 0\n'; exit 0 ;;
    gatehouse-exited) printf 'false 137\n'; exit 0 ;;
    gatehouse-missing) printf 'Error: No such container: %s\n' "$4" >&2; exit 1 ;;
  esac
fi
if [ "$1" = rm ] && [ "$2" = --force ]; then
  exit 0
fi
exit 91
"#,
            calls_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut cfg = config(dir.path());
    cfg.executable = script.to_string_lossy().into_owned();
    let backend = crate::DockerBackend::new(cfg).unwrap();

    let running_id = RuntimeProcessId::parse("docker:gatehouse-running").unwrap();
    let running_identity = PersistedRuntimeIdentity::Container {
        container_name: "gatehouse-running".into(),
        network_name: None,
        firewall_handle: None,
    };
    assert_eq!(
        backend
            .reconcile_runtime(&running_id, &running_identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::Terminated
    );

    let exited_id = RuntimeProcessId::parse("docker:gatehouse-exited").unwrap();
    let exited_identity = PersistedRuntimeIdentity::Container {
        container_name: "gatehouse-exited".into(),
        network_name: None,
        firewall_handle: None,
    };
    assert_eq!(
        backend
            .reconcile_runtime(&exited_id, &exited_identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );

    let missing_id = RuntimeProcessId::parse("docker:gatehouse-missing").unwrap();
    let missing_identity = PersistedRuntimeIdentity::Container {
        container_name: "gatehouse-missing".into(),
        network_name: None,
        firewall_handle: None,
    };
    assert_eq!(
        backend
            .reconcile_runtime(&missing_id, &missing_identity)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );

    // Mismatched container name vs process_id must be rejected.
    assert!(
        backend
            .reconcile_runtime(&running_id, &exited_identity)
            .await
            .is_err()
    );

    let calls = std::fs::read_to_string(&calls_log).unwrap();
    assert!(calls.contains("rm --force gatehouse-running"));
    assert!(calls.contains("rm --force gatehouse-exited"));
    assert!(!calls.contains("rm --force gatehouse-missing"));
}

#[cfg(unix)]
#[tokio::test]
async fn docker_backend_fails_closed_on_unsupported_capabilities_before_invoking_engine() {
    use gatehouse_wire::RuntimeCapability;
    use orch_runtime::{ExecutionBackend, NetworkPolicy, RuntimeError};
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt;

    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let dir = tempfile::TempDir::new().unwrap();
    let invoked = dir.path().join("engine-invoked");
    let script = dir.path().join("docker-sentinel");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", invoked.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let mut cfg = config(dir.path());
    cfg.executable = script.to_string_lossy().into_owned();
    let backend = crate::DockerBackend::new(cfg).unwrap();
    assert_eq!(
        backend.capabilities(),
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::Pty,
        ])
    );

    let make_spec = || {
        let mut spec = LaunchSpec::new("agent", "/workspace", "/home/agent");
        spec.identity = RuntimeIdentity::Unix {
            uid: 1000,
            gid: 1000,
            supplementary_groups: Vec::new(),
        };
        spec.container_image = Some(format!("agent@sha256:{}", "d".repeat(64)));
        spec
    };

    for capability in [
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::SecretIsolation,
        RuntimeCapability::NetworkIsolation,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::ServiceTunnels,
        RuntimeCapability::DurableReattachment,
    ] {
        let mut spec = make_spec();
        spec.required_capabilities.insert(capability);
        assert!(
            matches!(
                backend.ensure_supported(&spec),
                Err(RuntimeError::Unsupported(_))
            ),
            "Docker must reject unadvertised capability {capability:?}"
        );
        assert!(
            matches!(backend.spawn(spec).await, Err(RuntimeError::Unsupported(_))),
            "Docker spawn must fail closed before calling engine for {capability:?}"
        );
    }

    let mut loopback = make_spec();
    loopback.network = NetworkPolicy::Loopback;
    assert!(matches!(
        backend.spawn(loopback).await,
        Err(RuntimeError::Unsupported(_))
    ));

    assert!(
        !invoked.exists(),
        "capability or network-policy mismatch must never invoke the Docker CLI"
    );
}

#[test]
fn docker_create_command_enforces_disabled_network_and_rejects_current_identity() {
    use orch_runtime::NetworkPolicy;

    let temporary = tempfile::TempDir::new().unwrap();
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1001,
        gid: 1002,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "e".repeat(64)));
    spec.network = NetworkPolicy::None;
    let plan = CreateCommand::build(
        &config(temporary.path()),
        orch_runtime::BackendKind::Docker,
        "gatehouse-net",
        &spec,
        None,
        None,
    )
    .unwrap();
    let network_pos = plan
        .args
        .iter()
        .position(|arg| arg == "--network")
        .expect("missing --network flag");
    assert_eq!(plan.args[network_pos + 1], "none");
    let user_pos = plan
        .args
        .iter()
        .position(|arg| arg == "--user")
        .expect("missing --user flag");
    assert_eq!(plan.args[user_pos + 1], "1001:1002");

    spec.identity = RuntimeIdentity::Current;
    assert!(
        CreateCommand::build(
            &config(temporary.path()),
            orch_runtime::BackendKind::Docker,
            "gatehouse-net",
            &spec,
            None,
            None,
        )
        .is_err()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn docker_and_podman_isolation_verification_bridge_flags_and_pty_guard() {
    use async_trait::async_trait;
    use gatehouse_wire::RuntimeCapability;
    use orch_network::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, NetworkEnforcer};
    use orch_runtime::{
        BackendKind, ExecutionBackend, NetworkIsolationSpec, PtySpec, RuntimeError,
        RuntimeProcessId,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    struct MockEnforcer {
        verified: AtomicBool,
        removed: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl NetworkEnforcer for MockEnforcer {
        async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
            self.verified.store(true, Ordering::SeqCst);
            Ok(EnforcerStatus {
                is_verified: true,
                backend: "mock".into(),
                detail: "ok".into(),
            })
        }
        fn is_verified(&self) -> bool {
            self.verified.load(Ordering::SeqCst)
        }
        async fn apply(
            &self,
            _target: &EnforcementTarget,
            _isolation: &NetworkIsolationSpec,
        ) -> Result<AppliedRuleHandle, RuntimeError> {
            Ok(AppliedRuleHandle {
                handle_id: "nft:gh_test:ghbr01".into(),
            })
        }
        async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError> {
            self.removed.lock().unwrap().push(handle_id.to_owned());
            Ok(())
        }
    }

    struct MockRunner {
        stdout: Vec<u8>,
        calls: Mutex<Vec<Vec<String>>>,
    }
    #[async_trait]
    impl crate::ContainerCommandRunner for MockRunner {
        async fn run(
            &self,
            _executable: &str,
            args: &[OsString],
            _op: &'static str,
        ) -> Result<crate::CommandOutput, RuntimeError> {
            self.calls.lock().unwrap().push(
                args.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
            );
            Ok(crate::CommandOutput {
                is_success: true,
                stdout: self.stdout.clone(),
                stderr: Vec::new(),
            })
        }
    }

    let dir = tempfile::TempDir::new().unwrap();
    // Rootless Podman must fail verification closed and never advertise NetworkIsolation.
    let enforcer = Arc::new(MockEnforcer {
        verified: AtomicBool::new(false),
        removed: Mutex::new(Vec::new()),
    });
    let rootless_runner = Arc::new(MockRunner {
        stdout: b"true false\n".to_vec(),
        calls: Mutex::new(Vec::new()),
    });
    let podman = crate::DockerBackend::new_podman(config(dir.path()))
        .unwrap()
        .with_network_enforcer(enforcer.clone())
        .with_command_runner(rootless_runner);
    assert!(!podman.verify_network_isolation().await.unwrap());
    assert!(
        !podman
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    // Rootful Docker verifies and advertises NetworkIsolation + cleans up persisted network & firewall handle.
    let ok_runner = Arc::new(MockRunner {
        stdout: b"false 0\n".to_vec(),
        calls: Mutex::new(Vec::new()),
    });
    let docker = crate::DockerBackend::new(config(dir.path()))
        .unwrap()
        .with_network_enforcer(enforcer.clone())
        .with_command_runner(ok_runner.clone());
    assert!(docker.verify_network_isolation().await.unwrap());
    assert!(
        docker
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    let id = RuntimeProcessId::parse("docker:gatehouse-reconcile1").unwrap();
    let persisted = orch_runtime::PersistedRuntimeIdentity::Container {
        container_name: "gatehouse-reconcile1".into(),
        network_name: Some("gatehouse-net-abcd1234".into()),
        firewall_handle: Some("nft:gh_test:ghbrabcd1234".into()),
    };
    docker.reconcile_runtime(&id, &persisted).await.unwrap();
    assert_eq!(
        *enforcer.removed.lock().unwrap(),
        vec!["nft:gh_test:ghbrabcd1234"]
    );
    let recorded = ok_runner.calls.lock().unwrap().clone();
    assert!(
        recorded
            .iter()
            .any(|args| args == &["network", "rm", "gatehouse-net-abcd1234"])
    );

    // PTY rejects untracked containers.
    let bad_pty = PtySpec {
        process_id: id,
        working_directory: "/workspace".into(),
        home_directory: "/home/agent".into(),
        identity: RuntimeIdentity::Unix {
            uid: 1000,
            gid: 1000,
            supplementary_groups: vec![],
        },
        columns: 80,
        rows: 24,
        command: None,
    };
    assert!(matches!(
        docker.spawn_pty(bad_pty).await,
        Err(RuntimeError::Unsupported(_))
    ));
    let _ = BackendKind::Docker;
}

#[cfg(unix)]
#[tokio::test]
async fn docker_live_daemon_conformance_skips_cleanly_when_unavailable() {
    use orch_runtime::ExecutionBackend;

    let probe = tokio::process::Command::new("docker")
        .args(["info", "--format", "{{.ID}}"])
        .output()
        .await;
    let Ok(output) = probe else {
        return;
    };
    if !output.status.success() {
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let backend = crate::DockerBackend::new(config(dir.path())).unwrap();
    let mut spec = LaunchSpec::new("true", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "f".repeat(64)));
    spec.required_capabilities
        .insert(gatehouse_wire::RuntimeCapability::NetworkIsolation);
    assert!(matches!(
        backend.spawn(spec).await,
        Err(orch_runtime::RuntimeError::Unsupported(_))
    ));
}

#[test]
fn docker_and_podman_policy_network_disables_unwanted_dns_forwarding() {
    use orch_runtime::{BackendKind, NetworkIsolationSpec, NetworkPolicy};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let dir = tempfile::TempDir::new().unwrap();
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(format!("agent@sha256:{}", "e".repeat(64)));
    spec.network = NetworkPolicy::Policy;
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "sess-dns".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 8080),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![],
    });

    // Empty dns_servers forces --dns 127.0.0.1 so Docker embedded DNS cannot exfiltrate.
    let plan = CreateCommand::build(
        &config(dir.path()),
        BackendKind::Docker,
        "gatehouse-dns1",
        &spec,
        None,
        Some("gatehouse-net-abcd1234"),
    )
    .unwrap();
    let dns_pos = plan
        .args
        .iter()
        .position(|a| a == "--dns")
        .expect("missing --dns flag");
    assert_eq!(plan.args[dns_pos + 1], "127.0.0.1");

    // Explicit dns_servers are forwarded as --dns flags.
    spec.network_isolation.as_mut().unwrap().dns_servers =
        vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 53))];
    let plan2 = CreateCommand::build(
        &config(dir.path()),
        BackendKind::Docker,
        "gatehouse-dns2",
        &spec,
        None,
        Some("gatehouse-net-abcd1234"),
    )
    .unwrap();
    let dns_pos2 = plan2
        .args
        .iter()
        .position(|a| a == "--dns")
        .expect("missing --dns flag");
    assert_eq!(plan2.args[dns_pos2 + 1], "10.0.0.53");
}
