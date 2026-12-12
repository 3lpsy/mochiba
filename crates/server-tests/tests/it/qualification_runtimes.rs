use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::RuntimeCapability;
use orch_docker::{DockerBackend, DockerBackendConfig};
use orch_network::{FirewallEngine, HostPacketEnforcer, NetworkEnforcer};
use orch_podman::PodmanBackend;
use orch_runtime::{
    ExecutionBackend, LaunchSpec, NetworkPolicy, PtySpec, ResourceLimits, RuntimeIdentity,
};

const ENV_RUNTIMES: &str = "MOCHIBA_QUALIFY_RUNTIMES";
const ENV_REQUIRED: &str = "MOCHIBA_QUALIFY_REQUIRED";
const ENV_TEST_IMAGE: &str = "MOCHIBA_QUALIFY_TEST_IMAGE";

fn parse_selected_runtimes(raw: &str) -> BTreeSet<String> {
    let mut selected = BTreeSet::new();
    for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if entry.eq_ignore_ascii_case("all") {
            for runtime in ["docker", "podman", "kubernetes", "libvirt", "firecracker"] {
                selected.insert(runtime.to_owned());
            }
        } else {
            selected.insert(entry.to_ascii_lowercase());
        }
    }
    selected
}

fn qualification_runtimes() -> Option<BTreeSet<String>> {
    let required = std::env::var(ENV_REQUIRED).is_ok_and(|value| value.trim() == "1");
    match std::env::var(ENV_RUNTIMES) {
        Ok(value) if !value.trim().is_empty() => Some(parse_selected_runtimes(&value)),
        _ if required => panic!("{ENV_RUNTIMES} must be set when {ENV_REQUIRED}=1"),
        _ => None,
    }
}

#[test]
fn qualification_runtime_selector_parses_subsets_and_all() {
    let subset = parse_selected_runtimes("docker, Kubernetes ");
    assert_eq!(
        subset,
        BTreeSet::from(["docker".to_owned(), "kubernetes".to_owned()])
    );
    let all = parse_selected_runtimes("all");
    assert_eq!(all.len(), 5);
    assert!(all.contains("firecracker"));
    assert!(all.contains("libvirt"));
}

/// Opt-in live runtime qualification: probes `NetworkEnforcer::verify()` and optional
/// container/pod/VM spawn + PTY smoke checks when `MOCHIBA_QUALIFY_RUNTIMES` is provisioned.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn qualification_runtimes_live_probes() {
    let Some(runtimes) = qualification_runtimes() else {
        return;
    };
    let required = std::env::var(ENV_REQUIRED).is_ok_and(|value| value.trim() == "1");
    let test_image = std::env::var(ENV_TEST_IMAGE)
        .ok()
        .filter(|value| !value.trim().is_empty());

    let host_fw = Arc::new(HostPacketEnforcer::new(FirewallEngine::Nftables, None));
    let fw_status = host_fw.verify().await.expect("probe host nftables");
    eprintln!(
        "host packet enforcer: verified={} backend={} detail={}",
        fw_status.is_verified, fw_status.backend, fw_status.detail
    );

    if runtimes.contains("docker") {
        let dir = tempfile::tempdir().unwrap();
        let backend = DockerBackend::new(DockerBackendConfig {
            identity_mapping: orch_docker::ContainerIdentityMapping::Host,
            executable: "docker".into(),
            state_directory: dir.path().join("docker"),
            outbound_network: "bridge".into(),
            default_limits: ResourceLimits::default(),
            tmpfs_bytes: 64 * 1024 * 1024,
        })
        .unwrap()
        .with_network_enforcer(Arc::clone(&host_fw) as Arc<dyn NetworkEnforcer>);
        let verified = backend.verify_network_isolation().await.unwrap();
        eprintln!("docker network isolation verified={verified}");
        if required {
            assert!(
                verified,
                "docker network isolation must verify when {ENV_REQUIRED}=1"
            );
        }
        if let Some(image) = &test_image {
            smoke_container_spawn_and_pty(&backend, image).await;
        }
    }

    if runtimes.contains("podman") {
        let dir = tempfile::tempdir().unwrap();
        let backend = PodmanBackend::new(DockerBackendConfig {
            identity_mapping: orch_docker::ContainerIdentityMapping::Host,
            executable: "podman".into(),
            state_directory: dir.path().join("podman"),
            outbound_network: "bridge".into(),
            default_limits: ResourceLimits::default(),
            tmpfs_bytes: 64 * 1024 * 1024,
        })
        .unwrap()
        .with_network_enforcer(Arc::clone(&host_fw) as Arc<dyn NetworkEnforcer>);
        let verified = backend.verify_network_isolation().await.unwrap();
        eprintln!("podman network isolation verified={verified}");
        if required {
            assert!(
                verified,
                "podman network isolation must verify when {ENV_REQUIRED}=1"
            );
        }
        if let Some(image) = &test_image {
            smoke_container_spawn_and_pty(&backend, image).await;
        }
    }

    if runtimes.contains("libvirt") {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = orch_libvirt::LibvirtBackendConfig {
            connection_uri: std::env::var("MOCHIBA_LIBVIRT_URI")
                .unwrap_or_else(|_| "qemu:///system".into()),
            state_directory: dir.path().join("libvirt"),
            network: "default".into(),
            nwfilter: None,
            is_network_isolation_enabled: true,
            is_guest_pty_enabled: true,
            is_port_forward_enabled: true,
            image_source: orch_libvirt::ImageSourceMode::VmDisk {
                base_disk_image: Some(PathBuf::from("/var/lib/libvirt/images/base.qcow2")),
                default_disk_blob: None,
            },
            supervisor_transport: orch_libvirt::SupervisorTransport::VirtioSerial {
                socket_directory: dir.path().join("sockets"),
            },
            defaults: orch_libvirt::DomainDefaults::default(),
            tools: orch_libvirt::ToolPaths::default(),
        };
        cfg.is_network_isolation_enabled = true;
        let backend = orch_libvirt::LibvirtBackend::new(cfg).unwrap();
        let verified = backend.verify_network_isolation().await.unwrap();
        eprintln!("libvirt nwfilter verified={verified}");
        if required {
            assert!(
                verified,
                "libvirt nwfilter must verify when {ENV_REQUIRED}=1"
            );
        }
    }

    if runtimes.contains("kubernetes")
        && let Ok(api_url) = std::env::var("MOCHIBA_KUBERNETES_API_URL")
    {
        let cfg =
            orch_kubernetes::KubernetesBackendConfig {
                api_url,
                namespace: std::env::var("MOCHIBA_KUBERNETES_NAMESPACE")
                    .unwrap_or_else(|_| "gatehouse-sessions".into()),
                token_file: PathBuf::from(
                    std::env::var("MOCHIBA_KUBERNETES_TOKEN_FILE").unwrap_or_else(|_| {
                        "/var/run/secrets/kubernetes.io/serviceaccount/token".into()
                    }),
                ),
                ca_file: PathBuf::from(std::env::var("MOCHIBA_KUBERNETES_CA_FILE").unwrap_or_else(
                    |_| "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt".into(),
                )),
                default_image: test_image.clone(),
                default_limits: ResourceLimits::default(),
                ephemeral_storage_bytes: 1024 * 1024 * 1024,
                tmpfs_bytes: 64 * 1024 * 1024,
                runtime_class_name: None,
                service_account_name: None,
                dns_policy: orch_kubernetes::PodDnsPolicy::ClusterFirst,
                dns_nameservers: vec![],
                dns_searches: vec![],
                image_pull_secrets: vec![],
                active_deadline_seconds: None,
                termination_grace_seconds: 10,
                startup_timeout: Duration::from_secs(30),
                destroy_timeout: Duration::from_secs(15),
                poll_interval: Duration::from_millis(200),
                is_network_policy_enforcement_enabled: true,
                is_network_policy_cluster_dns_allowed: true,
                is_exec_pty_enabled: true,
                is_port_forward_enabled: true,
                workspace_secret_max_bytes: 786_432,
            };
        let backend = orch_kubernetes::KubernetesBackend::new(cfg).unwrap();
        let verified = backend.verify_network_isolation().await.unwrap();
        eprintln!("kubernetes NetworkPolicy verified={verified}");
        if required {
            assert!(
                verified,
                "kubernetes NetworkPolicy must verify when {ENV_REQUIRED}=1"
            );
        }
    }

    if runtimes.contains("firecracker") {
        let verified = host_fw.is_verified();
        eprintln!("firecracker host packet enforcer verified={verified}");
        if required {
            assert!(
                verified,
                "firecracker host packet enforcer must verify when {ENV_REQUIRED}=1"
            );
        }
    }
}

async fn smoke_container_spawn_and_pty(backend: &dyn ExecutionBackend, image: &str) {
    assert!(backend.capabilities().contains(&RuntimeCapability::Pty));
    let mut spec = LaunchSpec::new("/bin/sh", "/workspace", "/home/agent");
    spec.arguments = vec!["-c".into(), "sleep 30".into()];
    spec.container_image = Some(image.to_owned());
    spec.network = NetworkPolicy::None;
    spec.identity = RuntimeIdentity::Unix {
        uid: 10_001,
        gid: 10_001,
        supplementary_groups: vec![],
    };
    let process = backend.spawn(spec).await.expect("live container spawn");
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: process.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Unix {
                uid: 10_001,
                gid: 10_001,
                supplementary_groups: vec![],
            },
            columns: 80,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo qualify-pty".into(),
            ]),
        })
        .await
        .expect("live container PTY spawn");
    let mut output = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, pty.read()).await {
            Ok(Ok(Some(chunk))) => {
                output.extend_from_slice(&chunk);
                if String::from_utf8_lossy(&output).contains("qualify-pty") {
                    break;
                }
            }
            _ => break,
        }
    }
    let rendered = String::from_utf8_lossy(&output);
    assert!(
        rendered.contains("qualify-pty"),
        "expected qualify-pty output from live PTY, got {rendered:?}"
    );
    let _ = pty.close().await;
    backend
        .destroy(process.id())
        .await
        .expect("destroy smoke container");
}
