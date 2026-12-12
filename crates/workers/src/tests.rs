use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
use mochiba_state::ServerError;
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;
use uuid::Uuid;
use wire_workers::WorkerBackend;

use crate::config::load_registry;

const TEST_CA_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBbzCCARSgAwIBAgIUUyNyGZlaujo6eTpaac2spXUiaVgwCgYIKoZIzj0EAwIw
HDEaMBgGA1UEAwwRZ2F0ZWhvdXNlLXRlc3QtY2EwIBcNMjYxMjEwMDcyODM0WhgP
MjEyNjExMTYwNzI4MzRaMBwxGjAYBgNVBAMMEWdhdGVob3VzZS10ZXN0LWNhMFkw
EwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEkivYWkHc4iTYliRhFy5jd3SDVPK5ZLzz
t6jq43oKJmhH7V0tEFE8nXcxubWMuHbDCAZY3ouAixPD6uyOqG6MSKMyMDAwHQYD
VR0OBBYEFHIxdnGa0ZC9J6Acr3oEhp8ZPuWJMA8GA1UdEwEB/wQFMAMBAf8wCgYI
KoZIzj0EAwIDSQAwRgIhAPMV1H0hJE5oUsH/tC+pbM+Umx+et144IB7pE2dRVNKM
AiEAgjVQd2wuDKAOWjSLWXKdEEL9FXfZkS3swzRHH+wMKjI=
-----END CERTIFICATE-----
";

fn write_fixture_file(dir: &TempDir, name: &str, content: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    path
}

fn k8s_backend_json() -> Value {
    json!({
        "kind": "kubernetes",
        "api": "https://k8s.example",
        "namespace": "mochiba-workers",
        "token_file": "/var/run/secrets/kubernetes.io/serviceaccount/token",
        "ca_file": "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt",
        "image": format!("registry.example/worker@sha256:{}", "a".repeat(64)),
        "cpu_millis": 1000,
        "memory_mib": 2048,
        "service_account": "worker-sa",
        "automount_service_account_token": true
    })
}

fn libvirt_backend_json() -> Value {
    json!({
        "kind": "libvirt",
        "disk_blob": format!("registry.example/worker-disk@sha256:{}", "b".repeat(64)),
        "connection": "qemu:///system",
        "network": "default",
        "directory": "/var/lib/mochiba/libvirt",
        "vcpus": 2,
        "memory_mib": 4096
    })
}

fn firemage_backend_json() -> Value {
    json!({
        "kind": "firemage",
        "api": "https://firemage.example",
        "owner_id": Uuid::from_u128(10),
        "token_file": "/run/secrets/firemage-token",
        "network_id": Uuid::from_u128(11),
        "egress_policy_id": Uuid::from_u128(12),
        "upstream_proxy_id": Uuid::from_u128(13),
        "kernel": "linux-6.12",
        "image": format!("registry.example/firemage-worker@sha256:{}", "c".repeat(64)),
        "vcpus": 2,
        "memory_mib": 4096,
        "disk_mib": 8192
    })
}

#[tokio::test]
async fn load_registry_extracts_runtime_backend_placement_and_description() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let pinned = format!("registry.example/harness@sha256:{}", "d".repeat(64));

    let k8s_worker_toml = write_fixture_file(
        &dir,
        "k8s-worker.toml",
        &format!(
            "[orchestrator]\nbackend = \"kubernetes\"\n\n[kubernetes]\napi_url = \"https://k8s.example\"\nnamespace = \"mochiba-sessions\"\ndefault_image = \"{pinned}\"\n\n[harness.opencode]\nenabled = false\n"
        ),
    );
    let libvirt_worker_toml = write_fixture_file(
        &dir,
        "libvirt-worker.toml",
        "[orchestrator]\nbackend = \"local\"\n",
    );
    let firemage_worker_toml = write_fixture_file(
        &dir,
        "firemage-worker.toml",
        "[orchestrator]\nbackend = \"firemage\"\nplacement = \"virtual_machine\"\n",
    );
    let explicit_placement_toml = write_fixture_file(
        &dir,
        "explicit-placement.toml",
        "[orchestrator]\nbackend = \"local\"\nplacement = \"shared_container\"\n",
    );

    let profile_id = ProfileId::new();
    let catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [
            {
                "id": "k8s-nested",
                "profile_id": profile_id,
                "capacity": 4,
                "lifetime_seconds": 3600,
                "worker_config_file": k8s_worker_toml,
                "backend": k8s_backend_json(),
                "description": "  Ephemeral Kubernetes pod running session pods  "
            },
            {
                "id": "libvirt-vm",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": libvirt_worker_toml,
                "backend": libvirt_backend_json()
            },
            {
                "id": "firemage-vm",
                "profile_id": profile_id,
                "capacity": 3,
                "lifetime_seconds": 1200,
                "worker_config_file": firemage_worker_toml,
                "backend": firemage_backend_json(),
                "description": "Jailed Firemage microVM"
            },
            {
                "id": "k8s-explicit",
                "profile_id": profile_id,
                "capacity": 1,
                "lifetime_seconds": 600,
                "worker_config_file": explicit_placement_toml,
                "backend": k8s_backend_json()
            }
        ]
    });
    let catalog_path = write_fixture_file(&dir, "catalog.json", &catalog.to_string());

    let registry = load_registry(&catalog_path).await.unwrap();
    assert_eq!(registry.templates.len(), 4);

    let k8s = &registry.templates["k8s-nested"].summary;
    assert_eq!(k8s.backend, WorkerBackend::Kubernetes);
    assert_eq!(k8s.runtime_backend, Some(RuntimeBackend::Kubernetes));
    assert_eq!(k8s.placement, Some(RuntimePlacement::KubernetesPod));
    assert_eq!(
        k8s.description.as_deref(),
        Some("Ephemeral Kubernetes pod running session pods")
    );

    let libvirt = &registry.templates["libvirt-vm"].summary;
    assert_eq!(libvirt.backend, WorkerBackend::Libvirt);
    assert_eq!(libvirt.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(libvirt.placement, Some(RuntimePlacement::VirtualMachine));
    assert_eq!(libvirt.description, None);

    let firemage = &registry.templates["firemage-vm"].summary;
    assert_eq!(firemage.backend, WorkerBackend::Firemage);
    assert_eq!(firemage.runtime_backend, Some(RuntimeBackend::Firemage));
    assert_eq!(firemage.placement, Some(RuntimePlacement::VirtualMachine));
    assert_eq!(
        firemage.description.as_deref(),
        Some("Jailed Firemage microVM")
    );

    let explicit = &registry.templates["k8s-explicit"].summary;
    assert_eq!(explicit.backend, WorkerBackend::Kubernetes);
    assert_eq!(explicit.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(explicit.placement, Some(RuntimePlacement::SharedContainer));
}

#[tokio::test]
async fn load_registry_validates_description_bounds_and_firecracker_adapter() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let worker_toml =
        write_fixture_file(&dir, "worker.toml", "[orchestrator]\nbackend = \"local\"\n");
    let profile_id = ProfileId::new();

    // Exactly 160 bytes is accepted.
    let ok_desc = "x".repeat(160);
    let ok_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "desc-max",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": worker_toml,
            "backend": k8s_backend_json(),
            "description": ok_desc
        }]
    });
    let ok_path = write_fixture_file(&dir, "ok.json", &ok_catalog.to_string());
    let reg = load_registry(&ok_path).await.unwrap();
    assert_eq!(reg.templates["desc-max"].summary.description, Some(ok_desc));

    for bad_desc in [
        String::new(),
        "   ".to_owned(),
        "x".repeat(161),
        "line one\nline two".to_owned(),
        "has\ttab".to_owned(),
        "unicode\u{2028}sep".to_owned(),
    ] {
        let catalog = json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [{
                "id": "desc-bad",
                "profile_id": profile_id,
                "capacity": 1,
                "lifetime_seconds": 600,
                "worker_config_file": worker_toml,
                "backend": k8s_backend_json(),
                "description": bad_desc
            }]
        });
        let path = write_fixture_file(&dir, "bad-desc.json", &catalog.to_string());
        assert!(matches!(
            load_registry(&path).await,
            Err(ServerError::Invalid)
        ));
    }

    // Firecracker kind is wired into Adapter and rejects invalid/empty config.
    let fc_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "fc-invalid",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": worker_toml,
            "backend": {"kind": "firecracker"}
        }]
    });
    let fc_path = write_fixture_file(&dir, "fc.json", &fc_catalog.to_string());
    assert!(matches!(
        load_registry(&fc_path).await,
        Err(ServerError::Invalid)
    ));
}

#[tokio::test]
async fn load_registry_maps_bwrap_worker_template_to_runtime_backend_bwrap() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let bwrap_worker_toml = write_fixture_file(
        &dir,
        "bwrap-worker.toml",
        "[orchestrator]\nbackend = \"bwrap\"\nplacement = \"host\"\n[bwrap]\nstate_dir = \"/tmp/bw-w\"\n",
    );
    let profile_id = ProfileId::new();
    let catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "bwrap-host",
            "profile_id": profile_id,
            "capacity": 4,
            "lifetime_seconds": 1800,
            "worker_config_file": bwrap_worker_toml,
            "backend": libvirt_backend_json(),
            "description": "Rootless bubblewrap worker"
        }]
    });
    let catalog_path = write_fixture_file(&dir, "bwrap-catalog.json", &catalog.to_string());
    let registry = load_registry(&catalog_path).await.unwrap();
    let summary = &registry.templates["bwrap-host"].summary;
    assert_eq!(summary.runtime_backend, Some(RuntimeBackend::Bwrap));
    assert_eq!(summary.placement, Some(RuntimePlacement::Host));
}

fn container_backend_json(kind: &str) -> Value {
    json!({
        "kind": kind,
        "image": format!("registry.example/worker@sha256:{}", "e".repeat(64)),
        "state_dir": "/var/lib/gatehouse/containers",
        "cpu_millis": 1500,
        "memory_mib": 2048,
        "pids_limit": 512,
        "network": "mochiba-workers",
        "egress_placement": "gatehouse"
    })
}

#[tokio::test]
async fn load_registry_supports_docker_and_podman_adapters() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let local_toml =
        write_fixture_file(&dir, "local.toml", "[orchestrator]\nbackend = \"local\"\n");
    let explicit_placement_toml = write_fixture_file(
        &dir,
        "host-placement.toml",
        "[orchestrator]\nbackend = \"local\"\nplacement = \"host\"\n",
    );
    let profile_id = ProfileId::new();

    let catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [
            {
                "id": "docker-local",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 3600,
                "worker_config_file": local_toml,
                "backend": container_backend_json("docker"),
                "description": "Single-host Docker container orchestrator"
            },
            {
                "id": "podman-local",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 3600,
                "worker_config_file": local_toml,
                "backend": container_backend_json("podman")
            },
            {
                "id": "podman-explicit",
                "profile_id": profile_id,
                "capacity": 1,
                "lifetime_seconds": 600,
                "worker_config_file": explicit_placement_toml,
                "backend": container_backend_json("podman")
            }
        ]
    });
    let catalog_path = write_fixture_file(&dir, "container-catalog.json", &catalog.to_string());
    let registry = load_registry(&catalog_path).await.unwrap();
    assert_eq!(registry.templates.len(), 3);

    let docker = &registry.templates["docker-local"].summary;
    assert_eq!(docker.backend, WorkerBackend::Docker);
    assert_eq!(docker.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(docker.placement, Some(RuntimePlacement::SharedContainer));
    assert_eq!(
        docker.description.as_deref(),
        Some("Single-host Docker container orchestrator")
    );

    let podman = &registry.templates["podman-local"].summary;
    assert_eq!(podman.backend, WorkerBackend::Podman);
    assert_eq!(podman.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(podman.placement, Some(RuntimePlacement::SharedContainer));

    let podman_explicit = &registry.templates["podman-explicit"].summary;
    assert_eq!(podman_explicit.backend, WorkerBackend::Podman);
    assert_eq!(podman_explicit.placement, Some(RuntimePlacement::Host));
}

#[tokio::test]
async fn load_registry_rejects_invalid_container_templates_and_tier1_egress() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let local_toml =
        write_fixture_file(&dir, "local.toml", "[orchestrator]\nbackend = \"local\"\n");
    let tier1_toml = write_fixture_file(
        &dir,
        "tier1.toml",
        "[orchestrator]\nbackend = \"local\"\n\n[network]\negress_credential_injection = true\n",
    );
    let profile_id = ProfileId::new();

    // Tier 1 credential injection is rejected on container templates.
    let tier1_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "docker-tier1",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": tier1_toml,
            "backend": container_backend_json("docker")
        }]
    });
    let tier1_path = write_fixture_file(&dir, "tier1-catalog.json", &tier1_catalog.to_string());
    assert!(matches!(
        load_registry(&tier1_path).await,
        Err(ServerError::Invalid)
    ));

    // Invalid ContainerDeployConfig (e.g. orchestrator egress_placement) is rejected.
    let mut bad_backend = container_backend_json("podman");
    bad_backend["egress_placement"] = json!("orchestrator");
    let invalid_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "podman-bad",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": local_toml,
            "backend": bad_backend
        }]
    });
    let invalid_path =
        write_fixture_file(&dir, "invalid-container.json", &invalid_catalog.to_string());
    assert!(matches!(
        load_registry(&invalid_path).await,
        Err(ServerError::Invalid)
    ));
}

fn ssh_backend_fixture(dir: &TempDir) -> (std::path::PathBuf, std::path::PathBuf, Value) {
    use std::os::unix::fs::PermissionsExt;

    let key_file = write_fixture_file(dir, "ssh_key", "dummy-key\n");
    fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).unwrap();
    let known_hosts = write_fixture_file(
        dir,
        "known_hosts",
        "worker.example ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey\n",
    );
    fs::set_permissions(&known_hosts, fs::Permissions::from_mode(0o644)).unwrap();
    let backend = json!({
        "kind": "ssh",
        "host": "worker-1.example.com",
        "port": 2222,
        "username": "mochiba",
        "identity_file": key_file,
        "known_hosts_file": known_hosts,
        "remote_base_dir": "/var/lib/mochiba-ssh",
        "remote_gatehouse_bin": "/usr/local/bin/gatehouse",
        "use_systemd_run": true
    });
    (key_file, known_hosts, backend)
}

#[tokio::test]
async fn load_registry_validates_ssh_adapter_and_default_host_placement() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let (_key_file, _known_hosts, ssh_backend) = ssh_backend_fixture(&dir);
    let local_toml = write_fixture_file(
        &dir,
        "ssh-local.toml",
        "[orchestrator]\nbackend = \"local\"\n",
    );
    let override_toml = write_fixture_file(
        &dir,
        "ssh-override.toml",
        "[orchestrator]\nbackend = \"local\"\nplacement = \"shared_container\"\n",
    );
    let profile_id = ProfileId::new();

    let catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [
            {
                "id": "ssh-default-host",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 3600,
                "worker_config_file": local_toml,
                "backend": ssh_backend,
                "description": "Ephemeral SSH host orchestrator"
            },
            {
                "id": "ssh-explicit-placement",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": override_toml,
                "backend": ssh_backend
            }
        ]
    });
    let catalog_path = write_fixture_file(&dir, "ssh-catalog.json", &catalog.to_string());
    let reg = load_registry(&catalog_path).await.unwrap();
    assert_eq!(reg.templates.len(), 2);

    let default_host = &reg.templates["ssh-default-host"].summary;
    assert_eq!(default_host.backend, WorkerBackend::Ssh);
    assert_eq!(default_host.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(default_host.placement, Some(RuntimePlacement::Host));
    assert_eq!(
        default_host.description.as_deref(),
        Some("Ephemeral SSH host orchestrator")
    );

    let explicit = &reg.templates["ssh-explicit-placement"].summary;
    assert_eq!(explicit.backend, WorkerBackend::Ssh);
    assert_eq!(explicit.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(explicit.placement, Some(RuntimePlacement::SharedContainer));
}

#[tokio::test]
async fn load_registry_rejects_ssh_tier1_injection_and_invalid_ssh_config() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let (key_file, known_hosts, ssh_backend) = ssh_backend_fixture(&dir);
    let local_toml = write_fixture_file(
        &dir,
        "ssh-local.toml",
        "[orchestrator]\nbackend = \"local\"\n",
    );
    let tier1_toml = write_fixture_file(
        &dir,
        "ssh-tier1.toml",
        "[orchestrator]\nbackend = \"local\"\n\n[network]\negress_credential_injection = true\n",
    );
    let profile_id = ProfileId::new();

    let tier1_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "ssh-tier1",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": tier1_toml,
            "backend": ssh_backend
        }]
    });
    let tier1_path = write_fixture_file(&dir, "ssh-tier1.json", &tier1_catalog.to_string());
    assert!(matches!(
        load_registry(&tier1_path).await,
        Err(ServerError::Invalid)
    ));

    let bad_ssh_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "ssh-bad",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": local_toml,
            "backend": {
                "kind": "ssh",
                "host": "worker-1.example.com",
                "username": "mochiba",
                "identity_file": key_file,
                "known_hosts_file": known_hosts,
                "remote_base_dir": "/tmp",
                "remote_gatehouse_bin": "/usr/local/bin/gatehouse"
            }
        }]
    });
    let bad_ssh_path = write_fixture_file(&dir, "ssh-bad.json", &bad_ssh_catalog.to_string());
    assert!(matches!(
        load_registry(&bad_ssh_path).await,
        Err(ServerError::Invalid)
    ));
}

#[tokio::test]
async fn load_registry_handles_external_adapter_display_provider_and_placement() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let implicit_toml = write_fixture_file(
        &dir,
        "implicit.toml",
        "[orchestrator]\nbackend = \"local\"\n",
    );
    let explicit_toml = write_fixture_file(
        &dir,
        "explicit.toml",
        "[orchestrator]\nbackend = \"local\"\nplacement = \"virtual_machine\"\n",
    );
    let profile_id = ProfileId::new();

    let catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [
            {
                "id": "ext-implicit",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": implicit_toml,
                "description": "External bridge without explicit placement",
                "backend": {
                    "kind": "external",
                    "endpoint": "https://bridge.example/proxmox",
                    "ca_file": "/etc/gatehouse/bridge-ca.pem",
                    "token_file": "/run/secrets/bridge-token",
                    "display_provider": "  proxmox  ",
                    "provider_config": {"node": "pve1", "vmid_pool": 4000}
                }
            },
            {
                "id": "ext-explicit",
                "profile_id": profile_id,
                "capacity": 4,
                "lifetime_seconds": 3600,
                "worker_config_file": explicit_toml,
                "backend": {
                    "kind": "external",
                    "endpoint": "https://bridge.example/gcp",
                    "ca_file": "/etc/gatehouse/bridge-ca.pem",
                    "token_file": "/run/secrets/bridge-token",
                    "client_cert_file": "/etc/gatehouse/client.pem",
                    "client_key_file": "/etc/gatehouse/client.key",
                    "timeout_secs": 90
                }
            }
        ]
    });
    let catalog_path = write_fixture_file(&dir, "ext-ok.json", &catalog.to_string());
    let reg = load_registry(&catalog_path).await.unwrap();

    let implicit = &reg.templates["ext-implicit"].summary;
    assert_eq!(implicit.backend, WorkerBackend::External);
    assert_eq!(implicit.display_provider.as_deref(), Some("proxmox"));
    assert_eq!(implicit.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(implicit.placement, None);
    assert_eq!(
        implicit.description.as_deref(),
        Some("External bridge without explicit placement")
    );

    let explicit = &reg.templates["ext-explicit"].summary;
    assert_eq!(explicit.backend, WorkerBackend::External);
    assert_eq!(explicit.display_provider, None);
    assert_eq!(explicit.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(explicit.placement, Some(RuntimePlacement::VirtualMachine));

    // Invalid external config (plain HTTP) is rejected.
    let bad_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "ext-bad",
            "profile_id": profile_id,
            "capacity": 1,
            "lifetime_seconds": 600,
            "worker_config_file": implicit_toml,
            "backend": {
                "kind": "external",
                "endpoint": "http://bridge.example",
                "ca_file": "/etc/gatehouse/bridge-ca.pem",
                "token_file": "/run/secrets/bridge-token"
            }
        }]
    });
    let bad_path = write_fixture_file(&dir, "ext-bad.json", &bad_catalog.to_string());
    assert!(matches!(
        load_registry(&bad_path).await,
        Err(ServerError::Invalid)
    ));
}

fn aws_ec2_backend_json() -> Value {
    json!({
        "kind": "aws_ec2",
        "region": "us-east-1",
        "owner_id": "gatehouse-prod",
        "credentials_file": "/run/secrets/aws-ec2-creds.json",
        "ami_id": "ami-0123456789abcdef0",
        "instance_type": "t3.small",
        "allowed_instance_types": ["t3.small", "c7g.medium"],
        "subnet_id": "subnet-0123456789abcdef0",
        "security_group_ids": ["sg-0123456789abcdef0"],
        "root_volume_gib": 24,
        "max_hourly_guard": 10,
        "max_lifetime_seconds": 3600
    })
}

#[tokio::test]
async fn load_registry_validates_aws_ec2_adapter_lifetime_allowlist_and_zero_secret() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let pinned = format!("registry.example/harness@sha256:{}", "d".repeat(64));
    let docker_toml = write_fixture_file(
        &dir,
        "docker-worker.toml",
        &format!(
            "[orchestrator]\nbackend = \"docker\"\n[docker]\nnetwork = \"bridge\"\ndefault_image = \"{pinned}\"\n"
        ),
    );
    let secret_inject_toml = write_fixture_file(
        &dir,
        "secret-worker.toml",
        &format!(
            "[orchestrator]\nbackend = \"docker\"\n[docker]\nnetwork = \"bridge\"\ndefault_image = \"{pinned}\"\n[network]\nenabled = true\nbind_address = \"172.17.0.1\"\negress_credential_injection = true\n"
        ),
    );
    let profile_id = ProfileId::new();

    let ok_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "aws-docker",
            "profile_id": profile_id,
            "capacity": 4,
            "lifetime_seconds": 3600,
            "worker_config_file": docker_toml,
            "description": "AWS EC2 Docker worker",
            "backend": aws_ec2_backend_json()
        }]
    });
    let ok_path = write_fixture_file(&dir, "aws-ok.json", &ok_catalog.to_string());
    let reg = load_registry(&ok_path).await.unwrap();
    let summary = &reg.templates["aws-docker"].summary;
    assert_eq!(summary.backend, WorkerBackend::AwsEc2);
    assert_eq!(summary.runtime_backend, Some(RuntimeBackend::Docker));
    assert_eq!(summary.placement, Some(RuntimePlacement::VirtualMachine));

    // lifetime_seconds exceeding backend max_lifetime_seconds is rejected.
    let over_ttl_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "aws-over-ttl",
            "profile_id": profile_id,
            "capacity": 2,
            "lifetime_seconds": 7200,
            "worker_config_file": docker_toml,
            "backend": aws_ec2_backend_json()
        }]
    });
    let over_ttl_path =
        write_fixture_file(&dir, "aws-over-ttl.json", &over_ttl_catalog.to_string());
    assert!(matches!(
        load_registry(&over_ttl_path).await,
        Err(ServerError::Invalid)
    ));

    // instance_type outside allowed_instance_types is rejected.
    let mut bad_type = aws_ec2_backend_json();
    bad_type["instance_type"] = json!("p4d.24xlarge");
    let bad_type_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "aws-bad-type",
            "profile_id": profile_id,
            "capacity": 2,
            "lifetime_seconds": 1800,
            "worker_config_file": docker_toml,
            "backend": bad_type
        }]
    });
    let bad_type_path =
        write_fixture_file(&dir, "aws-bad-type.json", &bad_type_catalog.to_string());
    assert!(matches!(
        load_registry(&bad_type_path).await,
        Err(ServerError::Invalid)
    ));

    // Tier 1 egress_credential_injection is rejected for aws_ec2 JIT templates.
    let secret_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [{
            "id": "aws-secret",
            "profile_id": profile_id,
            "capacity": 2,
            "lifetime_seconds": 1800,
            "worker_config_file": secret_inject_toml,
            "backend": aws_ec2_backend_json()
        }]
    });
    let secret_path = write_fixture_file(&dir, "aws-secret.json", &secret_catalog.to_string());
    assert!(matches!(
        load_registry(&secret_path).await,
        Err(ServerError::Invalid)
    ));
}

#[tokio::test]
async fn load_registry_validates_boat_adapter_and_ttl_guard() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let worker_toml =
        write_fixture_file(&dir, "worker.toml", "[orchestrator]\nbackend = \"local\"\n");
    let profile_id = ProfileId::new();

    // Omitted ttl_seconds inherits lifetime_seconds; explicit ttl_seconds <= lifetime_seconds passes.
    let ok_catalog = json!({
        "endpoint": "https://gateway.example",
        "server_ca_file": ca_file,
        "templates": [
            {
                "id": "boat-default-ttl",
                "profile_id": profile_id,
                "capacity": 4,
                "lifetime_seconds": 1800,
                "worker_config_file": worker_toml,
                "backend": {
                    "kind": "boat",
                    "token_file": "/run/secrets/boat-token",
                    "org": "acme"
                },
                "description": "Cloud boat.dev microVM"
            },
            {
                "id": "boat-explicit-ttl",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": worker_toml,
                "backend": {
                    "kind": "boat",
                    "token_file": "/run/secrets/boat-token",
                    "ttl_seconds": 900
                }
            }
        ]
    });
    let ok_path = write_fixture_file(&dir, "boat-ok.json", &ok_catalog.to_string());
    let reg = load_registry(&ok_path).await.unwrap();
    let boat = &reg.templates["boat-default-ttl"].summary;
    assert_eq!(boat.backend, WorkerBackend::Boat);
    assert_eq!(boat.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(boat.placement, Some(RuntimePlacement::VirtualMachine));
    assert_eq!(boat.description.as_deref(), Some("Cloud boat.dev microVM"));
    assert_eq!(
        reg.templates["boat-explicit-ttl"].summary.backend,
        WorkerBackend::Boat
    );

    // Explicit ttl_seconds > lifetime_seconds and invalid http:// API are rejected.
    for (name, backend) in [
        (
            "boat-over.json",
            json!({
                "kind": "boat",
                "token_file": "/run/secrets/boat-token",
                "ttl_seconds": 1801
            }),
        ),
        (
            "boat-bad.json",
            json!({
                "kind": "boat",
                "api": "http://boat.dev/api/v1",
                "token_file": "/run/secrets/boat-token"
            }),
        ),
    ] {
        let catalog = json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [{
                "id": "boat-invalid",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": worker_toml,
                "backend": backend
            }]
        });
        let path = write_fixture_file(&dir, name, &catalog.to_string());
        assert!(matches!(
            load_registry(&path).await,
            Err(ServerError::Invalid)
        ));
    }
}

#[tokio::test]
async fn load_registry_rejects_tier1_egress_on_boat_template() {
    let dir = TempDir::new().unwrap();
    let ca_file = write_fixture_file(&dir, "ca.pem", TEST_CA_PEM);
    let profile_id = ProfileId::new();

    for (name, toml) in [
        (
            "tier1-inj.toml",
            "[orchestrator]\nbackend = \"local\"\n\n[network]\negress_credential_injection = true\n",
        ),
        (
            "tier1-tls.toml",
            "[orchestrator]\nbackend = \"local\"\n\n[network]\nis_tls_interception_enabled = true\n",
        ),
    ] {
        let bad_toml = write_fixture_file(&dir, name, toml);
        let tier1_cat = json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [{
                "id": "boat-tier1",
                "profile_id": profile_id,
                "capacity": 2,
                "lifetime_seconds": 1800,
                "worker_config_file": bad_toml,
                "backend": {
                    "kind": "boat",
                    "token_file": "/run/secrets/boat-token"
                }
            }]
        });
        let cat_path = write_fixture_file(&dir, &format!("{name}.json"), &tier1_cat.to_string());
        assert!(matches!(
            load_registry(&cat_path).await,
            Err(ServerError::Invalid)
        ));
    }
}
