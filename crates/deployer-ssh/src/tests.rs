use std::{
    collections::VecDeque,
    fs,
    io::Read,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use serde_json::json;
use tar::Archive;
use tempfile::TempDir;
use uuid::Uuid;

use crate::{
    SshDeployConfig,
    runner::{SshInvocation, SshOutput, SshRunner},
    scripts::{DESTROY_SCRIPT, LIST_SCRIPT, PROVISION_SCRIPT},
};

#[derive(Debug)]
struct RecordedCall {
    bin: PathBuf,
    args: Vec<String>,
    stdin: Vec<u8>,
    debug_output: String,
}

#[derive(Default)]
struct MockRunner {
    calls: Mutex<Vec<RecordedCall>>,
    responses: Mutex<VecDeque<Result<SshOutput, DeployError>>>,
}

impl MockRunner {
    fn with_responses(responses: Vec<Result<SshOutput, DeployError>>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(responses.into()),
        })
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| RecordedCall {
                bin: c.bin.clone(),
                args: c.args.clone(),
                stdin: c.stdin.clone(),
                debug_output: c.debug_output.clone(),
            })
            .collect()
    }
}

#[async_trait]
impl SshRunner for MockRunner {
    async fn run(&self, invocation: SshInvocation) -> Result<SshOutput, DeployError> {
        let debug_output = format!("{invocation:?}");
        self.calls.lock().unwrap().push(RecordedCall {
            bin: invocation.bin,
            args: invocation.args,
            stdin: invocation.stdin.to_vec(),
            debug_output,
        });
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(SshOutput {
                    status_code: Some(0),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            })
    }
}

fn ok_output(stdout: &str) -> SshOutput {
    SshOutput {
        status_code: Some(0),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

fn exit_output(code: i32, stderr: &str) -> SshOutput {
    SshOutput {
        status_code: Some(code),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn write_file(dir: &Path, name: &str, content: &str, mode: u32) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn valid_config(dir: &Path) -> SshDeployConfig {
    let key = write_file(dir, "id_ed25519", "dummy-key-material\n", 0o600);
    let known = write_file(
        dir,
        "known_hosts",
        "worker.example ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey\n",
        0o644,
    );
    SshDeployConfig {
        host: "worker-1.example.com".to_owned(),
        port: 22,
        username: "mochiba_worker".to_owned(),
        identity_file: key,
        known_hosts_file: known,
        remote_base_dir: PathBuf::from("/var/lib/mochiba-ssh"),
        remote_gatehouse_bin: PathBuf::from("/usr/local/bin/gatehouse"),
        ssh_bin: None,
        connect_timeout_secs: 15,
        use_systemd_run: false,
        runner: None,
    }
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example:8443".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n".to_owned(),
        token: "mch-bootstrap-super-secret-token-999".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

fn assert_single_line_portable(script: &str, label: &str) {
    assert!(
        !script.contains('\''),
        "{label} must not contain single quotes"
    );
    assert!(!script.contains('\n'), "{label} must not contain newlines");
    assert!(
        !script.contains('\r'),
        "{label} must not contain carriage returns"
    );
    assert!(
        !script.contains('\\'),
        "{label} must not contain backslashes"
    );
}

#[test]
fn config_accepts_valid_hosts_ports_systemd_and_optional_ssh_bin() {
    let dir = TempDir::new().unwrap();
    for host in ["worker-1.example.com", "192.0.2.10", "2001:db8::42", "::1"] {
        let mut cfg = valid_config(dir.path());
        cfg.host = host.to_owned();
        cfg.port = 2222;
        cfg.connect_timeout_secs = 120;
        cfg.use_systemd_run = true;
        cfg.ssh_bin = Some(PathBuf::from("/usr/bin/ssh"));
        cfg.validate()
            .unwrap_or_else(|e| panic!("host {host}: {e}"));
    }

    // Serde defaults and deny_unknown_fields.
    let cfg = valid_config(dir.path());
    let decoded: SshDeployConfig = serde_json::from_value(json!({
        "host": "node1.internal",
        "username": "worker",
        "identity_file": cfg.identity_file,
        "known_hosts_file": cfg.known_hosts_file,
        "remote_base_dir": "/srv/mochiba",
        "remote_gatehouse_bin": "/usr/bin/gatehouse"
    }))
    .unwrap();
    assert_eq!(decoded.port, 22);
    assert_eq!(decoded.connect_timeout_secs, 15);
    assert!(!decoded.use_systemd_run);
    assert!(decoded.ssh_bin.is_none());
    decoded.validate().unwrap();

    let unknown = serde_json::from_value::<SshDeployConfig>(json!({
        "host": "node1.internal",
        "username": "worker",
        "identity_file": cfg.identity_file,
        "known_hosts_file": cfg.known_hosts_file,
        "remote_base_dir": "/srv/mochiba",
        "remote_gatehouse_bin": "/usr/bin/gatehouse",
        "extra_field": true
    }));
    assert!(unknown.is_err());
}

#[test]
fn config_rejects_malformed_hosts_usernames_ports_timeouts_and_paths() {
    let dir = TempDir::new().unwrap();
    let base = valid_config(dir.path());

    for bad_host in [
        "",
        "-oProxyCommand=id",
        "host;id",
        "host|cat",
        "host&id",
        "$(id)",
        "`id`",
        "host'name",
        "host\"name",
        "host name",
        "host\nname",
        "fe80::1%eth0",
        "bad..example",
        ".leading.example",
        "trailing.example.",
    ] {
        let mut cfg = base.clone();
        cfg.host = bad_host.to_owned();
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected invalid host: {bad_host:?}"
        );
    }

    let mut bad_port = base.clone();
    bad_port.port = 0;
    assert!(matches!(bad_port.validate(), Err(DeployError::Invalid)));

    for bad_timeout in [0, 121] {
        let mut cfg = base.clone();
        cfg.connect_timeout_secs = bad_timeout;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    let long_user = "a".repeat(33);
    for bad_user in [
        "",
        long_user.as_str(),
        "-admin",
        "1user",
        "user$foo",
        "user;id",
        "user name",
        "user@host",
    ] {
        let mut cfg = base.clone();
        cfg.username = bad_user.to_owned();
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected invalid username: {bad_user:?}"
        );
    }

    for bad_remote_base in [
        "/",
        "/tmp",
        "/etc",
        "/var",
        "relative/path",
        "/var/lib/../etc",
        "/var//lib/mochiba",
        "/var/lib/mochiba/",
        "/var/lib/has space",
        "/var/lib/semi;colon",
    ] {
        let mut cfg = base.clone();
        cfg.remote_base_dir = PathBuf::from(bad_remote_base);
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected invalid remote_base_dir: {bad_remote_base:?}"
        );
    }

    for bad_bin in ["gatehouse", "/usr/bin/../gatehouse", "/usr/bin/gate;house"] {
        let mut cfg = base.clone();
        cfg.remote_gatehouse_bin = PathBuf::from(bad_bin);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for bad_ssh in ["ssh", "relative/ssh", "/usr/bin/../ssh"] {
        let mut cfg = base.clone();
        cfg.ssh_bin = Some(PathBuf::from(bad_ssh));
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
}

#[test]
fn config_rejects_unsafe_identity_and_known_hosts_files() {
    let dir = TempDir::new().unwrap();
    let base = valid_config(dir.path());

    // Missing identity_file / known_hosts_file.
    let mut missing_key = base.clone();
    missing_key.identity_file = dir.path().join("missing_key");
    assert!(matches!(missing_key.validate(), Err(DeployError::Invalid)));

    let mut missing_kh = base.clone();
    missing_kh.known_hosts_file = dir.path().join("missing_kh");
    assert!(matches!(missing_kh.validate(), Err(DeployError::Invalid)));

    // Symlink identity_file and symlink known_hosts_file.
    let key_link = dir.path().join("key_link");
    symlink(&base.identity_file, &key_link).unwrap();
    let mut sym_key = base.clone();
    sym_key.identity_file = key_link;
    assert!(matches!(sym_key.validate(), Err(DeployError::Invalid)));

    let kh_link = dir.path().join("kh_link");
    symlink(&base.known_hosts_file, &kh_link).unwrap();
    let mut sym_kh = base.clone();
    sym_kh.known_hosts_file = kh_link;
    assert!(matches!(sym_kh.validate(), Err(DeployError::Invalid)));

    // Unsafe identity_file modes (must be exact 0600).
    for mode in [0o644, 0o640, 0o660, 0o700, 0o400] {
        let p = write_file(dir.path(), &format!("key_{mode:o}"), "keydata\n", mode);
        let mut cfg = base.clone();
        cfg.identity_file = p;
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected mode {mode:o} rejected"
        );
    }

    // Empty identity_file rejected.
    let empty_key = write_file(dir.path(), "empty_key", "", 0o600);
    let mut cfg_empty_key = base.clone();
    cfg_empty_key.identity_file = empty_key;
    assert!(matches!(
        cfg_empty_key.validate(),
        Err(DeployError::Invalid)
    ));

    // Group/world writable known_hosts rejected.
    for mode in [0o664, 0o646, 0o666] {
        let p = write_file(
            dir.path(),
            &format!("kh_{mode:o}"),
            "host ssh-ed25519 A\n",
            mode,
        );
        let mut cfg = base.clone();
        cfg.known_hosts_file = p;
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "expected known_hosts mode {mode:o} rejected"
        );
    }

    // Disallowed OpenSSH option characters (% or whitespace) in key/known_hosts paths.
    let pct_key = write_file(dir.path(), "key%h", "keydata\n", 0o600);
    let mut cfg_pct = base.clone();
    cfg_pct.identity_file = pct_key;
    assert!(matches!(cfg_pct.validate(), Err(DeployError::Invalid)));

    let space_kh = write_file(dir.path(), "known hosts", "host ssh-ed25519 A\n", 0o644);
    let mut cfg_space = base;
    cfg_space.known_hosts_file = space_kh;
    assert!(matches!(cfg_space.validate(), Err(DeployError::Invalid)));
}

#[test]
fn all_remote_scripts_are_single_line_portable_and_valid_posix_sh() {
    for (name, script) in [
        ("PROVISION_SCRIPT", PROVISION_SCRIPT),
        ("DESTROY_SCRIPT", DESTROY_SCRIPT),
        ("LIST_SCRIPT", LIST_SCRIPT),
    ] {
        assert_single_line_portable(script, name);
        let status = Command::new("/bin/sh")
            .args(["-n", "-c", script])
            .status()
            .expect("invoke /bin/sh -n");
        assert!(status.success(), "{name} failed /bin/sh -n syntax check");
    }
}

#[tokio::test]
async fn provision_uses_hardened_ssh_flags_stdin_tar_and_never_leaks_secrets() {
    let dir = TempDir::new().unwrap();
    let runner = MockRunner::with_responses(vec![Ok(ok_output(""))]);
    let mut cfg = valid_config(dir.path()).with_runner(runner.clone());
    cfg.use_systemd_run = true;
    cfg.port = 2222;
    cfg.connect_timeout_secs = 20;

    let lease_id = Uuid::now_v7();
    let bootstrap = sample_bootstrap();
    cfg.provision(lease_id, &bootstrap).await.unwrap();

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.bin, PathBuf::from("ssh"));

    // Hardened OpenSSH flags; -n must be omitted on provision so stdin flows through.
    assert!(!call.args.contains(&"-n".to_owned()));
    let expected_pairs = [
        ("-F", "/dev/null"),
        ("-o", "BatchMode=yes"),
        ("-o", "StrictHostKeyChecking=yes"),
        (
            "-o",
            &format!("UserKnownHostsFile={}", cfg.known_hosts_file.display()),
        ),
        ("-o", "GlobalKnownHostsFile=/dev/null"),
        ("-o", "IdentitiesOnly=yes"),
        ("-o", "ForwardAgent=no"),
        ("-o", "ForwardX11=no"),
        ("-o", "ClearAllForwardings=yes"),
        ("-o", "PermitLocalCommand=no"),
        ("-o", "ControlMaster=no"),
        ("-o", "ControlPath=none"),
        ("-o", "ConnectTimeout=20"),
        ("-o", "ServerAliveInterval=15"),
        ("-o", "ServerAliveCountMax=3"),
        ("-p", "2222"),
        ("-i", &cfg.identity_file.display().to_string()),
    ];
    for (flag, val) in expected_pairs {
        assert!(
            call.args.windows(2).any(|w| w[0] == flag && w[1] == val),
            "missing ssh option pair {flag} {val} in {:?}",
            call.args
        );
    }
    assert!(call.args.contains(&"-T".to_owned()));
    assert!(
        call.args
            .windows(2)
            .any(|w| w[0] == "--" && w[1] == "mochiba_worker@worker-1.example.com")
    );

    // Secrets never appear in args or Debug output.
    let joined_args = call.args.join(" ");
    for secret in [
        bootstrap.token.as_str(),
        bootstrap.server_ca.as_str(),
        bootstrap.orchestrator_config.as_str(),
    ] {
        assert!(!joined_args.contains(secret));
        assert!(!call.debug_output.contains(secret));
    }

    // Remote command asserts key hardening steps and single-line shell portability.
    let remote_cmd = call.args.last().unwrap();
    let machine_name = Bootstrap::machine_name(lease_id);
    assert!(remote_cmd.starts_with("/bin/sh -c '"));
    assert!(remote_cmd.ends_with(&format!(
        " _ /var/lib/mochiba-ssh {machine_name} /usr/local/bin/gatehouse 1"
    )));
    assert!(remote_cmd.contains("export LC_ALL=C TZ=UTC"));
    assert!(remote_cmd.contains("--timeout-seconds 90"));
    assert!(remote_cmd.contains(r#"cd "$LEASE_DIR""#));
    assert!(remote_cmd.contains("trap cleanup EXIT; trap on_sig HUP INT TERM"));
    assert!(remote_cmd.contains(r#"rm -f "$LEASE_DIR/bootstrap/token""#));
    assert!(
        remote_cmd.contains(r#"systemd-run --user --unit="$MACHINE_NAME" --collect -p UMask=0077"#)
    );
    assert!(remote_cmd.contains("setsid"));
    assert!(remote_cmd.contains("nohup"));
    assert!(remote_cmd.contains("detached-pgrp"));
    assert!(remote_cmd.contains("/proc/$P/stat"));
    assert!(remote_cmd.contains("daemon.pid"));
    assert!(remote_cmd.contains("daemon.start"));

    // Parse stdin tar payload and assert exact 0600 entries and contents.
    let mut archive = Archive::new(call.stdin.as_slice());
    let mut files = std::collections::BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mode = entry.header().mode().unwrap();
        assert_eq!(mode, 0o600, "tar entry {path} must be 0600");
        let mut body = String::new();
        entry.read_to_string(&mut body).unwrap();
        files.insert(path, body);
    }
    assert_eq!(files.len(), 4);
    assert_eq!(files["ca.pem"], bootstrap.server_ca);
    assert_eq!(files["worker.toml"], bootstrap.orchestrator_config);
    assert_eq!(files["token"], bootstrap.token);
    assert_eq!(files["endpoint"], bootstrap.endpoint);
}

#[tokio::test]
async fn provision_rejects_secrets_in_bootstrap_and_invalid_endpoints() {
    let dir = TempDir::new().unwrap();
    let runner = MockRunner::with_responses(vec![]);
    let cfg = valid_config(dir.path()).with_runner(runner.clone());
    let lease_id = Uuid::now_v7();

    let mut key_in_cfg = sample_bootstrap();
    key_in_cfg.orchestrator_config = "BEGIN OPENSSH PRIVATE KEY".to_owned();
    assert!(matches!(
        cfg.provision(lease_id, &key_in_cfg).await,
        Err(DeployError::Invalid)
    ));

    let mut key_in_ca = sample_bootstrap();
    key_in_ca.server_ca = "BEGIN PRIVATE KEY".to_owned();
    assert!(matches!(
        cfg.provision(lease_id, &key_in_ca).await,
        Err(DeployError::Invalid)
    ));

    let mut empty_token = sample_bootstrap();
    empty_token.token = "   ".to_owned();
    assert!(matches!(
        cfg.provision(lease_id, &empty_token).await,
        Err(DeployError::Invalid)
    ));

    for bad_endpoint in [
        "http://insecure.example",
        "https://user:pass@gateway.example",
        "https://gateway.example/foo;id",
        "https://gateway.example/has space",
        "https://",
    ] {
        let mut bad = sample_bootstrap();
        bad.endpoint = bad_endpoint.to_owned();
        assert!(matches!(
            cfg.provision(lease_id, &bad).await,
            Err(DeployError::Invalid)
        ));
    }

    assert!(runner.calls().is_empty());
}

#[tokio::test]
async fn provision_failure_triggers_rollback_while_conflict_does_not() {
    let dir = TempDir::new().unwrap();
    let lease_id = Uuid::now_v7();
    let machine_name = Bootstrap::machine_name(lease_id);
    let bootstrap = sample_bootstrap();

    // Non-zero failure triggers rollback destroy.
    let fail_runner =
        MockRunner::with_responses(vec![Ok(exit_output(1, "enroll failed")), Ok(ok_output(""))]);
    let cfg_fail = valid_config(dir.path()).with_runner(fail_runner.clone());
    assert!(matches!(
        cfg_fail.provision(lease_id, &bootstrap).await,
        Err(DeployError::Unavailable)
    ));
    let calls = fail_runner.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].args.contains(&"-n".to_owned()));
    assert!(
        calls[1]
            .args
            .last()
            .unwrap()
            .ends_with(&format!(" _ /var/lib/mochiba-ssh {machine_name}"))
    );

    // Runner transport/timeout error also triggers rollback destroy.
    let timeout_runner =
        MockRunner::with_responses(vec![Err(DeployError::Unavailable), Ok(ok_output(""))]);
    let cfg_timeout = valid_config(dir.path()).with_runner(timeout_runner.clone());
    assert!(matches!(
        cfg_timeout.provision(lease_id, &bootstrap).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(timeout_runner.calls().len(), 2);

    // Exit 42 returns Conflict WITHOUT calling destroy.
    let conflict_runner = MockRunner::with_responses(vec![Ok(exit_output(42, "exists"))]);
    let cfg_conflict = valid_config(dir.path()).with_runner(conflict_runner.clone());
    assert!(matches!(
        cfg_conflict.provision(lease_id, &bootstrap).await,
        Err(DeployError::Conflict)
    ));
    assert_eq!(conflict_runner.calls().len(), 1);
}

#[tokio::test]
async fn destroy_verifies_pid_start_systemd_and_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let runner = MockRunner::with_responses(vec![Ok(ok_output("")), Ok(ok_output(""))]);
    let cfg = valid_config(dir.path()).with_runner(runner.clone());
    let lease_id = Uuid::now_v7();

    cfg.destroy(lease_id).await.unwrap();
    cfg.destroy(lease_id).await.unwrap();

    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert!(call.args.contains(&"-n".to_owned()));
        assert_eq!(call.stdin, Vec::<u8>::new());
        let remote_cmd = call.args.last().unwrap();
        assert!(remote_cmd.contains("export LC_ALL=C TZ=UTC"));
        assert!(remote_cmd.contains("ps -ww -o args="));
        assert!(remote_cmd.contains("ps -o args="));
        assert!(remote_cmd.contains("/proc/$P/stat"));
        assert!(remote_cmd.contains("ps -o lstart="));
        assert!(remote_cmd.contains("daemon.start"));
        assert!(remote_cmd.contains("lease.id"));
        assert!(remote_cmd.contains("WorkingDirectory"));
        assert!(remote_cmd.contains("ActiveState"));
        assert!(remote_cmd.contains("systemctl --user stop"));
        assert!(remote_cmd.contains("systemctl --user kill -s KILL"));
        assert!(remote_cmd.contains(r#"while [ "$I" -lt 12 ]"#));
        assert!(remote_cmd.contains("detached-pgrp"));
    }
}

#[tokio::test]
async fn list_managed_handles_empty_dir_and_deduplicates_canonical_uuids() {
    let dir = TempDir::new().unwrap();
    let id_a = Uuid::from_u128(0x0196_0000_0000_7000_8000_0000_0000_0001);
    let id_b = Uuid::from_u128(0x0196_0000_0000_7000_8000_0000_0000_0002);

    let mixed_stdout = format!(
        "\nmochiba-{id_b}\nmochiba-{id_a}.service\nmochiba-{id_b}.service\nmochiba-*\nmochiba-notauuid\nrandom-dir\n  mochiba-{id_a}  \n"
    );

    let runner = MockRunner::with_responses(vec![Ok(ok_output("")), Ok(ok_output(&mixed_stdout))]);
    let mut cfg = valid_config(dir.path()).with_runner(runner.clone());
    cfg.use_systemd_run = true;

    // Empty output (uninitialized remote_base_dir) returns empty list.
    assert_eq!(cfg.list_managed().await.unwrap(), Vec::<Uuid>::new());

    // Mixed lines are parsed, deduplicated, and sorted.
    assert_eq!(cfg.list_managed().await.unwrap(), vec![id_a, id_b]);

    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].args.contains(&"-n".to_owned()));
    let remote_cmd = calls[0].args.last().unwrap();
    assert!(remote_cmd.contains(r#"[ -L "$BASE_DIR" ]"#));
    assert!(remote_cmd.contains(r#"[ -d "$BASE_DIR" ]"#));
    assert!(
        remote_cmd.contains(
            r#"[ ! -L "$entry" ] && [ -d "$entry" ] && [ ! -L "$entry/lease.id" ] && [ -f "$entry/lease.id" ] || continue"#
        )
    );
    assert!(remote_cmd.contains("WorkingDirectory"));
    assert!(remote_cmd.ends_with(" _ /var/lib/mochiba-ssh 1"));
}

fn run_sh_with_path(
    script: &str,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    prepend_path: Option<&Path>,
) -> std::process::Output {
    use std::io::Write;

    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", script, "_"]).args(args);
    if let Some(dir) = prepend_path {
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let mut joined = dir.as_os_str().to_os_string();
        joined.push(":");
        joined.push(existing);
        cmd.env("PATH", joined);
    }
    cmd.stdin(if stdin_bytes.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    })
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(bytes) = stdin_bytes {
        child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn run_sh(script: &str, args: &[&str], stdin_bytes: Option<&[u8]>) -> std::process::Output {
    run_sh_with_path(script, args, stdin_bytes, None)
}

fn write_exec_script(path: &Path, body: &str) {
    // Write in a short-lived child so no thread in this test process ever holds a writable FD
    // across a sibling fork(), preventing Linux ETXTBSY flakes during parallel cargo test runs.
    let out = run_sh(
        r#"set -eu; cat > "$1"; chmod 0755 "$1""#,
        &[path.to_str().unwrap()],
        Some(body.as_bytes()),
    );
    assert!(
        out.status.success(),
        "write_exec_script failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn is_pid_alive(pid: &str) -> bool {
    // Treat unreaped zombies (state Z/X, e.g. under a non-reaping container PID 1) as dead.
    Command::new("/bin/sh")
        .args([
            "-c",
            r#"kill -0 "$1" 2>/dev/null || exit 1; if [ -r "/proc/$1/stat" ]; then STAT=$(cat "/proc/$1/stat" 2>/dev/null || true); REST=${STAT##*) }; case "$REST" in ""|Z*|X*) exit 1 ;; esac; fi; exit 0"#,
            "_",
            pid,
        ])
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn posix_scripts_execute_provision_list_conflict_and_destroy_end_to_end_locally() {
    let dir = TempDir::new().unwrap();
    let base_dir = dir.path().join("leases");
    let base_str = base_dir.to_str().unwrap();
    let fake_gatehouse = dir.path().join("fake-gatehouse");
    let fake_str = fake_gatehouse.to_str().unwrap();
    write_exec_script(
        &fake_gatehouse,
        "#!/bin/sh\nset -eu\nif [ \"$2\" = \"enroll\" ]; then\n  shift 2\n  while [ $# -gt 0 ]; do\n    if [ \"$1\" = \"--identity-dir\" ]; then\n      echo ok > \"$2/identity.json\"\n      exit 0\n    fi\n    shift\n  done\n  exit 1\nfi\nif [ \"$2\" = \"daemon\" ]; then\n  sleep 30 &\n  CHILD=$!\n  trap 'kill \"$CHILD\" 2>/dev/null || true; exit 0' TERM INT\n  wait \"$CHILD\"\n  exit 0\nfi\nexit 1\n",
    );

    let lease_id = Uuid::now_v7();
    let machine_name = Bootstrap::machine_name(lease_id);
    let payload = crate::payload::pack_bootstrap_tar(&sample_bootstrap()).unwrap();

    let list_empty = run_sh(LIST_SCRIPT, &[base_str, "0"], None);
    assert!(list_empty.status.success());
    assert_eq!(list_empty.stdout, Vec::<u8>::new());

    let prov_out = run_sh(
        PROVISION_SCRIPT,
        &[base_str, &machine_name, fake_str, "0"],
        Some(&payload),
    );
    assert!(
        prov_out.status.success(),
        "provision failed: {}",
        String::from_utf8_lossy(&prov_out.stderr)
    );

    let lease_dir = base_dir.join(&machine_name);
    assert!(lease_dir.join("identity/identity.json").is_file());
    assert!(!lease_dir.join("bootstrap/token").exists());
    assert_eq!(
        fs::read_to_string(lease_dir.join("lease.id"))
            .unwrap()
            .trim(),
        machine_name
    );
    let mode = fs::read_to_string(lease_dir.join("daemon.mode")).unwrap();
    assert!(matches!(mode.trim(), "detached" | "detached-pgrp"));
    let start_stamp = fs::read_to_string(lease_dir.join("daemon.start")).unwrap();
    #[cfg(target_os = "linux")]
    assert!(start_stamp.trim().starts_with("proc:"));
    let pid = fs::read_to_string(lease_dir.join("daemon.pid"))
        .unwrap()
        .trim()
        .to_owned();
    assert!(is_pid_alive(&pid), "daemon pid {pid} should be alive");

    // Duplicate provision exits 42 (Conflict) without disturbing the existing lease.
    let conflict = run_sh(
        PROVISION_SCRIPT,
        &[base_str, &machine_name, fake_str, "0"],
        None,
    );
    assert_eq!(conflict.status.code(), Some(42));
    assert!(lease_dir.exists());

    let list_active = run_sh(LIST_SCRIPT, &[base_str, "0"], None);
    assert!(list_active.status.success());
    assert_eq!(
        String::from_utf8_lossy(&list_active.stdout).trim(),
        machine_name
    );

    // Destroy terminates verified PID and removes lease_dir; second destroy is idempotent.
    for _ in 0..2 {
        let destroy = run_sh(DESTROY_SCRIPT, &[base_str, &machine_name], None);
        assert!(
            destroy.status.success(),
            "destroy failed: {}",
            String::from_utf8_lossy(&destroy.stderr)
        );
    }
    assert!(!lease_dir.exists());
    assert!(!is_pid_alive(&pid), "daemon pid {pid} should be dead");

    let list_after = run_sh(LIST_SCRIPT, &[base_str, "0"], None);
    assert!(list_after.status.success());
    assert_eq!(list_after.stdout, Vec::<u8>::new());
}

#[test]
fn posix_scripts_refuse_untagged_dirs_symlinks_and_non_conflict_mkdir_errors() {
    let dir = TempDir::new().unwrap();
    let base_dir = dir.path().join("leases");
    fs::create_dir(&base_dir).unwrap();
    let base_str = base_dir.to_str().unwrap();

    // 1. Pre-existing non-empty untagged dir is ignored by list and refused by destroy.
    let untagged = Bootstrap::machine_name(Uuid::now_v7());
    let untagged_dir = base_dir.join(&untagged);
    fs::create_dir(&untagged_dir).unwrap();
    fs::write(untagged_dir.join("keep.txt"), "do not delete").unwrap();

    let listed = run_sh(LIST_SCRIPT, &[base_str, "0"], None);
    assert!(listed.status.success());
    assert_eq!(listed.stdout, Vec::<u8>::new());

    let destroy_untagged = run_sh(DESTROY_SCRIPT, &[base_str, &untagged], None);
    assert_eq!(destroy_untagged.status.code(), Some(3));
    assert!(untagged_dir.join("keep.txt").is_file());

    // 2. Empty untagged dir (interrupted before lease.id) is safely removed via rmdir.
    let empty_name = Bootstrap::machine_name(Uuid::now_v7());
    let empty_dir = base_dir.join(&empty_name);
    fs::create_dir(&empty_dir).unwrap();
    let destroy_empty = run_sh(DESTROY_SCRIPT, &[base_str, &empty_name], None);
    assert!(destroy_empty.status.success());
    assert!(!empty_dir.exists());

    // 3. Symlink lease.id is ignored by list and refused (exit 2) by destroy.
    let sym_name = Bootstrap::machine_name(Uuid::now_v7());
    let sym_dir = base_dir.join(&sym_name);
    fs::create_dir(&sym_dir).unwrap();
    let target = dir.path().join("real_lease_id");
    fs::write(&target, format!("{sym_name}\n")).unwrap();
    symlink(&target, sym_dir.join("lease.id")).unwrap();
    assert_eq!(
        run_sh(LIST_SCRIPT, &[base_str, "0"], None).stdout,
        Vec::<u8>::new()
    );
    assert_eq!(
        run_sh(DESTROY_SCRIPT, &[base_str, &sym_name], None)
            .status
            .code(),
        Some(2)
    );
    assert!(sym_dir.exists());

    // 4. Symlink LEASE_DIR during provision exits 2 (Unavailable), not 42 (Conflict).
    let link_name = Bootstrap::machine_name(Uuid::now_v7());
    symlink(&target, base_dir.join(&link_name)).unwrap();
    let prov_sym = run_sh(
        PROVISION_SCRIPT,
        &[base_str, &link_name, "/bin/true", "0"],
        None,
    );
    assert_eq!(prov_sym.status.code(), Some(2));

    // 5. Unwritable parent causes mkdir failure to exit 1 (Unavailable), not 42 (Conflict).
    let ro_parent = dir.path().join("ro_parent");
    fs::create_dir(&ro_parent).unwrap();
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o500)).unwrap();
    let ro_base = ro_parent.join("leases");
    let fresh_name = Bootstrap::machine_name(Uuid::now_v7());
    let prov_ro = run_sh(
        PROVISION_SCRIPT,
        &[ro_base.to_str().unwrap(), &fresh_name, "/bin/true", "0"],
        None,
    );
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(prov_ro.status.code(), Some(1));
}

#[test]
fn posix_scripts_scope_systemd_units_and_fail_closed_on_bus_or_mismatch() {
    let dir = TempDir::new().unwrap();
    let bin_dir = dir.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let base_a = dir.path().join("pool-a");
    let base_b = dir.path().join("pool-b");
    fs::create_dir(&base_a).unwrap();
    fs::create_dir(&base_b).unwrap();

    let id_a = Bootstrap::machine_name(Uuid::now_v7());
    let id_b = Bootstrap::machine_name(Uuid::now_v7());
    let state_file = dir.path().join("unit_state");
    let mode_file = dir.path().join("systemctl_mode");
    fs::write(&state_file, "active").unwrap();
    fs::write(&mode_file, "ok").unwrap();

    let fake_systemctl = bin_dir.join("systemctl");
    write_exec_script(
        &fake_systemctl,
        &format!(
            "#!/bin/sh\nset -eu\nMODE=$(cat '{}')\nif [ \"$MODE\" = \"bus-fail\" ]; then exit 1; fi\nshift\nCMD=\"$1\"; shift\ncase \"$CMD\" in\n  list-units) echo '{id_a}.service loaded active running'; echo '{id_b}.service loaded active running' ;;\n  show)\n    PROP=\"$2\"; UNIT=\"$4\"\n    case \"$PROP\" in\n      WorkingDirectory)\n        if [ \"$UNIT\" = '{id_a}.service' ]; then echo '{}/{id_a}'; else echo '{}/{id_b}'; fi ;;\n      LoadState) echo loaded ;;\n      ActiveState) cat '{}' ;;\n    esac ;;\n  stop) echo deactivating > '{}' ;;\n  kill) echo inactive > '{}' ;;\n  reset-failed) : ;;\nesac\n",
            mode_file.display(),
            base_a.display(),
            base_b.display(),
            state_file.display(),
            state_file.display(),
            state_file.display(),
        ),
    );

    // 1. LIST_SCRIPT returns only id_a for pool-a (excludes id_b from pool-b).
    let listed = run_sh_with_path(
        LIST_SCRIPT,
        &[base_a.to_str().unwrap(), "1"],
        None,
        Some(&bin_dir),
    );
    assert!(listed.status.success());
    assert_eq!(String::from_utf8_lossy(&listed.stdout).trim(), id_a);

    // Create systemd-user lease dir for id_a under pool-a.
    let lease_a = base_a.join(&id_a);
    fs::create_dir(&lease_a).unwrap();
    fs::write(lease_a.join("lease.id"), format!("{id_a}\n")).unwrap();
    fs::write(lease_a.join("daemon.mode"), "systemd-user\n").unwrap();

    // 2. When D-Bus fails, DESTROY_SCRIPT exits 4 and preserves lease_a.
    fs::write(&mode_file, "bus-fail").unwrap();
    let destroy_bus_fail = run_sh_with_path(
        DESTROY_SCRIPT,
        &[base_a.to_str().unwrap(), &id_a],
        None,
        Some(&bin_dir),
    );
    assert_eq!(destroy_bus_fail.status.code(), Some(4));
    assert!(lease_a.exists());

    // 3. When stop leaves unit deactivating, destroy escalates to KILL -> inactive and removes dir.
    fs::write(&mode_file, "ok").unwrap();
    let destroy_ok = run_sh_with_path(
        DESTROY_SCRIPT,
        &[base_a.to_str().unwrap(), &id_a],
        None,
        Some(&bin_dir),
    );
    assert!(destroy_ok.status.success());
    assert!(!lease_a.exists());
    assert_eq!(fs::read_to_string(&state_file).unwrap().trim(), "inactive");

    // 4. Attempting to destroy id_b from pool-a fails (WorkingDirectory mismatch) if tagged.
    let foreign_dir = base_a.join(&id_b);
    fs::create_dir(&foreign_dir).unwrap();
    fs::write(foreign_dir.join("lease.id"), format!("{id_b}\n")).unwrap();
    fs::write(foreign_dir.join("daemon.mode"), "systemd-user\n").unwrap();
    let destroy_foreign = run_sh_with_path(
        DESTROY_SCRIPT,
        &[base_a.to_str().unwrap(), &id_b],
        None,
        Some(&bin_dir),
    );
    assert_eq!(destroy_foreign.status.code(), Some(3));
    assert!(foreign_dir.exists());
}

#[tokio::test]
async fn tokio_ssh_runner_covers_stdin_broken_pipe_output_cap_env_scrub_and_timeout() {
    use std::time::Duration;
    use zeroize::Zeroizing;

    use crate::runner::{MAX_OUTPUT_BYTES, TokioSshRunner};

    let dir = TempDir::new().unwrap();
    let mock_ssh = dir.path().join("mock-ssh");
    write_exec_script(
        &mock_ssh,
        "#!/bin/sh\nset -eu\nCASE=\"$1\"\ncase \"$CASE\" in\n  echo-stdin) cat ;;\n  early-42) exit 42 ;;\n  big-out) dd if=/dev/zero bs=1024 count=320 2>/dev/null | tr '\\0' 'x' ;;\n  env-check) printf 'AUTH=%s PID=%s ASK=%s DISP=%s LC=%s' \"${SSH_AUTH_SOCK:-}\" \"${SSH_AGENT_PID:-}\" \"${SSH_ASKPASS:-}\" \"${DISPLAY:-}\" \"${LC_ALL:-}\" ;;\n  sleep-hang) exec sleep 30 ;;\nesac\n",
    );

    let runner = TokioSshRunner;

    // 1. Stdin streaming reaches child and returns stdout.
    let out = runner
        .run(SshInvocation {
            bin: mock_ssh.clone(),
            args: vec!["echo-stdin".to_owned()],
            stdin: Zeroizing::new(b"secret-payload-bytes".to_vec()),
            timeout: Duration::from_secs(5),
        })
        .await
        .unwrap();
    assert_eq!(out.status_code, Some(0));
    assert_eq!(out.stdout, b"secret-payload-bytes");

    // 2. Early exit 42 with large stdin handles BrokenPipe cleanly and surfaces status 42.
    let out_42 = runner
        .run(SshInvocation {
            bin: mock_ssh.clone(),
            args: vec!["early-42".to_owned()],
            stdin: Zeroizing::new(vec![b'A'; 256 * 1024]),
            timeout: Duration::from_secs(5),
        })
        .await
        .unwrap();
    assert_eq!(out_42.status_code, Some(42));

    // 3. Output exceeding 256 KiB is capped cleanly without hanging.
    let out_big = runner
        .run(SshInvocation {
            bin: mock_ssh.clone(),
            args: vec!["big-out".to_owned()],
            stdin: Zeroizing::new(Vec::new()),
            timeout: Duration::from_secs(5),
        })
        .await
        .unwrap();
    assert_eq!(out_big.status_code, Some(0));
    assert_eq!(out_big.stdout.len(), MAX_OUTPUT_BYTES);

    // 4. Environment scrubbing removes SSH_AUTH_SOCK/PID/ASKPASS/DISPLAY and sets LC_ALL=C.
    let out_env = runner
        .run(SshInvocation {
            bin: mock_ssh.clone(),
            args: vec!["env-check".to_owned()],
            stdin: Zeroizing::new(Vec::new()),
            timeout: Duration::from_secs(5),
        })
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out_env.stdout),
        "AUTH= PID= ASK= DISP= LC=C"
    );

    // 5. Timeout cancels hanging child via kill_on_drop and returns Unavailable.
    let timed_out = runner
        .run(SshInvocation {
            bin: mock_ssh,
            args: vec!["sleep-hang".to_owned()],
            stdin: Zeroizing::new(Vec::new()),
            timeout: Duration::from_millis(150),
        })
        .await;
    assert!(matches!(timed_out, Err(DeployError::Unavailable)));
}
