use std::os::unix::fs::PermissionsExt;

use crate::{PodmanBackend, PodmanBackendConfig};
use orch_runtime::{ExecutionBackend, LaunchSpec, ProcessSignal, ResourceLimits, RuntimeIdentity};

// Prevent concurrent fork/write ETXTBSY races across tests that execute freshly written scripts.
static SCRIPT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn config(path: &std::path::Path, executable: &std::path::Path) -> PodmanBackendConfig {
    PodmanBackendConfig {
        identity_mapping: crate::ContainerIdentityMapping::Host,
        executable: executable.to_str().unwrap().into(),
        state_directory: path.into(),
        outbound_network: "bridge".into(),
        default_limits: ResourceLimits::default(),
        tmpfs_bytes: 1_048_576,
    }
}

fn spec() -> LaunchSpec {
    let mut spec = LaunchSpec::new("agent", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: vec![],
    };
    spec.container_image = Some(format!(
        "registry.example.test/agent@sha256:{}",
        "a".repeat(64)
    ));
    spec
}

#[tokio::test]
async fn podman_create_attach_signal_and_destroy_use_owned_ids() {
    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("engine");
    let log = temporary.path().join("calls");
    std::fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$@" >> '{}'
case "$1" in
info) printf 'false false\n' ;;
create) exit 0 ;;
start) cat ;;
kill|rm) exit 0 ;;
inspect) printf 'host\n' ;;
*) exit 91 ;;
esac
"#,
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = PodmanBackend::new(config(temporary.path(), &executable)).unwrap();
    let process = backend.spawn(spec()).await.unwrap();
    assert!(process.id().as_str().starts_with("podman:gatehouse-"));
    process.write_stdin(b"hello\n").await.unwrap();
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"hello\n"
    );
    process.signal(ProcessSignal::Interrupt).await.unwrap();
    process.close_stdin().await.unwrap();
    assert!(process.wait().await.unwrap().is_success);
    backend.destroy(process.id()).await.unwrap();
    let calls = std::fs::read_to_string(log).unwrap();
    for argument in [
        "--read-only-tmpfs=false",
        "--security-opt=no-new-privileges",
        "--cap-drop=ALL",
        "--attach",
        "--interactive",
        "INT",
        "rm",
        "--force",
    ] {
        assert!(calls.lines().any(|line| line == argument), "{argument}");
    }
    let wrong = orch_runtime::RuntimeProcessId::parse("docker:gatehouse-other").unwrap();
    assert!(backend.destroy(&wrong).await.is_err());
}

#[tokio::test]
async fn registry_pull_uses_authfile_and_erases_it_after_failure() {
    use gatehouse_wire::{
        ActorId, CredentialLease, CredentialPurpose, HarnessKind, ProfileId, SessionId,
    };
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
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("engine");
    let capture = temporary.path().join("auth-path");
    std::fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
if [ "$1" = info ]; then printf 'false false\n'; exit 0; fi
[ "$1" = pull ] || exit 91
[ "$2" = --authfile ] || exit 92
[ -f "$3" ] || exit 93
printf '%s' "$3" > '{}'
exit 1
"#,
            capture.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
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
    let backend = PodmanBackend::new(config(temporary.path(), &executable))
        .unwrap()
        .with_registry_access(Arc::new(Broker), lease, scope, "robot".into())
        .unwrap();
    assert!(backend.spawn(spec()).await.is_err());
    let auth_path = std::fs::read_to_string(capture).unwrap();
    assert!(auth_path.ends_with("config.json"));
    assert!(!std::path::Path::new(&auth_path).exists());
}

#[tokio::test]
async fn rootless_engine_is_rejected_before_create() {
    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("engine");
    std::fs::write(
        &executable,
        "#!/bin/sh\n[ \"$1\" = info ] || exit 91\nprintf 'true false\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = PodmanBackend::new(config(temporary.path(), &executable)).unwrap();
    assert!(matches!(
        backend.spawn(spec()).await,
        Err(orch_runtime::RuntimeError::Unsupported(_))
    ));
}

#[tokio::test]
async fn host_identity_accepts_rootful_local_podman_and_rejects_rootless_or_remote() {
    use orch_runtime::{HostIdentity, RuntimeError};
    let _guard = SCRIPT_TEST_LOCK.lock().await;

    let identity = RuntimeIdentity::Unix {
        uid: 1001,
        gid: 1002,
        supplementary_groups: Vec::new(),
    };
    let make = |dir: &std::path::Path, info_line: &str| {
        let executable = dir.join("podman-mock");
        std::fs::write(
            &executable,
            format!("#!/bin/sh\n[ \"$1\" = info ] || exit 91\nprintf '{info_line}\\n'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        PodmanBackend::new(config(dir, &executable)).unwrap()
    };

    let rootful_dir = tempfile::tempdir().unwrap();
    let rootful = make(rootful_dir.path(), "false false");
    assert_eq!(
        rootful.host_identity(&identity).await.unwrap(),
        Some(HostIdentity {
            uid: 1001,
            gid: 1002,
        })
    );

    for (case, info) in [("rootless", "true false"), ("remote", "false true")] {
        let dir = tempfile::tempdir().unwrap();
        let backend = make(dir.path(), info);
        assert!(
            matches!(
                backend.host_identity(&identity).await,
                Err(RuntimeError::Unsupported(_))
            ),
            "Podman case {case} must be rejected"
        );
    }
}

#[tokio::test]
async fn podman_reconcile_removes_orphaned_container_with_podman_prefix() {
    use orch_runtime::{PersistedRuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome};

    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("podman-reconcile");
    let log = dir.path().join("calls.log");
    std::fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
if [ "$1" = inspect ] && [ "$4" = gatehouse-pod ]; then
  printf 'true 0\n'
  exit 0
fi
if [ "$1" = rm ] && [ "$2" = --force ] && [ "$3" = gatehouse-pod ]; then
  exit 0
fi
exit 91
"#,
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = PodmanBackend::new(config(dir.path(), &executable)).unwrap();

    let id = RuntimeProcessId::parse("podman:gatehouse-pod").unwrap();
    let identity = PersistedRuntimeIdentity::Container {
        container_name: "gatehouse-pod".into(),
        network_name: None,
        firewall_handle: None,
    };
    assert_eq!(
        backend.reconcile_runtime(&id, &identity).await.unwrap(),
        RuntimeReconcileOutcome::Terminated
    );
    let wrong_prefix = RuntimeProcessId::parse("docker:gatehouse-pod").unwrap();
    assert!(
        backend
            .reconcile_runtime(&wrong_prefix, &identity)
            .await
            .is_err()
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("rm --force gatehouse-pod"));
}

#[tokio::test]
async fn podman_backend_fails_closed_on_unsupported_capabilities_before_invoking_engine() {
    use gatehouse_wire::RuntimeCapability;
    use orch_runtime::{NetworkPolicy, RuntimeError};
    use std::collections::BTreeSet;

    let _guard = SCRIPT_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let invoked = dir.path().join("podman-invoked");
    let executable = dir.path().join("podman-sentinel");
    std::fs::write(
        &executable,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", invoked.display()),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = PodmanBackend::new(config(dir.path(), &executable)).unwrap();

    assert_eq!(
        backend.capabilities(),
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::Pty,
        ])
    );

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
        let mut requested = spec();
        requested.required_capabilities.insert(capability);
        assert!(
            matches!(
                backend.ensure_supported(&requested),
                Err(RuntimeError::Unsupported(_))
            ),
            "Podman must reject unadvertised capability {capability:?}"
        );
        assert!(
            matches!(
                backend.spawn(requested).await,
                Err(RuntimeError::Unsupported(_))
            ),
            "Podman spawn must fail closed before calling engine for {capability:?}"
        );
    }

    let mut loopback = spec();
    loopback.network = NetworkPolicy::Loopback;
    assert!(matches!(
        backend.spawn(loopback).await,
        Err(RuntimeError::Unsupported(_))
    ));

    assert!(
        !invoked.exists(),
        "capability or network-policy mismatch must never invoke the Podman CLI"
    );
}

#[tokio::test]
async fn podman_live_engine_conformance_skips_cleanly_when_unavailable() {
    let probe = tokio::process::Command::new("podman")
        .args(["info", "--format", "{{.Host.Security.Rootless}}"])
        .output()
        .await;
    let Ok(output) = probe else {
        return;
    };
    if !output.status.success() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let backend = PodmanBackend::new(PodmanBackendConfig {
        identity_mapping: crate::ContainerIdentityMapping::Host,
        executable: "podman".into(),
        state_directory: dir.path().into(),
        outbound_network: "bridge".into(),
        default_limits: ResourceLimits::default(),
        tmpfs_bytes: 1_048_576,
    })
    .unwrap();
    let mut unsupported = spec();
    unsupported
        .required_capabilities
        .insert(gatehouse_wire::RuntimeCapability::NetworkIsolation);
    assert!(matches!(
        backend.spawn(unsupported).await,
        Err(orch_runtime::RuntimeError::Unsupported(_))
    ));
}
