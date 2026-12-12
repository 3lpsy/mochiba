use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use gatehouse_wire::EgressPlacement;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use crate::cli::{BOOTSTRAP_SCRIPT, TOKEN_DELIVERY_SCRIPT, state_tmpfs_spec};
use crate::{
    CommandOutput, ContainerCommandRunner, ContainerDeployConfig, ContainerDeployer,
    ContainerEngine,
};

#[derive(Debug, Clone)]
struct RecordedCall {
    binary: PathBuf,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
}

type HookFn = Box<dyn Fn(&Path, &[String]) + Send + Sync>;

struct MockRunner {
    calls: Mutex<Vec<RecordedCall>>,
    responses: Mutex<VecDeque<Result<CommandOutput, DeployError>>>,
    on_call: Mutex<Option<HookFn>>,
}

impl MockRunner {
    fn new(responses: Vec<Result<CommandOutput, DeployError>>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
            on_call: Mutex::new(None),
        })
    }

    fn with_hook<F>(responses: Vec<Result<CommandOutput, DeployError>>, hook: F) -> Arc<Self>
    where
        F: Fn(&Path, &[String]) + Send + Sync + 'static,
    {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
            on_call: Mutex::new(Some(Box::new(hook))),
        })
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ContainerCommandRunner for MockRunner {
    async fn run(
        &self,
        binary: &Path,
        args: &[OsString],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, DeployError> {
        let rendered: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        if let Some(hook) = self.on_call.lock().unwrap().as_ref() {
            hook(binary, &rendered);
        }
        self.calls.lock().unwrap().push(RecordedCall {
            binary: binary.to_path_buf(),
            args: rendered,
            stdin: stdin.map(<[u8]>::to_vec),
            timeout,
        });
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(ok_output("")))
    }
}

fn ok_output(stdout: &str) -> CommandOutput {
    CommandOutput {
        is_success: true,
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

fn err_output(stderr: &str) -> CommandOutput {
    CommandOutput {
        is_success: false,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn pinned_image() -> String {
    format!("registry.example/worker@sha256:{}", "a".repeat(64))
}

fn private_state_dir() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let canonical = fs::canonicalize(&state).unwrap();
    (dir, canonical)
}

fn base_config(state_dir: PathBuf) -> ContainerDeployConfig {
    ContainerDeployConfig {
        binary: None,
        image: pinned_image(),
        state_dir,
        cpu_millis: 1_500,
        memory_mib: 2_048,
        pids_limit: 512,
        network: Some("mochiba-workers".to_owned()),
        registry_auth_file: None,
        extra_hosts: vec![
            "gateway.internal:10.0.0.5".to_owned(),
            "host.docker.internal:host-gateway".to_owned(),
        ],
        egress_placement: Some(EgressPlacement::Gatehouse),
    }
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example:8443".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n".to_owned(),
        token: "secret-bootstrap-token-do-not-leak".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

fn write_private_auth_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::canonicalize(&path).unwrap()
}

fn managed_labels_json(id: Uuid, engine: ContainerEngine) -> String {
    json!({
        "mochiba.dev/managed-by": "gatehouse",
        "mochiba.dev/lease": id.to_string(),
        "mochiba.dev/engine": engine.label_value(),
    })
    .to_string()
}

fn assert_hardened_run_args(
    engine: ContainerEngine,
    args: &[String],
    id: Uuid,
    bootstrap: &Bootstrap,
    seed_dir: &Path,
) {
    let machine = Bootstrap::machine_name(id);
    for arg in args {
        assert!(!arg.contains(&bootstrap.token));
        assert!(!arg.contains(&bootstrap.server_ca));
        assert!(!arg.contains(&bootstrap.orchestrator_config));
    }
    assert_eq!(args[0], "run");
    assert!(args.contains(&"-d".to_owned()));
    assert!(args.windows(2).any(|w| w == ["--name", &machine]));
    assert!(args.contains(&"--restart=no".to_owned()));
    assert!(args.contains(&"--cap-drop=ALL".to_owned()));
    assert!(args.contains(&"--security-opt=no-new-privileges:true".to_owned()));
    assert!(args.contains(&"--read-only".to_owned()));
    assert_eq!(
        args.contains(&"--read-only-tmpfs=false".to_owned()),
        engine == ContainerEngine::Podman
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=256m"])
    );
    assert!(args.windows(2).any(|w| {
        w == [
            "--tmpfs",
            "/var/lib/mochiba:rw,nosuid,nodev,mode=0700,uid=10001,gid=10001,size=1024m",
        ]
    }));
    assert!(args.windows(2).any(|w| w == ["--user", "10001:10001"]));
    assert!(args.windows(2).any(|w| w == ["--cpus", "1.5"]));
    assert!(args.windows(2).any(|w| w == ["--memory", "2048m"]));
    assert!(args.windows(2).any(|w| w == ["--pids-limit", "512"]));
    assert!(
        args.windows(2)
            .any(|w| w == ["--label", "mochiba.dev/managed-by=gatehouse"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--label", &format!("mochiba.dev/lease={id}")])
    );
    assert!(args.windows(2).any(|w| {
        w == [
            "--label",
            &format!("mochiba.dev/engine={}", engine.label_value()),
        ]
    }));
    assert!(
        args.windows(2)
            .any(|w| w == ["--network", "mochiba-workers"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--add-host", "gateway.internal:10.0.0.5"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--add-host", "host.docker.internal:host-gateway"])
    );
    let expected_mount = format!("type=bind,src={},dst=/seed,readonly", seed_dir.display());
    assert!(args.windows(2).any(|w| w == ["--mount", &expected_mount]));
    assert!(args.windows(2).any(|w| w == ["--entrypoint", "/bin/sh"]));
    assert_eq!(
        &args[args.len() - 5..],
        [
            "-c".to_owned(),
            BOOTSTRAP_SCRIPT.to_owned(),
            "worker".to_owned(),
            bootstrap.endpoint.clone(),
            machine,
        ]
    );
}

#[test]
fn config_validation_accepts_valid_minimal_and_full_configs() {
    let (_tmp, state_dir) = private_state_dir();

    let minimal: ContainerDeployConfig = serde_json::from_value(json!({
        "image": pinned_image(),
        "state_dir": state_dir,
        "cpu_millis": 2000,
        "memory_mib": 1024
    }))
    .unwrap();
    assert_eq!(minimal.pids_limit, 512);
    assert_eq!(minimal.formatted_cpus(), "2");
    minimal.validate().unwrap();
    assert_eq!(
        minimal.effective_binary(ContainerEngine::Docker),
        Path::new("/usr/bin/docker")
    );
    assert_eq!(
        minimal.effective_binary(ContainerEngine::Podman),
        Path::new("/usr/bin/podman")
    );
    assert!(state_tmpfs_spec(64).ends_with(",size=32m"));
    assert!(state_tmpfs_spec(2_048).ends_with(",size=1024m"));
    assert!(state_tmpfs_spec(65_536).ends_with(",size=4096m"));

    let unknown = serde_json::from_value::<ContainerDeployConfig>(json!({
        "image": pinned_image(),
        "state_dir": state_dir,
        "cpu_millis": 1000,
        "memory_mib": 512,
        "privileged": true
    }));
    assert!(unknown.is_err());

    let mut full = base_config(state_dir);
    assert_eq!(full.formatted_cpus(), "1.5");
    full.validate().unwrap();
    full.egress_placement = Some(EgressPlacement::Auto);
    full.validate().unwrap();
    full.egress_placement = None;
    full.validate().unwrap();
    full.cpu_millis = 10;
    assert_eq!(full.formatted_cpus(), "0.01");
    full.validate().unwrap();
}

#[test]
fn config_validation_rejects_bad_images_paths_and_egress() {
    let (_tmp, state_dir) = private_state_dir();

    let mut bad_egress = base_config(state_dir.clone());
    bad_egress.egress_placement = Some(EgressPlacement::Orchestrator);
    assert!(matches!(bad_egress.validate(), Err(DeployError::Invalid)));

    for bad_image in [
        "registry.example/worker:latest",
        "registry.example/worker",
        "registry.example/worker@sha256:1234",
        &format!("registry.example/worker@sha256:{}", "z".repeat(64)),
    ] {
        let mut cfg = base_config(state_dir.clone());
        cfg.image = bad_image.to_owned();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for bad_path in [
        "/",
        "relative/path",
        "/var/../etc",
        "/tmp/bad\npath",
        "/tmp/dir/",
    ] {
        let mut cfg = base_config(state_dir.clone());
        cfg.binary = Some(PathBuf::from(bad_path));
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

        let mut cfg = base_config(state_dir.clone());
        cfg.state_dir = PathBuf::from(bad_path);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

        let mut cfg = base_config(state_dir.clone());
        cfg.registry_auth_file = Some(PathBuf::from(bad_path));
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for bad_state in ["/var/lib/mochiba,dst=/etc", "/var/lib/\"mochiba\""] {
        let mut cfg = base_config(state_dir.clone());
        cfg.state_dir = PathBuf::from(bad_state);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
}

#[test]
fn config_validation_rejects_bad_limits_networks_and_extra_hosts() {
    let (_tmp, state_dir) = private_state_dir();

    for bad_cpu in [0, 9, 64_001] {
        let mut cfg = base_config(state_dir.clone());
        cfg.cpu_millis = bad_cpu;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
    for bad_mem in [0, 63, 262_145] {
        let mut cfg = base_config(state_dir.clone());
        cfg.memory_mib = bad_mem;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
    for bad_pids in [0, 31, 65_537] {
        let mut cfg = base_config(state_dir.clone());
        cfg.pids_limit = bad_pids;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for bad_net in [
        "",
        "host",
        "HOST",
        "none",
        "None",
        "-bad",
        ".dot",
        "_under",
        "name=host",
        "name=none",
        "host,",
        "net,host",
        "name=bridge,driver-opt=foo",
        "mynet/sub",
        "container:abc",
        "ns:/proc/1/ns/net",
        "net with space",
        &"a".repeat(129),
    ] {
        let mut cfg = base_config(state_dir.clone());
        cfg.network = Some(bad_net.to_owned());
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected network {bad_net:?} to be rejected"
        );
    }

    for bad_host in [
        "",
        "missing-target",
        "bad_host:10.0.0.1",
        "gateway.example:not-an-ip",
        "gateway.example:10.0.0.1\n",
        "-bad.example:10.0.0.1",
    ] {
        let mut cfg = base_config(state_dir.clone());
        cfg.extra_hosts = vec![bad_host.to_owned()];
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    let mut too_many = base_config(state_dir);
    too_many.extra_hosts = (0..17).map(|i| format!("h{i}.example:10.0.0.1")).collect();
    assert!(matches!(too_many.validate(), Err(DeployError::Invalid)));
}

#[test]
fn bootstrap_and_token_scripts_are_posix_and_never_mount_token_in_seed() {
    for script in [BOOTSTRAP_SCRIPT, TOKEN_DELIVERY_SCRIPT] {
        assert!(!script.contains('{'));
        assert!(!script.contains('}'));
    }
    assert!(!BOOTSTRAP_SCRIPT.contains("/seed/token"));
    assert!(BOOTSTRAP_SCRIPT.contains("cp /seed/ca.pem /seed/worker.toml /var/lib/mochiba/"));
    assert!(BOOTSTRAP_SCRIPT.contains("mkfifo -m 600 /var/lib/mochiba/.token.fifo"));
    let rm_pos = BOOTSTRAP_SCRIPT
        .find("rm -f /var/lib/mochiba/token")
        .expect("token removal must be present");
    let exec_pos = BOOTSTRAP_SCRIPT
        .find("exec gatehouse orchestrator daemon")
        .expect("exec daemon must be present");
    assert!(rm_pos < exec_pos);
}

#[tokio::test]
async fn provision_stages_non_secret_seed_delivers_token_over_stdin_and_passes_hardened_args() {
    for engine in [ContainerEngine::Docker, ContainerEngine::Podman] {
        let (_tmp, state_dir) = private_state_dir();
        let cfg = base_config(state_dir.clone());
        let id = Uuid::now_v7();
        let machine = Bootstrap::machine_name(id);
        let bootstrap = sample_bootstrap();
        let expected_seed = state_dir.join(&machine);

        let inspected_seed = Arc::new(Mutex::new(false));
        let flag = inspected_seed.clone();
        let seed_check = expected_seed.clone();
        let runner = MockRunner::with_hook(
            vec![Ok(ok_output("cid123\n")), Ok(ok_output(""))],
            move |_bin, args| {
                if args.first().map(String::as_str) != Some("run") {
                    return;
                }
                let dir_mode = fs::symlink_metadata(&seed_check)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(dir_mode, 0o700);
                assert!(!seed_check.join("token").exists());
                for (name, expected_content) in [
                    (
                        "ca.pem",
                        "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n",
                    ),
                    ("worker.toml", "[orchestrator]\nbackend = \"local\"\n"),
                ] {
                    let file_path = seed_check.join(name);
                    let mode = fs::symlink_metadata(&file_path)
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777;
                    assert_eq!(mode, 0o400, "{name} must have mode 0400");
                    assert_eq!(fs::read_to_string(&file_path).unwrap(), expected_content);
                }
                *flag.lock().unwrap() = true;
            },
        );

        let deployer = ContainerDeployer::new(engine, cfg)
            .unwrap()
            .with_runner(runner.clone());
        deployer.provision(id, &bootstrap).await.unwrap();
        assert!(*inspected_seed.lock().unwrap());

        let calls = runner.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].binary, engine.default_binary());
        assert_eq!(calls[0].timeout, Duration::from_secs(120));
        assert_eq!(calls[0].stdin, None);
        assert_hardened_run_args(engine, &calls[0].args, id, &bootstrap, &expected_seed);

        assert_eq!(calls[1].binary, engine.default_binary());
        assert_eq!(calls[1].timeout, Duration::from_secs(30));
        assert_eq!(
            calls[1].args,
            vec![
                "exec",
                "-i",
                "--user",
                "10001:10001",
                "cid123",
                "/bin/sh",
                "-c",
                TOKEN_DELIVERY_SCRIPT,
            ]
        );
        assert_eq!(calls[1].stdin.as_deref(), Some(bootstrap.token.as_bytes()));

        let dup = deployer.provision(id, &bootstrap).await;
        assert!(matches!(dup, Err(DeployError::Conflict)));
    }
}

#[tokio::test]
async fn provision_rejects_private_key_bootstrap_malformed_endpoints_and_unsafe_state_dir() {
    let (_tmp, state_dir) = private_state_dir();
    let cfg = base_config(state_dir.clone());
    let runner = MockRunner::new(vec![]);
    let deployer = ContainerDeployer::new(ContainerEngine::Docker, cfg)
        .unwrap()
        .with_runner(runner.clone());

    let mut key_bootstrap = sample_bootstrap();
    key_bootstrap.orchestrator_config = "BEGIN OPENSSH PRIVATE KEY".to_owned();
    assert!(matches!(
        deployer.provision(Uuid::now_v7(), &key_bootstrap).await,
        Err(DeployError::Invalid)
    ));

    for bad_endpoint in [
        "http://gateway.example",
        "https:///",
        "https://user:pass@gateway.example",
        "https://gateway.example/path",
        "https://gateway.example/?q=1",
        "https://gateway.example/#frag",
        "https://gateway.example/ with space",
    ] {
        let mut bad = sample_bootstrap();
        bad.endpoint = bad_endpoint.to_owned();
        assert!(
            matches!(
                deployer.provision(Uuid::now_v7(), &bad).await,
                Err(DeployError::Invalid)
            ),
            "expected endpoint {bad_endpoint:?} to be rejected"
        );
    }

    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        deployer
            .provision(Uuid::now_v7(), &sample_bootstrap())
            .await,
        Err(DeployError::Invalid)
    ));
    assert!(runner.calls().is_empty());

    let link_parent = TempDir::new().unwrap();
    let link_target = link_parent.path().join("real");
    fs::create_dir(&link_target).unwrap();
    fs::set_permissions(&link_target, fs::Permissions::from_mode(0o700)).unwrap();
    let link_path = link_parent.path().join("link");
    symlink(&link_target, &link_path).unwrap();
    let link_deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(link_path))
        .unwrap()
        .with_runner(runner);
    assert!(matches!(
        link_deployer
            .provision(Uuid::now_v7(), &sample_bootstrap())
            .await,
        Err(DeployError::Invalid)
    ));
}

#[tokio::test]
async fn registry_auth_file_handles_podman_and_docker_pull_cleanup() {
    let (tmp, state_dir) = private_state_dir();
    let auth_file = write_private_auth_file(tmp.path(), "auth.json", br#"{"auths":{}}"#);
    let mut cfg = base_config(state_dir);
    cfg.registry_auth_file = Some(auth_file.clone());
    let runner = MockRunner::new(vec![
        Ok(ok_output("")),
        Ok(ok_output("cid")),
        Ok(ok_output("")),
    ]);
    let deployer = ContainerDeployer::new(ContainerEngine::Podman, cfg)
        .unwrap()
        .with_runner(runner.clone());
    deployer
        .provision(Uuid::now_v7(), &sample_bootstrap())
        .await
        .unwrap();
    let calls = runner.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].timeout, Duration::from_secs(120));
    assert_eq!(
        calls[0].args,
        vec![
            "pull".to_owned(),
            "--authfile".to_owned(),
            auth_file.display().to_string(),
            pinned_image(),
        ]
    );
    assert_eq!(calls[1].args[0], "run");
    assert_eq!(calls[2].args[0], "exec");

    for pull_succeeds in [true, false] {
        let (tmp, state_dir) = private_state_dir();
        let auth_file = write_private_auth_file(tmp.path(), "docker-auth.json", br#"{"auths":{}}"#);
        let mut cfg = base_config(state_dir.clone());
        cfg.registry_auth_file = Some(auth_file);
        let id = Uuid::now_v7();
        let expected_auth_dir = state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id)));
        let saw_auth_dir = Arc::new(Mutex::new(false));
        let saw_flag = saw_auth_dir.clone();
        let auth_dir_check = expected_auth_dir.clone();

        let responses = if pull_succeeds {
            vec![Ok(ok_output("")), Ok(ok_output("cid")), Ok(ok_output(""))]
        } else {
            vec![Ok(err_output("pull denied"))]
        };
        let runner = MockRunner::with_hook(responses, move |_bin, args| {
            if args.first().map(String::as_str) == Some("--config") {
                assert_eq!(args[1], auth_dir_check.display().to_string());
                assert_eq!(args[2], "pull");
                let dir_mode = fs::symlink_metadata(&auth_dir_check)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(dir_mode, 0o700);
                let file_path = auth_dir_check.join("config.json");
                let file_mode = fs::symlink_metadata(&file_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(file_mode, 0o600);
                assert_eq!(fs::read(&file_path).unwrap(), br#"{"auths":{}}"#);
                *saw_flag.lock().unwrap() = true;
            }
        });

        let deployer = ContainerDeployer::new(ContainerEngine::Docker, cfg)
            .unwrap()
            .with_runner(runner);
        let res = deployer.provision(id, &sample_bootstrap()).await;
        assert!(*saw_auth_dir.lock().unwrap());
        assert!(!expected_auth_dir.exists());
        if pull_succeeds {
            res.unwrap();
        } else {
            assert!(matches!(res, Err(DeployError::Unavailable)));
            assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        }
    }
}

#[tokio::test]
async fn registry_auth_file_rejects_symlinks_fifos_permissive_modes_and_oversized_files() {
    let (tmp, state_dir) = private_state_dir();
    let real_auth = write_private_auth_file(tmp.path(), "real.json", br#"{"auths":{}}"#);
    let sym_auth = tmp.path().join("sym.json");
    symlink(&real_auth, &sym_auth).unwrap();

    let real_sub = tmp.path().join("real_sub");
    fs::create_dir(&real_sub).unwrap();
    let _nested = write_private_auth_file(&real_sub, "nested.json", br#"{"auths":{}}"#);
    let sym_sub = tmp.path().join("sym_sub");
    symlink(&real_sub, &sym_sub).unwrap();
    let ancestor_sym_auth = sym_sub.join("nested.json");

    let world_auth = write_private_auth_file(tmp.path(), "world.json", br#"{"auths":{}}"#);
    fs::set_permissions(&world_auth, fs::Permissions::from_mode(0o640)).unwrap();

    let huge_auth = write_private_auth_file(tmp.path(), "huge.json", &vec![b' '; 1_048_577]);

    let fifo_auth = tmp.path().join("auth.fifo");
    let mkfifo_status = Command::new("mkfifo")
        .arg("-m")
        .arg("600")
        .arg(&fifo_auth)
        .status()
        .expect("mkfifo available");
    assert!(mkfifo_status.success());

    for bad_auth in [
        sym_auth,
        ancestor_sym_auth,
        world_auth,
        huge_auth,
        fifo_auth,
    ] {
        for engine in [ContainerEngine::Docker, ContainerEngine::Podman] {
            let mut cfg = base_config(state_dir.clone());
            cfg.registry_auth_file = Some(bad_auth.clone());
            let runner = MockRunner::new(vec![]);
            let deployer = ContainerDeployer::new(engine, cfg)
                .unwrap()
                .with_runner(runner.clone());
            let id = Uuid::now_v7();
            let err = deployer.provision(id, &sample_bootstrap()).await;
            assert!(
                matches!(err, Err(DeployError::Invalid)),
                "expected {bad_auth:?} on {engine:?} to return Invalid, got {err:?}"
            );
            assert!(runner.calls().is_empty());
            assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        }
    }
}

#[tokio::test]
async fn provision_rollback_preserves_name_conflicts_and_cleans_partial_or_exec_failures() {
    // Name conflict from `run`: MUST NOT inspect or rm pre-existing container (even if managed).
    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let runner = MockRunner::new(vec![Ok(err_output(
            "Conflict. The container name is already in use",
        ))]);
        let deployer =
            ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir.clone()))
                .unwrap()
                .with_runner(runner.clone());
        let res = deployer.provision(id, &sample_bootstrap()).await;
        assert!(matches!(res, Err(DeployError::Conflict)));
        assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        assert_eq!(runner.calls().len(), 1);
    }

    // Partial managed container on non-conflict `run` error: inspects and removes container ID.
    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let labels = managed_labels_json(id, ContainerEngine::Docker);
        let runner = MockRunner::new(vec![
            Ok(err_output("failed to start container")),
            Ok(ok_output(&format!("deadbeef1234\t{labels}\n"))),
            Ok(ok_output("deadbeef1234\n")),
        ]);
        let deployer =
            ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir.clone()))
                .unwrap()
                .with_runner(runner.clone());
        let res = deployer.provision(id, &sample_bootstrap()).await;
        assert!(matches!(res, Err(DeployError::Unavailable)));
        assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        let calls = runner.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].args[0], "inspect");
        assert_eq!(calls[2].args, vec!["rm", "-f", "deadbeef1234"]);
    }

    // Non-conflict `run` failure where inspect reveals foreign/null labels: never removes container.
    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let runner = MockRunner::new(vec![
            Ok(err_output("unexpected daemon error")),
            Ok(ok_output("foreign1234\tnull\n")),
        ]);
        let deployer =
            ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir.clone()))
                .unwrap()
                .with_runner(runner.clone());
        let res = deployer.provision(id, &sample_bootstrap()).await;
        assert!(matches!(res, Err(DeployError::Conflict)));
        assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        assert_eq!(runner.calls().len(), 2);
    }

    // Failed token `exec -i` cleans up the newly created container ID and seed dir.
    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let runner = MockRunner::new(vec![
            Ok(ok_output("newcid5678\n")),
            Ok(err_output("fifo timeout")),
            Ok(ok_output("newcid5678\n")),
        ]);
        let deployer =
            ContainerDeployer::new(ContainerEngine::Podman, base_config(state_dir.clone()))
                .unwrap()
                .with_runner(runner.clone());
        let res = deployer.provision(id, &sample_bootstrap()).await;
        assert!(matches!(res, Err(DeployError::Unavailable)));
        assert!(!state_dir.join(Bootstrap::machine_name(id)).exists());
        let calls = runner.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].args[0], "exec");
        assert_eq!(calls[2].args, vec!["rm", "-f", "newcid5678"]);
    }
}

#[tokio::test]
async fn destroy_verifies_labels_targets_container_id_and_handles_missing() {
    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let seed_dir = state_dir.join(Bootstrap::machine_name(id));
        let auth_dir = state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id)));
        fs::create_dir(&seed_dir).unwrap();
        fs::create_dir(&auth_dir).unwrap();
        fs::write(auth_dir.join("config.json"), "{}").unwrap();

        let labels = managed_labels_json(id, ContainerEngine::Docker);
        let runner = MockRunner::new(vec![
            Ok(ok_output(&format!("99aabbccdd\t{labels}\n"))),
            Ok(ok_output("99aabbccdd\n")),
        ]);
        let deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir))
            .unwrap()
            .with_runner(runner.clone());
        deployer.destroy(id).await.unwrap();
        assert!(!seed_dir.exists());
        assert!(!auth_dir.exists());
        let calls = runner.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].args, vec!["rm", "-f", "99aabbccdd"]);
    }

    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let seed_dir = state_dir.join(Bootstrap::machine_name(id));
        let auth_dir = state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id)));
        fs::create_dir(&seed_dir).unwrap();
        fs::create_dir(&auth_dir).unwrap();

        let runner = MockRunner::new(vec![Ok(err_output("Error: No such object: mochiba"))]);
        let deployer = ContainerDeployer::new(ContainerEngine::Podman, base_config(state_dir))
            .unwrap()
            .with_runner(runner.clone());
        deployer.destroy(id).await.unwrap();
        assert!(!seed_dir.exists());
        assert!(!auth_dir.exists());
        assert_eq!(runner.calls().len(), 1);
    }

    {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::now_v7();
        let seed_dir = state_dir.join(Bootstrap::machine_name(id));
        fs::create_dir(&seed_dir).unwrap();
        let labels = managed_labels_json(id, ContainerEngine::Docker);
        let runner = MockRunner::new(vec![
            Ok(ok_output(&format!("abcdef0123\t{labels}\n"))),
            Ok(err_output(
                "Error response from daemon: No such container: abcdef0123",
            )),
        ]);
        let deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir))
            .unwrap()
            .with_runner(runner);
        deployer.destroy(id).await.unwrap();
        assert!(!seed_dir.exists());
    }
}

#[tokio::test]
async fn destroy_rejects_mismatched_or_cross_engine_labels_and_cleans_auth_despite_seed_symlink() {
    for bad_labels in [
        "null".to_owned(),
        "{}".to_owned(),
        managed_labels_json(Uuid::now_v7(), ContainerEngine::Docker),
        managed_labels_json(Uuid::nil(), ContainerEngine::Podman),
        json!({"mochiba.dev/managed-by": "gatehouse", "mochiba.dev/lease": Uuid::nil().to_string()})
            .to_string(),
        json!({"mochiba.dev/managed-by": "foreign", "mochiba.dev/lease": Uuid::nil().to_string(), "mochiba.dev/engine": "docker"})
            .to_string(),
    ] {
        let (_tmp, state_dir) = private_state_dir();
        let id = Uuid::nil();
        let seed_dir = state_dir.join(Bootstrap::machine_name(id));
        fs::create_dir(&seed_dir).unwrap();
        let runner = MockRunner::new(vec![Ok(ok_output(&format!("cid777\t{bad_labels}\n")))]);
        let deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir))
            .unwrap()
            .with_runner(runner.clone());
        assert!(matches!(
            deployer.destroy(id).await,
            Err(DeployError::Conflict)
        ));
        assert_eq!(runner.calls().len(), 1);
        assert!(seed_dir.exists());
    }

    // Planted symlink at seed dir still cleans up `.auth-mochiba-<id>` without following symlink.
    {
        let (tmp, state_dir) = private_state_dir();
        let outside = tmp.path().join("outside-seed");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "safe").unwrap();
        let id = Uuid::now_v7();
        symlink(&outside, state_dir.join(Bootstrap::machine_name(id))).unwrap();
        let auth_dir = state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id)));
        fs::create_dir(&auth_dir).unwrap();
        fs::write(auth_dir.join("config.json"), r#"{"auths":{}}"#).unwrap();

        let runner = MockRunner::new(vec![Ok(err_output("Error: no such container"))]);
        let deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir))
            .unwrap()
            .with_runner(runner);
        assert!(matches!(
            deployer.destroy(id).await,
            Err(DeployError::Invalid)
        ));
        assert!(outside.join("keep.txt").exists());
        assert!(!auth_dir.exists());
    }

    // Planted symlink at auth dir does not follow symlink and still cleans up seed dir.
    {
        let (tmp, state_dir) = private_state_dir();
        let outside = tmp.path().join("outside-auth");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "safe").unwrap();
        let id = Uuid::now_v7();
        let seed_dir = state_dir.join(Bootstrap::machine_name(id));
        fs::create_dir(&seed_dir).unwrap();
        symlink(
            &outside,
            state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id))),
        )
        .unwrap();

        let runner = MockRunner::new(vec![Ok(err_output("Error: no such container"))]);
        let deployer = ContainerDeployer::new(ContainerEngine::Docker, base_config(state_dir))
            .unwrap()
            .with_runner(runner);
        assert!(matches!(
            deployer.destroy(id).await,
            Err(DeployError::Invalid)
        ));
        assert!(outside.join("keep.txt").exists());
        assert!(!seed_dir.exists());
    }
}

#[tokio::test]
async fn list_managed_filters_by_engine_parses_tsv_and_merges_seed_and_auth_orphans() {
    for engine in [ContainerEngine::Docker, ContainerEngine::Podman] {
        let other_engine = match engine {
            ContainerEngine::Docker => "podman",
            ContainerEngine::Podman => "docker",
        };
        let (_tmp, state_dir) = private_state_dir();
        let id_both = Uuid::now_v7();
        let id_container_only = Uuid::now_v7();
        let id_seed_only = Uuid::now_v7();
        let id_auth_only = Uuid::now_v7();
        let id_wrong_label = Uuid::now_v7();
        let id_wrong_manager = Uuid::now_v7();
        let id_wrong_engine = Uuid::now_v7();

        fs::create_dir(state_dir.join(Bootstrap::machine_name(id_both))).unwrap();
        fs::create_dir(state_dir.join(Bootstrap::machine_name(id_seed_only))).unwrap();
        fs::create_dir(state_dir.join(format!(".auth-{}", Bootstrap::machine_name(id_auth_only))))
            .unwrap();
        fs::create_dir(state_dir.join("unrelated-dir")).unwrap();

        let label = engine.label_value();
        let ps_stdout = format!(
            "{}\t{id_both}\tgatehouse\t{label}\n\
             {}\t{id_container_only}\tgatehouse\t{label}\n\
             {}\t{}\tgatehouse\t{label}\n\
             {}\t{id_wrong_manager}\tother\t{label}\n\
             {}\t{id_wrong_engine}\tgatehouse\t{other_engine}\n\
             malformed-line\n\
             foreign-name\t{id_container_only}\tgatehouse\t{label}\n",
            Bootstrap::machine_name(id_both),
            Bootstrap::machine_name(id_container_only),
            Bootstrap::machine_name(id_wrong_label),
            Uuid::now_v7(),
            Bootstrap::machine_name(id_wrong_manager),
            Bootstrap::machine_name(id_wrong_engine),
        );
        let runner = MockRunner::new(vec![Ok(ok_output(&ps_stdout))]);
        let deployer = ContainerDeployer::new(engine, base_config(state_dir))
            .unwrap()
            .with_runner(runner.clone());

        let managed = deployer.list_managed().await.unwrap();
        let mut expected = vec![id_both, id_container_only, id_seed_only, id_auth_only];
        expected.sort();
        assert_eq!(managed, expected);

        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].timeout, Duration::from_secs(30));
        assert!(
            calls[0]
                .args
                .windows(2)
                .any(|w| w == ["--filter", &format!("label=mochiba.dev/engine={label}")])
        );
        let format_arg = calls[0]
            .args
            .windows(2)
            .find(|w| w[0] == "--format")
            .map(|w| w[1].as_str())
            .unwrap();
        match engine {
            ContainerEngine::Docker => {
                assert!(format_arg.contains("{{.Label \"mochiba.dev/engine\"}}"));
            }
            ContainerEngine::Podman => {
                assert!(format_arg.contains("{{index .Labels \"mochiba.dev/engine\"}}"));
            }
        }
    }
}
