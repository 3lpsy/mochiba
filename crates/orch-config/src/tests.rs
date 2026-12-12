use std::fs;
use std::path::Path;

use crate::{BackendSelection, ConfigArgs, DockerNetwork, MapEnvironment, OrchestratorConfig};

#[test]
fn defaults_are_safe_and_absolute() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs::default(),
        &MapEnvironment::default(),
        Path::new("/work"),
    )
    .unwrap();
    assert_eq!(config.backend, BackendSelection::Local);
    assert_eq!(config.allowed_workspace_roots, vec![Path::new("/work")]);
    assert!(!config.local.is_root_allowed);
    assert_eq!(config.harnesses.codex.executable, "codex");
}

#[test]
fn precedence_is_cli_over_env_over_toml_over_defaults() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("orch.toml");
    fs::write(
        &path,
        "[orchestrator]\nmax_sessions = 2\nshutdown_grace_ms = 20000\n\n[harness.codex]\nexecutable = 'from-toml'\n",
    )
    .unwrap();
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_MAX_SESSIONS", "3");
    environment.insert("GATEHOUSE_ORCH_CODEX_EXECUTABLE", "from-env");
    let args = ConfigArgs {
        config: Some(path.clone()),
        max_sessions: Some(4),
        ..ConfigArgs::default()
    };
    let config = OrchestratorConfig::resolve_with(&args, &environment, temporary.path()).unwrap();
    assert_eq!(config.max_sessions, 4);
    assert_eq!(config.shutdown_grace.as_secs(), 20);
    assert_eq!(config.harnesses.codex.executable, "from-env");
    assert_eq!(config.config_path, Some(path));
}

#[test]
fn cli_can_explicitly_override_true_with_false() {
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_LOCAL_ALLOW_ROOT", "true");
    let args = ConfigArgs {
        local_allow_root: Some(false),
        ..ConfigArgs::default()
    };
    let config = OrchestratorConfig::resolve_with(&args, &environment, Path::new("/work")).unwrap();
    assert!(!config.local.is_root_allowed);
}

#[test]
fn empty_environment_values_are_unset() {
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_MAX_SESSIONS", "");
    let config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, Path::new("/work"))
            .unwrap();
    assert_eq!(config.max_sessions, 8);
}

#[test]
fn unknown_toml_fields_are_rejected() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("orch.toml");
    fs::write(&path, "[orchestrator]\nmax_sesions = 2\n").unwrap();
    let args = ConfigArgs {
        config: Some(path),
        ..ConfigArgs::default()
    };
    assert!(
        OrchestratorConfig::resolve_with(&args, &MapEnvironment::default(), temporary.path())
            .is_err()
    );
}

#[test]
fn empty_paths_cannot_expand_to_the_current_directory() {
    let args = ConfigArgs {
        allowed_workspace_roots: Some(vec![std::path::PathBuf::new()]),
        ..ConfigArgs::default()
    };
    assert!(
        OrchestratorConfig::resolve_with(&args, &MapEnvironment::default(), Path::new("/current"),)
            .is_err()
    );
}

#[test]
fn oversized_toml_is_rejected_before_unbounded_reading() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("orch.toml");
    fs::write(&path, vec![b' '; 1_048_577]).unwrap();
    let args = ConfigArgs {
        config: Some(path),
        ..ConfigArgs::default()
    };
    assert!(
        OrchestratorConfig::resolve_with(&args, &MapEnvironment::default(), temporary.path())
            .is_err()
    );
}

#[test]
fn docker_defaults_require_a_digest_pinned_image() {
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_BACKEND", "docker");
    environment.insert("GATEHOUSE_ORCH_DOCKER_DEFAULT_IMAGE", "agent:latest");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, Path::new("/work"),)
            .is_err()
    );
}

#[test]
fn every_runtime_setting_is_available_from_toml() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("orch.toml");
    fs::write(
        &path,
        format!(
            r#"
[orchestrator]
data_dir = "/var/lib/gatehouse"
session_home_root = "/var/lib/gatehouse/sessions"
backend = "local"
allowed_workspace_roots = ["/work"]
max_sessions = 9
shutdown_grace_ms = 12000

[local]
current_identity = false
allow_root = true
allowed_uids = [1000, 1001]
allowed_gids = [2000, 2001, 2002]

[docker]
executable = "podman"
default_image = "{}"
network = "bridge"
memory_bytes = 1048576
cpu_cores = 3.0
pids = 64
tmpfs_bytes = 2097152
uid = 1100
gid = 1200
allow_root = false

[harness.codex]
enabled = false
executable = "codex-custom"
image = "{}"

[harness.claude]
enabled = true
executable = "claude-custom"
image = "{}"
max_line_bytes = 2097152

[harness.opencode]
enabled = true
executable = "opencode-custom"
image = "{}"
startup_timeout_ms = 20000
request_timeout_ms = 21000
container_port = 5000
max_sse_reconnects = 5
"#,
            image('a'),
            image('b'),
            image('c'),
            image('d'),
        ),
    )
    .unwrap();
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            config: Some(path),
            ..ConfigArgs::default()
        },
        &MapEnvironment::default(),
        temporary.path(),
    )
    .unwrap();
    assert_full_config(&config);
}

#[test]
fn every_runtime_setting_is_available_from_environment() {
    let mut environment = MapEnvironment::default();
    for (name, value) in [
        ("GATEHOUSE_ORCH_DATA_DIR", "/var/lib/gatehouse".to_owned()),
        (
            "GATEHOUSE_ORCH_SESSION_HOME_ROOT",
            "/var/lib/gatehouse/sessions".to_owned(),
        ),
        ("GATEHOUSE_ORCH_BACKEND", "local".to_owned()),
        ("GATEHOUSE_ORCH_MAX_SESSIONS", "9".to_owned()),
        ("GATEHOUSE_ORCH_SHUTDOWN_GRACE_MS", "12000".to_owned()),
        ("GATEHOUSE_ORCH_LOCAL_CURRENT_IDENTITY", "false".to_owned()),
        ("GATEHOUSE_ORCH_LOCAL_ALLOW_ROOT", "true".to_owned()),
        ("GATEHOUSE_ORCH_LOCAL_ALLOWED_UIDS", "1000,1001".to_owned()),
        (
            "GATEHOUSE_ORCH_LOCAL_ALLOWED_GIDS",
            "2000,2001,2002".to_owned(),
        ),
        ("GATEHOUSE_ORCH_DOCKER_EXECUTABLE", "podman".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_DEFAULT_IMAGE", image('a')),
        ("GATEHOUSE_ORCH_DOCKER_NETWORK", "bridge".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_MEMORY_BYTES", "1048576".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_CPU_CORES", "3".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_PIDS", "64".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_TMPFS_BYTES", "2097152".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_UID", "1100".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_GID", "1200".to_owned()),
        ("GATEHOUSE_ORCH_DOCKER_ALLOW_ROOT", "false".to_owned()),
        ("GATEHOUSE_ORCH_CODEX_ENABLED", "false".to_owned()),
        ("GATEHOUSE_ORCH_CODEX_EXECUTABLE", "codex-custom".to_owned()),
        ("GATEHOUSE_ORCH_CODEX_IMAGE", image('b')),
        ("GATEHOUSE_ORCH_CLAUDE_ENABLED", "true".to_owned()),
        (
            "GATEHOUSE_ORCH_CLAUDE_EXECUTABLE",
            "claude-custom".to_owned(),
        ),
        ("GATEHOUSE_ORCH_CLAUDE_IMAGE", image('c')),
        ("GATEHOUSE_ORCH_CLAUDE_MAX_LINE_BYTES", "2097152".to_owned()),
        ("GATEHOUSE_ORCH_OPENCODE_ENABLED", "true".to_owned()),
        (
            "GATEHOUSE_ORCH_OPENCODE_EXECUTABLE",
            "opencode-custom".to_owned(),
        ),
        ("GATEHOUSE_ORCH_OPENCODE_IMAGE", image('d')),
        (
            "GATEHOUSE_ORCH_OPENCODE_STARTUP_TIMEOUT_MS",
            "20000".to_owned(),
        ),
        (
            "GATEHOUSE_ORCH_OPENCODE_REQUEST_TIMEOUT_MS",
            "21000".to_owned(),
        ),
        ("GATEHOUSE_ORCH_OPENCODE_CONTAINER_PORT", "5000".to_owned()),
        ("GATEHOUSE_ORCH_OPENCODE_MAX_SSE_RECONNECTS", "5".to_owned()),
    ] {
        environment.insert(name, value);
    }
    environment.insert(
        "GATEHOUSE_ORCH_ALLOWED_WORKSPACE_ROOTS",
        std::env::join_paths(["/work"]).unwrap(),
    );
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs::default(),
        &environment,
        Path::new("/current"),
    )
    .unwrap();
    assert_full_config(&config);
}

#[test]
fn every_runtime_setting_is_available_from_cli() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            data_dir: Some("/var/lib/gatehouse".into()),
            session_home_root: Some("/var/lib/gatehouse/sessions".into()),
            backend: Some(BackendSelection::Local),
            allowed_workspace_roots: Some(vec!["/work".into()]),
            max_sessions: Some(9),
            shutdown_grace_ms: Some(12_000),
            local_current_identity: Some(false),
            local_allow_root: Some(true),
            local_allowed_uids: Some(vec![1_000, 1_001]),
            local_allowed_gids: Some(vec![2_000, 2_001, 2_002]),
            docker_executable: Some("podman".to_owned()),
            docker_default_image: Some(image('a')),
            docker_network: Some(DockerNetwork::Bridge),
            docker_memory_bytes: Some(1_048_576),
            docker_cpu_cores: Some(3.0),
            docker_pids: Some(64),
            docker_tmpfs_bytes: Some(2_097_152),
            docker_uid: Some(1_100),
            docker_gid: Some(1_200),
            docker_allow_root: Some(false),
            codex_enabled: Some(false),
            codex_executable: Some("codex-custom".to_owned()),
            codex_image: Some(image('b')),
            claude_enabled: Some(true),
            claude_executable: Some("claude-custom".to_owned()),
            claude_image: Some(image('c')),
            claude_max_line_bytes: Some(2_097_152),
            opencode_enabled: Some(true),
            opencode_executable: Some("opencode-custom".to_owned()),
            opencode_image: Some(image('d')),
            opencode_startup_timeout_ms: Some(20_000),
            opencode_request_timeout_ms: Some(21_000),
            opencode_container_port: Some(5_000),
            opencode_max_sse_reconnects: Some(5),
            ..ConfigArgs::default()
        },
        &MapEnvironment::default(),
        Path::new("/current"),
    )
    .unwrap();
    assert_full_config(&config);
}

fn assert_full_config(config: &OrchestratorConfig) {
    assert_eq!(config.data_dir, Path::new("/var/lib/gatehouse"));
    assert_eq!(
        config.session_home_root,
        Path::new("/var/lib/gatehouse/sessions")
    );
    assert_eq!(config.backend, BackendSelection::Local);
    assert_eq!(config.allowed_workspace_roots, vec![Path::new("/work")]);
    assert_eq!(config.max_sessions, 9);
    assert_eq!(config.shutdown_grace.as_secs(), 12);
    assert!(!config.local.is_current_identity_allowed);
    assert!(config.local.is_root_allowed);
    assert_eq!(
        config
            .local
            .allowed_uids
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![1_000, 1_001]
    );
    assert_eq!(
        config
            .local
            .allowed_gids
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![2_000, 2_001, 2_002]
    );
    assert_eq!(config.docker.executable, "podman");
    assert_eq!(config.docker.default_image, Some(image('a')));
    assert_eq!(config.docker.network, DockerNetwork::Bridge);
    assert_eq!(config.docker.memory_bytes, 1_048_576);
    assert!((config.docker.cpu_cores - 3.0).abs() < f64::EPSILON);
    assert_eq!(config.docker.pids, 64);
    assert_eq!(config.docker.tmpfs_bytes, 2_097_152);
    assert_eq!((config.docker.uid, config.docker.gid), (1_100, 1_200));
    assert!(!config.docker.is_root_allowed);
    assert!(!config.harnesses.codex.is_enabled);
    assert_eq!(config.harnesses.codex.executable, "codex-custom");
    assert_eq!(config.harnesses.codex.docker_image, Some(image('b')));
    assert!(config.harnesses.claude.harness.is_enabled);
    assert_eq!(config.harnesses.claude.harness.executable, "claude-custom");
    assert_eq!(
        config.harnesses.claude.harness.docker_image,
        Some(image('c'))
    );
    assert_eq!(config.harnesses.claude.max_line_bytes, 2_097_152);
    assert!(config.harnesses.opencode.harness.is_enabled);
    assert_eq!(
        config.harnesses.opencode.harness.executable,
        "opencode-custom"
    );
    assert_eq!(
        config.harnesses.opencode.harness.docker_image,
        Some(image('d'))
    );
    assert_eq!(
        config.harnesses.opencode.startup_timeout.as_millis(),
        20_000
    );
    assert_eq!(
        config.harnesses.opencode.request_timeout.as_millis(),
        21_000
    );
    assert_eq!(config.harnesses.opencode.container_port, 5_000);
    assert_eq!(config.harnesses.opencode.max_sse_reconnects, 5);
}

fn image(digit: char) -> String {
    format!("agent@sha256:{}", digit.to_string().repeat(64))
}

#[test]
fn podman_configuration_uses_independent_defaults_and_overrides() {
    let temporary = tempfile::tempdir().unwrap();
    let mut environment = crate::MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_BACKEND", "podman");
    environment.insert(
        "GATEHOUSE_ORCH_PODMAN_DEFAULT_IMAGE",
        format!("registry.example.test/agent@sha256:{}", "a".repeat(64)),
    );
    environment.insert("GATEHOUSE_ORCH_PODMAN_NETWORK", "bridge");
    environment.insert("GATEHOUSE_ORCH_PODMAN_PIDS", "123");
    let args = crate::ConfigArgs {
        podman_pids: Some(321),
        ..Default::default()
    };
    let config =
        crate::OrchestratorConfig::resolve_with(&args, &environment, temporary.path()).unwrap();
    assert_eq!(config.backend, crate::BackendSelection::Podman);
    assert_eq!(config.container().executable, "podman");
    assert_eq!(config.container().pids, 321);
    assert_eq!(config.docker.pids, 512);
}

#[test]
fn git_origins_are_explicit_bounded_and_never_accept_embedded_credentials_or_paths() {
    let mut environment = MapEnvironment::default();
    environment.insert(
        "GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS",
        "https://git.example.invalid,https://internal.example.invalid:8443",
    );
    let config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, Path::new("/work"))
            .unwrap();
    assert_eq!(config.workspace_git_origins.len(), 2);
    for origin in [
        "http://git.example.invalid",
        "https://secret@git.example.invalid",
        "https://git.example.invalid/repository.git",
        "https://git.example.invalid?token=x",
    ] {
        environment.insert("GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS", origin);
        assert!(
            OrchestratorConfig::resolve_with(
                &ConfigArgs::default(),
                &environment,
                Path::new("/work")
            )
            .is_err()
        );
    }
}

#[test]
fn ssh_git_origins_trust_files_and_shared_storage_roots_validate() {
    let mut environment = MapEnvironment::default();
    environment.insert(
        "GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS",
        "https://git.example.invalid,ssh://git.example.invalid:2222",
    );
    environment.insert("GATEHOUSE_ORCH_WORKSPACE_GIT_CA_FILE", "certs/ca.pem");
    environment.insert(
        "GATEHOUSE_ORCH_WORKSPACE_GIT_SSH_KNOWN_HOSTS_FILE",
        "ssh/known_hosts",
    );
    environment.insert(
        "GATEHOUSE_ORCH_SHARED_STORAGE_ROOTS",
        "team-nfs=/mnt/team,fast_fs=/mnt/fast",
    );
    let config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, Path::new("/work"))
            .unwrap();
    assert_eq!(config.workspace_git_origins.len(), 2);
    assert_eq!(
        config.workspace_git_ca_file.as_deref(),
        Some(Path::new("/work/certs/ca.pem"))
    );
    assert_eq!(
        config.workspace_git_ssh_known_hosts_file.as_deref(),
        Some(Path::new("/work/ssh/known_hosts"))
    );
    assert_eq!(
        config
            .shared_storage_roots
            .get("team-nfs")
            .map(std::path::PathBuf::as_path),
        Some(Path::new("/mnt/team"))
    );

    for bad in [
        "bad/id=/mnt/team",
        "team-nfs=/mnt/../escape",
        "team-nfs=/mnt/.gatehouse-workspaces",
        "missing-equals",
    ] {
        let mut bad_env = MapEnvironment::default();
        bad_env.insert("GATEHOUSE_ORCH_SHARED_STORAGE_ROOTS", bad);
        assert!(
            OrchestratorConfig::resolve_with(&ConfigArgs::default(), &bad_env, Path::new("/work"))
                .is_err(),
            "{bad}"
        );
    }
}

#[test]
fn kubernetes_config_resolves_from_toml_env_and_cli_with_validation() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("k8s.toml");
    fs::write(
        &path,
        format!(
            r#"
[orchestrator]
backend = "kubernetes"

[harness.opencode]
enabled = false

[kubernetes]
api_url = "https://k8s.example.invalid:6443"
namespace = "gatehouse-sessions"
token_file = "sa/token"
ca_file = "sa/ca.crt"
default_image = "{}"
memory_bytes = 2147483648
cpu_cores = 1.5
ephemeral_storage_bytes = 536870912
tmpfs_bytes = 33554432
uid = 10002
gid = 10003
runtime_class_name = "gvisor"
service_account_name = "gatehouse-harness"
dns_policy = "none"
dns_nameservers = ["10.96.0.10"]
dns_searches = ["gatehouse-sessions.svc.cluster.local"]
image_pull_secrets = ["registry-pull"]
active_deadline_seconds = 3600
termination_grace_seconds = 15
"#,
            image('e')
        ),
    )
    .unwrap();
    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_KUBERNETES_NAMESPACE", "from-env");
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            config: Some(path),
            kubernetes_termination_grace_seconds: Some(20),
            ..ConfigArgs::default()
        },
        &env,
        temporary.path(),
    )
    .unwrap();
    assert_eq!(config.backend, BackendSelection::Kubernetes);
    assert_eq!(
        config.kubernetes.api_url.as_deref(),
        Some("https://k8s.example.invalid:6443")
    );
    assert_eq!(config.kubernetes.namespace, "from-env");
    assert_eq!(
        config.kubernetes.token_file,
        temporary.path().join("sa/token")
    );
    assert_eq!(
        config.kubernetes.ca_file,
        temporary.path().join("sa/ca.crt")
    );
    assert_eq!(config.kubernetes.default_image, Some(image('e')));
    assert_eq!(config.kubernetes.memory_bytes, 2_147_483_648);
    assert!((config.kubernetes.cpu_cores - 1.5).abs() < f64::EPSILON);
    assert_eq!(config.kubernetes.ephemeral_storage_bytes, 536_870_912);
    assert_eq!(config.kubernetes.tmpfs_bytes, 33_554_432);
    assert_eq!(
        (config.kubernetes.uid, config.kubernetes.gid),
        (10_002, 10_003)
    );
    assert_eq!(
        config.kubernetes.runtime_class_name.as_deref(),
        Some("gvisor")
    );
    assert_eq!(
        config.kubernetes.service_account_name.as_deref(),
        Some("gatehouse-harness")
    );
    assert_eq!(
        config.kubernetes.dns_policy,
        crate::KubernetesDnsPolicy::None
    );
    assert_eq!(config.kubernetes.dns_nameservers, vec!["10.96.0.10"]);
    assert_eq!(
        config.kubernetes.dns_searches,
        vec!["gatehouse-sessions.svc.cluster.local"]
    );
    assert_eq!(config.kubernetes.image_pull_secrets, vec!["registry-pull"]);
    assert_eq!(config.kubernetes.active_deadline_seconds, Some(3_600));
    assert_eq!(config.kubernetes.termination_grace_seconds, 20);
}

#[test]
fn kubernetes_config_rejects_invalid_settings() {
    let valid_image = image('f');
    let base = || {
        let mut env = MapEnvironment::default();
        env.insert("GATEHOUSE_ORCH_BACKEND", "kubernetes");
        env.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
        env.insert(
            "GATEHOUSE_ORCH_KUBERNETES_API_URL",
            "https://k8s.example.invalid:6443",
        );
        env.insert("GATEHOUSE_ORCH_KUBERNETES_DEFAULT_IMAGE", &valid_image);
        env
    };
    OrchestratorConfig::resolve_with(&ConfigArgs::default(), &base(), Path::new("/work")).unwrap();

    // OpenCode succeeds on Kubernetes when port forwarding is enabled, and fails closed when disabled.
    let mut with_opencode = base();
    with_opencode.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "true");
    OrchestratorConfig::resolve_with(&ConfigArgs::default(), &with_opencode, Path::new("/work"))
        .unwrap();
    with_opencode.insert("GATEHOUSE_ORCH_KUBERNETES_ENABLE_PORT_FORWARD", "false");
    assert!(
        OrchestratorConfig::resolve_with(
            &ConfigArgs::default(),
            &with_opencode,
            Path::new("/work"),
        )
        .is_err()
    );

    // Missing API URL when Kubernetes backend is selected.
    let mut missing_api = MapEnvironment::default();
    missing_api.insert("GATEHOUSE_ORCH_BACKEND", "kubernetes");
    missing_api.insert("GATEHOUSE_ORCH_KUBERNETES_DEFAULT_IMAGE", &valid_image);
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &missing_api, Path::new("/work"))
            .is_err()
    );

    // Invalid individual settings.
    for (key, value) in [
        (
            "GATEHOUSE_ORCH_KUBERNETES_API_URL",
            "http://k8s.example.invalid:6443",
        ),
        (
            "GATEHOUSE_ORCH_KUBERNETES_API_URL",
            "https://user:pass@k8s.example.invalid:6443",
        ),
        (
            "GATEHOUSE_ORCH_KUBERNETES_API_URL",
            "https://k8s.example.invalid:6443/subpath",
        ),
        ("GATEHOUSE_ORCH_KUBERNETES_NAMESPACE", "Invalid_NS"),
        ("GATEHOUSE_ORCH_KUBERNETES_DEFAULT_IMAGE", "agent:latest"),
        ("GATEHOUSE_ORCH_KUBERNETES_UID", "0"),
        ("GATEHOUSE_ORCH_KUBERNETES_GID", "0"),
        ("GATEHOUSE_ORCH_KUBERNETES_DNS_POLICY", "none"),
        ("GATEHOUSE_ORCH_KUBERNETES_DNS_NAMESERVERS", "not-an-ip"),
        ("GATEHOUSE_ORCH_KUBERNETES_TERMINATION_GRACE_SECONDS", "0"),
        ("GATEHOUSE_ORCH_KUBERNETES_ACTIVE_DEADLINE_SECONDS", "0"),
    ] {
        let mut env = base();
        env.insert(key, value);
        assert!(
            OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env, Path::new("/work"))
                .is_err(),
            "expected rejection for {key}={value}"
        );
    }
}

#[test]
fn libvirt_oci_and_disk_configs_load_from_toml_env_and_cli() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("libvirt.toml");
    let pinned = image('e');
    fs::write(
        &path,
        format!(
            r#"
[orchestrator]
backend = "libvirt"
allowed_workspace_roots = ["/work"]

[harness.opencode]
enabled = false

[libvirt]
connection_uri = "qemu:///session"
state_directory = "/var/lib/gatehouse/libvirt"
network = "gatehouse-net"
nwfilter = "gatehouse-egress"
image_source = "oci_container"
default_image = "{pinned}"
kernel_path = "/boot/vmlinuz-guest"
initrd_path = "/boot/initrd-guest"
vcpus = 4
memory_bytes = 2147483648
disk_bytes = 4294967296
uid = 2000
gid = 2001
supervisor_transport = "virtio_serial"
supervisor_socket_dir = "/run/gatehouse/libvirt"
"#
        ),
    )
    .unwrap();
    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_LIBVIRT_VCPUS", "6");
    let args = ConfigArgs {
        config: Some(path),
        libvirt_network: Some("cli-net".to_owned()),
        ..ConfigArgs::default()
    };
    let config = OrchestratorConfig::resolve_with(&args, &env, temporary.path()).unwrap();
    assert_eq!(config.backend, BackendSelection::Libvirt);
    assert_eq!(config.libvirt.connection_uri, "qemu:///session");
    assert_eq!(config.libvirt.network, "cli-net");
    assert_eq!(config.libvirt.nwfilter.as_deref(), Some("gatehouse-egress"));
    assert_eq!(config.libvirt.vcpus, 6);
    assert_eq!(
        config.libvirt.default_image.as_deref(),
        Some(pinned.as_str())
    );
    assert_eq!(
        config.libvirt.image_source,
        crate::LibvirtImageSource::OciContainer
    );
    assert_eq!(
        config.libvirt.supervisor_transport,
        crate::LibvirtSupervisorTransport::VirtioSerial
    );

    let mut disk_env = MapEnvironment::default();
    disk_env.insert("GATEHOUSE_ORCH_BACKEND", "libvirt");
    disk_env.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    disk_env.insert("GATEHOUSE_ORCH_CODEX_IMAGE", image('c'));
    disk_env.insert("GATEHOUSE_ORCH_LIBVIRT_IMAGE_SOURCE", "vm_disk");
    disk_env.insert(
        "GATEHOUSE_ORCH_LIBVIRT_BASE_DISK_IMAGE",
        "/var/lib/libvirt/images/base.qcow2",
    );
    let disk_config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &disk_env, Path::new("/work"))
            .unwrap();
    assert_eq!(
        disk_config.libvirt.image_source,
        crate::LibvirtImageSource::VmDisk
    );
    assert_eq!(
        disk_config
            .harnesses
            .codex
            .libvirt_image(&disk_config.libvirt),
        None
    );
}

#[test]
fn libvirt_validation_rejects_missing_sources_bad_uris_opencode_vsock_and_root() {
    let mut missing_kernel = MapEnvironment::default();
    missing_kernel.insert("GATEHOUSE_ORCH_BACKEND", "libvirt");
    missing_kernel.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    missing_kernel.insert("GATEHOUSE_ORCH_LIBVIRT_DEFAULT_IMAGE", image('a'));
    assert!(
        OrchestratorConfig::resolve_with(
            &ConfigArgs::default(),
            &missing_kernel,
            Path::new("/work")
        )
        .is_err()
    );

    let mut missing_disk = MapEnvironment::default();
    missing_disk.insert("GATEHOUSE_ORCH_BACKEND", "libvirt");
    missing_disk.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    missing_disk.insert("GATEHOUSE_ORCH_LIBVIRT_IMAGE_SOURCE", "vm_disk");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &missing_disk, Path::new("/work"))
            .is_err()
    );

    let mut opencode_enabled = MapEnvironment::default();
    opencode_enabled.insert("GATEHOUSE_ORCH_BACKEND", "libvirt");
    opencode_enabled.insert("GATEHOUSE_ORCH_LIBVIRT_IMAGE_SOURCE", "vm_disk");
    opencode_enabled.insert(
        "GATEHOUSE_ORCH_LIBVIRT_BASE_DISK_IMAGE",
        "/var/lib/libvirt/images/base.qcow2",
    );
    OrchestratorConfig::resolve_with(
        &ConfigArgs::default(),
        &opencode_enabled,
        Path::new("/work"),
    )
    .unwrap();
    opencode_enabled.insert("GATEHOUSE_ORCH_LIBVIRT_ENABLE_PORT_FORWARD", "false");
    assert!(
        OrchestratorConfig::resolve_with(
            &ConfigArgs::default(),
            &opencode_enabled,
            Path::new("/work")
        )
        .is_err()
    );

    let mut vsock_env = MapEnvironment::default();
    vsock_env.insert("GATEHOUSE_ORCH_BACKEND", "libvirt");
    vsock_env.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    vsock_env.insert("GATEHOUSE_ORCH_LIBVIRT_IMAGE_SOURCE", "vm_disk");
    vsock_env.insert(
        "GATEHOUSE_ORCH_LIBVIRT_BASE_DISK_IMAGE",
        "/var/lib/libvirt/images/base.qcow2",
    );
    vsock_env.insert("GATEHOUSE_ORCH_LIBVIRT_SUPERVISOR_TRANSPORT", "vsock");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &vsock_env, Path::new("/work"))
            .is_err()
    );

    for bad_connection in [
        "http://evil.invalid",
        "qemu+ssh://-oProxyCommand=id/system",
        "qemu+ssh://host/system?command=/bin/sh",
        "qemu+tls://",
    ] {
        let mut bad_uri = MapEnvironment::default();
        bad_uri.insert("GATEHOUSE_ORCH_LIBVIRT_CONNECTION", bad_connection);
        assert!(
            OrchestratorConfig::resolve_with(&ConfigArgs::default(), &bad_uri, Path::new("/work"))
                .is_err(),
            "{bad_connection}"
        );
    }

    let mut root_uid = MapEnvironment::default();
    root_uid.insert("GATEHOUSE_ORCH_LIBVIRT_UID", "0");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &root_uid, Path::new("/work"))
            .is_err()
    );

    let mut unpinned = MapEnvironment::default();
    unpinned.insert("GATEHOUSE_ORCH_LIBVIRT_DEFAULT_IMAGE", "ubuntu:latest");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &unpinned, Path::new("/work"))
            .is_err()
    );
}

#[test]
fn firecracker_oci_and_byo_configurations_resolve_and_validate() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("firecracker.toml");
    let digest = "b".repeat(64);
    std::fs::write(
        &config_file,
        format!(
            r#"
[orchestrator]
backend = "firecracker"

[harness.opencode]
enabled = false

[firecracker]
firecracker_bin = "/usr/bin/firecracker"
jailer_bin = "/usr/bin/jailer"
jailer_uid = 10001
jailer_gid = 10001
boot_mode = "byo_drive"
kernel_image_path = "/var/lib/mochiba/vmlinux"
kernel_image_sha256 = "{digest}"
rootfs_image_path = "/var/lib/mochiba/rootfs.ext4"
rootfs_image_sha256 = "{digest}"
vcpu_count = 4
memory_mib = 2048
rootfs_size_mib = 4096
scratch_size_mib = 256
vsock_cid_min = 100
vsock_cid_max = 200
vsock_supervisor_port = 5200
network_enabled = true
tap_prefix = "ghfc"
"#
        ),
    )
    .unwrap();

    let args = ConfigArgs {
        config: Some(config_file),
        ..Default::default()
    };
    let resolved =
        OrchestratorConfig::resolve_with(&args, &MapEnvironment::default(), dir.path()).unwrap();
    assert_eq!(resolved.backend, BackendSelection::Firecracker);
    assert_eq!(resolved.firecracker.vcpu_count, 4);
    assert_eq!(resolved.firecracker.memory_mib, 2048);
    assert_eq!(resolved.firecracker.scratch_size_mib, Some(256));
    assert!(resolved.firecracker.network.is_some());
    assert!(matches!(
        resolved.firecracker.boot_source,
        crate::FirecrackerBootSource::ByoDrive { .. }
    ));

    // OCI mode via env vars requires pinned image, kernel path, and opencode disabled.
    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_BACKEND", "firecracker");
    env.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    env.insert("GATEHOUSE_ORCH_FIRECRACKER_BOOT_MODE", "oci_image");
    env.insert(
        "GATEHOUSE_ORCH_FIRECRACKER_KERNEL_IMAGE_PATH",
        "/var/lib/mochiba/vmlinux",
    );
    env.insert("GATEHOUSE_ORCH_FIRECRACKER_DEFAULT_IMAGE", image('c'));
    let oci = OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env, dir.path()).unwrap();
    assert!(matches!(
        oci.firecracker.boot_source,
        crate::FirecrackerBootSource::OciImage { .. }
    ));

    // OpenCode succeeds on Firecracker with port forwarding enabled and fails when disabled.
    let mut with_opencode = env.clone();
    with_opencode.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "true");
    OrchestratorConfig::resolve_with(&ConfigArgs::default(), &with_opencode, dir.path()).unwrap();
    with_opencode.insert("GATEHOUSE_ORCH_FIRECRACKER_ENABLE_PORT_FORWARD", "false");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &with_opencode, dir.path())
            .is_err()
    );

    // Jailer requires absolute firecracker_bin and non-root jailer_uid unless allow_root is true.
    let mut bad_jailer = env.clone();
    bad_jailer.insert("GATEHOUSE_ORCH_FIRECRACKER_JAILER_BIN", "/usr/bin/jailer");
    bad_jailer.insert("GATEHOUSE_ORCH_FIRECRACKER_JAILER_UID", "10001");
    bad_jailer.insert("GATEHOUSE_ORCH_FIRECRACKER_JAILER_GID", "10001");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &bad_jailer, dir.path()).is_err()
    );
    bad_jailer.insert("GATEHOUSE_ORCH_FIRECRACKER_BIN", "/usr/bin/firecracker");
    bad_jailer.insert("GATEHOUSE_ORCH_FIRECRACKER_JAILER_UID", "0");
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &bad_jailer, dir.path()).is_err()
    );

    // Invalid CID range (< 3) fails validation.
    env.insert("GATEHOUSE_ORCH_FIRECRACKER_VSOCK_CID_MIN", "2");
    assert!(OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env, dir.path()).is_err());

    // Missing kernel path when backend=firecracker fails validation.
    let mut no_kernel = MapEnvironment::default();
    no_kernel.insert("GATEHOUSE_ORCH_BACKEND", "firecracker");
    no_kernel.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    no_kernel.insert("GATEHOUSE_ORCH_FIRECRACKER_DEFAULT_IMAGE", image('d'));
    assert!(
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &no_kernel, dir.path()).is_err()
    );
}

#[test]
fn example_config_with_relative_data_dir_resolves_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let example = dir.path().join("orchestrator.example.toml");
    // Inline example matching config/orchestrator.example.toml so tests stay self-contained inside crates/.
    let sample_toml = r#"
[orchestrator]
data_dir = "../data/orchestrator"
session_home_root = "../data/orchestrator/sessions"
backend = "local"
allowed_workspace_roots = [".."]
max_sessions = 8
shutdown_grace_ms = 10000

[local]
current_identity = true
allow_root = false
allowed_uids = []
allowed_gids = []

[network]
enabled = false
tls_interception = false
service_tunnels = false
reserved_loopback_ports = []
bind_address = "127.0.0.1"
dns_servers = []
prompt_timeout_seconds = 60
upstream_ca_files = []

[docker]
executable = "docker"
network = "none"
memory_bytes = 4294967296
cpu_cores = 2.0
pids = 512
tmpfs_bytes = 67108864
uid = 10001
gid = 10001
allow_root = false

[harness.codex]
enabled = true
executable = "codex"

[harness.claude]
enabled = true
executable = "claude"
max_line_bytes = 1048576

[harness.opencode]
enabled = true
executable = "opencode"
startup_timeout_ms = 15000
request_timeout_ms = 15000
container_port = 4096
max_sse_reconnects = 3

[harness.antigravity]
enabled = false
executable = "agy"
"#;
    fs::write(&example, sample_toml).unwrap();
    let args = ConfigArgs {
        config: Some(example),
        ..Default::default()
    };
    let resolved =
        OrchestratorConfig::resolve_with(&args, &MapEnvironment::default(), Path::new("/tmp"))
            .unwrap();
    assert_eq!(resolved.backend, BackendSelection::Local);
    assert!(resolved.firecracker.state_dir.is_absolute());
    assert!(
        !resolved
            .firecracker
            .state_dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    );
    assert!(resolved.bwrap.state_dir.is_absolute());
    assert!(
        !resolved
            .bwrap
            .state_dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    );
}

#[test]
fn parse_template_resolves_backend_and_placement_without_host_env() {
    let digest = "a".repeat(64);
    let pinned = format!("registry.example.invalid/agent@sha256:{digest}");

    let local = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "local"
placement = "virtual_machine"
"#,
    )
    .unwrap();
    assert_eq!(local.backend, BackendSelection::Local);
    assert_eq!(
        local.placement,
        Some(crate::PlacementSelection::VirtualMachine)
    );

    let kubernetes = OrchestratorConfig::parse_template(&format!(
        r#"
[orchestrator]
backend = "kubernetes"
placement = "kubernetes_pod"

[harness.opencode]
enabled = false

[kubernetes]
api_url = "https://k8s.example.invalid:6443"
default_image = "{pinned}"
"#
    ))
    .unwrap();
    assert_eq!(kubernetes.backend, BackendSelection::Kubernetes);
    assert_eq!(
        kubernetes.placement,
        Some(crate::PlacementSelection::KubernetesPod)
    );

    let libvirt = OrchestratorConfig::parse_template(&format!(
        r#"
[orchestrator]
backend = "libvirt"
placement = "host"

[harness.opencode]
enabled = false

[libvirt]
image_source = "oci_container"
default_image = "{pinned}"
kernel_path = "/boot/vmlinuz-guest"
initrd_path = "/boot/initrd-guest"
"#
    ))
    .unwrap();
    assert_eq!(libvirt.backend, BackendSelection::Libvirt);
    assert_eq!(libvirt.placement, Some(crate::PlacementSelection::Host));

    let firecracker = OrchestratorConfig::parse_template(&format!(
        r#"
[orchestrator]
backend = "firecracker"

[harness.opencode]
enabled = false

[firecracker]
boot_mode = "oci_image"
kernel_image_path = "/var/lib/mochiba/vmlinux"
default_image = "{pinned}"
"#
    ))
    .unwrap();
    assert_eq!(firecracker.backend, BackendSelection::Firecracker);
    assert_eq!(firecracker.placement, None);

    assert!(OrchestratorConfig::validate_template("[orchestrator]\nbackend = \"local\"\n").is_ok());
    assert!(OrchestratorConfig::parse_template("[orchestrator]\nunknown = true\n").is_err());
}

#[test]
fn network_config_validates_bind_address_backend_and_advertised_capabilities() {
    use gatehouse_wire::RuntimeCapability;

    // Local with network enabled + TLS interception advertises HttpPolicy, DnsPolicy, TlsInterception only.
    let local = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "local"

[network]
enabled = true
tls_interception = true
bind_address = "127.0.0.1"
prompt_timeout_seconds = 45
"#,
    )
    .unwrap();
    let caps = local.network_capabilities();
    assert!(caps.contains(&RuntimeCapability::HttpPolicy));
    assert!(caps.contains(&RuntimeCapability::DnsPolicy));
    assert!(caps.contains(&RuntimeCapability::TlsInterception));
    assert!(!caps.contains(&RuntimeCapability::NetworkIsolation));
    assert!(!caps.contains(&RuntimeCapability::ServiceTunnels));

    // Unspecified bind address (0.0.0.0, ::) rejected unconditionally.
    for bind in ["0.0.0.0", "::", "224.0.0.1"] {
        let bad = format!(
            "[orchestrator]\nbackend = \"local\"\n[network]\nenabled = true\nbind_address = \"{bind}\"\n"
        );
        assert!(OrchestratorConfig::parse_template(&bad).is_err(), "{bind}");
    }

    // Docker requires bridge networking AND a non-loopback bind address.
    let pinned = image('b');
    let docker_none = format!(
        r#"
[orchestrator]
backend = "docker"
[docker]
network = "none"
default_image = "{pinned}"
[harness.opencode]
enabled = false
[network]
enabled = true
bind_address = "172.17.0.1"
"#
    );
    assert!(OrchestratorConfig::parse_template(&docker_none).is_err());

    let docker_loopback = format!(
        r#"
[orchestrator]
backend = "docker"
[docker]
network = "bridge"
default_image = "{pinned}"
[network]
enabled = true
bind_address = "127.0.0.1"
"#
    );
    assert!(OrchestratorConfig::parse_template(&docker_loopback).is_err());

    let docker_ok = format!(
        r#"
[orchestrator]
backend = "docker"
[docker]
network = "bridge"
default_image = "{pinned}"
[network]
enabled = true
bind_address = "172.17.0.1"
"#
    );
    let parsed_docker = OrchestratorConfig::parse_template(&docker_ok).unwrap();
    let docker_caps = parsed_docker.network_capabilities();
    assert!(docker_caps.contains(&RuntimeCapability::HttpPolicy));
    assert!(docker_caps.contains(&RuntimeCapability::DnsPolicy));
    assert!(!docker_caps.contains(&RuntimeCapability::TlsInterception));

    // Non-local backends accept network.enabled = true with non-loopback bind, and reject loopback.
    let k8s_ok = format!(
        r#"
[orchestrator]
backend = "kubernetes"
[kubernetes]
api_url = "https://k8s.example.invalid:6443"
default_image = "{pinned}"
[harness.opencode]
enabled = false
[network]
enabled = true
bind_address = "10.0.0.10"
"#
    );
    assert!(OrchestratorConfig::parse_template(&k8s_ok).is_ok());
    let k8s_loopback = k8s_ok.replace("10.0.0.10", "127.0.0.1");
    assert!(OrchestratorConfig::parse_template(&k8s_loopback).is_err());
}

#[test]
fn service_tunnels_config_advertises_on_local_only_and_fails_closed_elsewhere() {
    use gatehouse_wire::RuntimeCapability;

    // CLI flag enables ServiceTunnels on local even when network.enabled = false.
    let cli_local = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Local),
            network_service_tunnels: Some(true),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    assert!(cli_local.network.is_service_tunnels_enabled);
    assert!(!cli_local.network.is_enabled);
    let cli_caps = cli_local.network_capabilities();
    assert!(cli_caps.contains(&RuntimeCapability::ServiceTunnels));
    assert!(!cli_caps.contains(&RuntimeCapability::HttpPolicy));

    // Env variable enables ServiceTunnels alongside policy proxy on local.
    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_NETWORK_ENABLED", "true");
    env.insert("GATEHOUSE_ORCH_NETWORK_SERVICE_TUNNELS", "true");
    let env_local =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env, Path::new("/tmp")).unwrap();
    let env_caps = env_local.network_capabilities();
    assert!(env_caps.contains(&RuntimeCapability::ServiceTunnels));
    assert!(env_caps.contains(&RuntimeCapability::HttpPolicy));
    assert!(env_caps.contains(&RuntimeCapability::DnsPolicy));

    // TOML template enables ServiceTunnels on local.
    let toml_local = OrchestratorConfig::parse_template(
        "[orchestrator]\nbackend = \"local\"\n[network]\nservice_tunnels = true\n",
    )
    .unwrap();
    assert!(
        toml_local
            .network_capabilities()
            .contains(&RuntimeCapability::ServiceTunnels)
    );

    // Non-local backends fail closed when network.service_tunnels = true.
    let pinned = image('c');
    for bad_template in [
        format!(
            "[orchestrator]\nbackend = \"docker\"\n[docker]\ndefault_image = \"{pinned}\"\n[harness.opencode]\nenabled = false\n[network]\nservice_tunnels = true\n"
        ),
        format!(
            "[orchestrator]\nbackend = \"podman\"\n[podman]\ndefault_image = \"{pinned}\"\n[harness.opencode]\nenabled = false\n[network]\nservice_tunnels = true\n"
        ),
        format!(
            "[orchestrator]\nbackend = \"kubernetes\"\n[kubernetes]\napi_url = \"https://k8s.example.invalid:6443\"\ndefault_image = \"{pinned}\"\n[harness.opencode]\nenabled = false\n[network]\nservice_tunnels = true\n"
        ),
        "[orchestrator]\nbackend = \"libvirt\"\n[libvirt]\nimage_source = \"vm_disk\"\nbase_disk_image = \"/var/lib/libvirt/images/base.qcow2\"\n[harness.opencode]\nenabled = false\n[network]\nservice_tunnels = true\n".to_owned(),
        format!(
            "[orchestrator]\nbackend = \"firecracker\"\n[firecracker]\nkernel_image_path = \"/var/lib/mochiba/vmlinux\"\ndefault_image = \"{pinned}\"\n[harness.opencode]\nenabled = false\n[network]\nservice_tunnels = true\n"
        ),
        "[orchestrator]\nbackend = \"firemage\"\n[network]\nservice_tunnels = true\n".to_owned(),
    ] {
        assert!(
            OrchestratorConfig::parse_template(&bad_template).is_err(),
            "expected non-local backend to reject service_tunnels: {bad_template}"
        );
    }
}

#[test]
fn reserved_loopback_ports_config_parses_and_validates() {
    let cli_ports = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Local),
            network_reserved_loopback_ports: Some(vec![8080, 8081, 8082]),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    assert_eq!(
        cli_ports.network.reserved_loopback_ports,
        std::collections::BTreeSet::from([8080, 8081, 8082])
    );

    let mut env_ports = MapEnvironment::default();
    env_ports.insert(
        "GATEHOUSE_ORCH_NETWORK_RESERVED_LOOPBACK_PORTS",
        "8080, 9443",
    );
    let resolved_env_ports =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env_ports, Path::new("/tmp"))
            .unwrap();
    assert_eq!(
        resolved_env_ports.network.reserved_loopback_ports,
        std::collections::BTreeSet::from([8080, 9443])
    );

    let toml_ports = OrchestratorConfig::parse_template(
        "[orchestrator]\nbackend = \"local\"\n[network]\nreserved_loopback_ports = [8080, 8082]\n",
    )
    .unwrap();
    assert_eq!(
        toml_ports.network.reserved_loopback_ports,
        std::collections::BTreeSet::from([8080, 8082])
    );
    assert!(
        OrchestratorConfig::parse_template(
            "[orchestrator]\nbackend = \"local\"\n[network]\nreserved_loopback_ports = [0]\n",
        )
        .is_err()
    );
    let too_many: String = (1000..1070)
        .map(|port| port.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        OrchestratorConfig::parse_template(&format!(
            "[orchestrator]\nbackend = \"local\"\n[network]\nreserved_loopback_ports = [{too_many}]\n"
        ))
        .is_err()
    );
}

#[test]
fn acp_agents_config_parses_validates_bounds_and_images_and_hides_paths() {
    let pinned = format!("registry.example.invalid/acp@sha256:{}", "a".repeat(64));
    let parsed = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "local"

[acp.agents.cursor]
enabled = true
label = "Cursor Agent"
executable = "/usr/local/bin/cursor-agent"
args = ["--acp"]
startup_timeout_ms = 30000
add_dir_flag = "--add-dir"

[acp.agents.disabled_one]
enabled = false
label = "Disabled Agent"
executable = "/usr/local/bin/disabled"
"#,
    )
    .unwrap();
    assert!(parsed.acp.is_any_enabled());
    let descriptors = parsed.acp.descriptors();
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id, "cursor");
    assert_eq!(descriptors[0].label, "Cursor Agent");
    let serialized = format!("{descriptors:?}");
    assert!(!serialized.contains("/usr/local/bin"));
    assert!(!serialized.contains("--acp"));

    // Rejects invalid agent slug, invalid timeout, and missing container image on Docker/K8s/Libvirt/Firecracker.
    assert!(
        OrchestratorConfig::parse_template(
            r#"
[acp.agents.BadSlug]
executable = "/usr/bin/a"
"#,
        )
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(
            r#"
[acp.agents.cursor]
executable = "/usr/bin/a"
startup_timeout_ms = 500
"#,
        )
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(
            r#"
[orchestrator]
backend = "docker"

[harness.codex]
enabled = false
[harness.claude]
enabled = false
[harness.opencode]
enabled = false

[acp.agents.cursor]
executable = "cursor"
"#,
        )
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(&format!(
            r#"
[orchestrator]
backend = "docker"

[harness.codex]
enabled = false
[harness.claude]
enabled = false
[harness.opencode]
enabled = false

[acp.agents.cursor]
executable = "cursor"
image = "{pinned}"
"#
        ))
        .is_ok()
    );

    // Rejects >32 ACP agents.
    let mut too_many = String::from("[orchestrator]\nbackend = \"local\"\n");
    for i in 0..33 {
        use std::fmt::Write as _;
        let _ = writeln!(
            too_many,
            "[acp.agents.agent-{i}]\nexecutable = \"/usr/bin/a\""
        );
    }
    assert!(OrchestratorConfig::parse_template(&too_many).is_err());
}

#[test]
fn egress_tunnel_and_git_ssh_capabilities_respect_backend_boundaries() {
    use gatehouse_wire::RuntimeCapability;

    let local_tunnel = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "local"

[network]
gatehouse_egress_tunnel = true
git_ssh_proxy = true
socks5_proxy = true
"#,
    )
    .unwrap();
    let local_caps = local_tunnel.network_capabilities();
    assert!(local_caps.contains(&RuntimeCapability::GatehouseEgressTunnel));
    assert!(local_caps.contains(&RuntimeCapability::EgressCredentialInjection));
    assert!(local_caps.contains(&RuntimeCapability::GitSshProxy));
    assert!(local_caps.contains(&RuntimeCapability::Socks5Proxy));
    assert!(local_caps.contains(&RuntimeCapability::EgressTelemetry));

    // Firemage allows gatehouse_egress_tunnel but does not advertise local socket GitSshProxy.
    let firemage_tunnel = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "firemage"

[network]
gatehouse_egress_tunnel = true
git_ssh_proxy = true
"#,
    )
    .unwrap();
    let fm_caps = firemage_tunnel.network_capabilities();
    assert!(fm_caps.contains(&RuntimeCapability::GatehouseEgressTunnel));
    assert!(!fm_caps.contains(&RuntimeCapability::GitSshProxy));

    // Kubernetes never advertises GitSshProxy even if git_ssh_proxy = true.
    let pinned = image('c');
    let k8s_cfg = OrchestratorConfig::parse_template(&format!(
        r#"
[orchestrator]
backend = "kubernetes"

[kubernetes]
api_url = "https://k8s.example.invalid:6443"
default_image = "{pinned}"

[harness.opencode]
enabled = false

[network]
enabled = true
egress_credential_injection = true
git_ssh_proxy = true
bind_address = "10.0.0.10"
"#
    ))
    .unwrap();
    let k8s_caps = k8s_cfg.network_capabilities();
    assert!(k8s_caps.contains(&RuntimeCapability::EgressCredentialInjection));
    assert!(!k8s_caps.contains(&RuntimeCapability::GitSshProxy));

    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_NETWORK_GATEHOUSE_EGRESS_TUNNEL", "true");
    env.insert("GATEHOUSE_ORCH_NETWORK_EGRESS_CREDENTIAL_INJECTION", "true");
    env.insert("GATEHOUSE_ORCH_NETWORK_GIT_SSH_PROXY", "true");
    env.insert("GATEHOUSE_ORCH_NETWORK_SOCKS5_PROXY", "true");
    let resolved =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &env, Path::new("/tmp")).unwrap();
    assert!(resolved.network.gatehouse_egress_tunnel);
    assert!(resolved.network.egress_credential_injection);
    assert!(resolved.network.git_ssh_proxy);
    assert!(resolved.network.socks5_proxy);
}

#[test]
#[allow(clippy::too_many_lines)]
fn bwrap_config_precedence_allowlist_sun_len_and_loopback_network_validate() {
    use gatehouse_wire::RuntimeCapability;

    // 1. TOML < env < CLI precedence.
    let dir = tempfile::Builder::new()
        .prefix("bwc")
        .tempdir_in("/tmp")
        .unwrap();
    let cfg_file = dir.path().join("orch.toml");
    std::fs::write(
        &cfg_file,
        format!(
            "[orchestrator]\nbackend = \"bwrap\"\ndata_dir = \"{}\"\n[bwrap]\nbwrap_bin = \"/usr/bin/bwrap\"\ntmpfs_size_mib = 128\nmax_memory_mib = 2048\nmax_pids = 256\n",
            dir.path().display()
        ),
    )
    .unwrap();
    let mut env = MapEnvironment::default();
    env.insert("GATEHOUSE_ORCH_BWRAP_TMPFS_SIZE_MIB", "256");
    env.insert("GATEHOUSE_ORCH_BWRAP_ENABLE_PASTA", "true");
    let resolved = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            config: Some(cfg_file),
            bwrap_tmpfs_size_mib: Some(512),
            ..Default::default()
        },
        &env,
        dir.path(),
    )
    .unwrap();
    assert_eq!(resolved.backend, BackendSelection::Bwrap);
    assert_eq!(resolved.bwrap.tmpfs_size_mib, 512);
    assert!(resolved.bwrap.is_pasta_enabled);
    assert_eq!(resolved.bwrap.max_memory_mib, Some(2048));
    assert_eq!(resolved.bwrap.max_pids, Some(256));

    // 2. Allowlisted exact /etc/ld.so.* accepted; denied & sneaky paths rejected.
    let ok_ro = OrchestratorConfig::parse_template(
        r#"
[orchestrator]
backend = "bwrap"

[bwrap]
ro_bind_paths = ["/usr", "/lib", "/etc/ssl", "/etc/ld.so.cache", "/etc/ld.so.conf.d"]
"#,
    )
    .unwrap();
    assert_eq!(ok_ro.bwrap.ro_bind_paths.len(), 5);

    for bad_path in [
        "/",
        "/proc",
        "/etc/shadow",
        "/etc/ld.so.evil",
        "/home",
        "../etc",
    ] {
        assert!(
            OrchestratorConfig::parse_template(&format!(
                "[orchestrator]\nbackend = \"bwrap\"\n[bwrap]\nro_bind_paths = [\"{bad_path}\"]\n"
            ))
            .is_err(),
            "expected {bad_path} to be rejected"
        );
    }

    // Relative ro_bind_paths must fail closed even when base dir is an allowlisted root like /usr or /etc.
    for (base_dir, rel_path) in [("/usr", "bin"), ("/etc", "../usr")] {
        let mut rel_env = MapEnvironment::default();
        rel_env.insert("GATEHOUSE_ORCH_BACKEND", "bwrap");
        rel_env.insert("GATEHOUSE_ORCH_BWRAP_STATE_DIR", "/tmp/bw-rel");
        rel_env.insert("GATEHOUSE_ORCH_BWRAP_RO_BIND_PATHS", rel_path);
        assert!(
            OrchestratorConfig::resolve_with(
                &ConfigArgs::default(),
                &rel_env,
                Path::new(base_dir),
            )
            .is_err(),
            "relative ro_bind_path {rel_path} against {base_dir} must fail closed"
        );
    }

    // 3. Long state_dir fails SUN_LEN budget in UDS mode, allowed in pasta mode.
    let long_state = format!("/tmp/{}", "a".repeat(75));
    assert!(
        OrchestratorConfig::parse_template(&format!(
            "[orchestrator]\nbackend = \"bwrap\"\n[bwrap]\nstate_dir = \"{long_state}\"\n"
        ))
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(&format!(
            "[orchestrator]\nbackend = \"bwrap\"\n[bwrap]\nstate_dir = \"{long_state}\"\nenable_pasta = true\n"
        ))
        .is_ok()
    );

    // 4. Optional rlimit bounds validated.
    assert!(
        OrchestratorConfig::parse_template(
            "[orchestrator]\nbackend = \"bwrap\"\n[bwrap]\nmax_memory_mib = 128\n"
        )
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(
            "[orchestrator]\nbackend = \"bwrap\"\n[bwrap]\nmax_pids = 16\n"
        )
        .is_err()
    );

    // 5. Network bind_address must be loopback (127.0.0.1 or ::1); GitSshProxy advertised; service_tunnels rejected.
    for lo in ["127.0.0.1", "::1"] {
        let cfg = OrchestratorConfig::parse_template(&format!(
            "[orchestrator]\nbackend = \"bwrap\"\n[network]\nenabled = true\nbind_address = \"{lo}\"\ngit_ssh_proxy = true\n"
        ))
        .unwrap();
        let caps = cfg.network_capabilities();
        assert!(caps.contains(&RuntimeCapability::HttpPolicy));
        assert!(caps.contains(&RuntimeCapability::GitSshProxy));
    }
    assert!(
        OrchestratorConfig::parse_template(
            "[orchestrator]\nbackend = \"bwrap\"\n[network]\nenabled = true\nbind_address = \"10.0.0.5\"\n"
        )
        .is_err()
    );
    assert!(
        OrchestratorConfig::parse_template(
            "[orchestrator]\nbackend = \"bwrap\"\n[network]\nservice_tunnels = true\n"
        )
        .is_err()
    );
}
