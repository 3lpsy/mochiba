//! The candidate server: started from its exact path with a cleared environment (only `TMPDIR`
//! and text logging), minimal SQLite inputs, and a read-only empty working directory.
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::Outcome;
use crate::http::Http;

/// Fixed `UUIDv7` for the initial administrator account in the ephemeral test database.
pub const BOOTSTRAP_ACTOR: &str = "01960000-0000-7000-8000-000000000001";
const BOOTSTRAP_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const READY_WITHIN: Duration = Duration::from_secs(20);
const STOP_WITHIN: Duration = Duration::from_secs(15);

/// Minimal UI fixture served when testing the binary alone without the packaged web bundle.
const FIXTURE_HTML: &str = "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"UTF-8\">\
<title>Mochiba</title><link rel=\"stylesheet\" href=\"/app.css\"></head>\
<body><div id=\"main\"></div></body></html>\n";
const FIXTURE_CSS: &str = "body { margin: 0; }\n";

pub struct Server {
    child: Child,
    // Reaping frees the numeric ID for reuse, so the group kill is disarmed once reaped.
    group: Option<Pid>,
    pub base: String,
    pub data_dir: PathBuf,
    pub working_dir: PathBuf,
    pub state_dir: PathBuf,
    pub is_image_bundle: bool,
    log: PathBuf,
}

/// Ephemeral SQLite URL for a database file inside the private data directory.
pub fn database_url(data_dir: &Path) -> Outcome<String> {
    let db = data_dir.join("gatehouse.db");
    let db = db.to_str().ok_or("the data directory is not UTF-8")?;
    Ok(format!("sqlite://{db}?mode=rwc"))
}

fn free_port_pair() -> Outcome<(u16, u16)> {
    let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("cannot choose an HTTP loopback port: {e}"))?;
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("cannot choose a gRPC loopback port: {e}"))?;
    let http_port = first
        .local_addr()
        .map_err(|e| format!("cannot read HTTP loopback port: {e}"))?
        .port();
    let grpc_port = second
        .local_addr()
        .map_err(|e| format!("cannot read gRPC loopback port: {e}"))?
        .port();
    Ok((http_port, grpc_port))
}

fn directory(path: &Path, mode: u32) -> Outcome {
    DirBuilder::new()
        .mode(mode)
        .create(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> Outcome {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn set_mode(path: &Path, mode: u32) -> Outcome {
    std::fs::set_permissions(path, Permissions::from_mode(mode))
        .map_err(|e| format!("cannot set permissions on {}: {e}", path.display()))
}

/// Restores write bits on read-only harness directories so `remove_dir_all` can clean up.
pub fn restore_writable_state(state: &Path) {
    for name in ["cwd", "secrets", "public"] {
        let path = state.join(name);
        if path.is_dir() {
            let _ = std::fs::set_permissions(&path, Permissions::from_mode(0o700));
        }
    }
}

impl Server {
    /// Starts `gatehouse server run` on loopback with minimal SQLite inputs and cleared env.
    pub fn start(executable: &Path, state: &Path, image_web_dir: Option<&Path>) -> Outcome<Self> {
        Self::start_with_database_url(executable, state, image_web_dir, None)
    }

    /// Starts `gatehouse server run` on loopback with an optional explicit database URL override.
    pub fn start_with_database_url(
        executable: &Path,
        state: &Path,
        image_web_dir: Option<&Path>,
        database_url_override: Option<&str>,
    ) -> Outcome<Self> {
        let data_dir = state.join("data");
        let tmp_dir = state.join("tmp");
        let working_dir = state.join("cwd");
        let secrets_dir = state.join("secrets");
        directory(&data_dir, 0o700)?;
        directory(&tmp_dir, 0o700)?;
        directory(&working_dir, 0o500)?;
        directory(&secrets_dir, 0o700)?;

        let db_url_file = secrets_dir.join("database-url");
        let token_file = secrets_dir.join("bootstrap-token");
        let cert_file = secrets_dir.join("server.pem");
        let key_file = secrets_dir.join("server.key");
        let resolved_db_url = match database_url_override {
            Some(url) => url.to_owned(),
            None => database_url(&data_dir)?,
        };
        write_private(&db_url_file, resolved_db_url.as_bytes())?;
        write_private(&token_file, BOOTSTRAP_TOKEN.as_bytes())?;
        let tls = rcgen::generate_simple_self_signed(vec!["localhost".into()])
            .map_err(|e| format!("cannot generate ephemeral TLS certificate: {e}"))?;
        write_private(&cert_file, tls.cert.pem().as_bytes())?;
        write_private(&key_file, tls.signing_key.serialize_pem().as_bytes())?;
        set_mode(&secrets_dir, 0o500)?;

        let (public_dir, is_image_bundle) = if let Some(web_dir) = image_web_dir {
            (web_dir.to_path_buf(), true)
        } else {
            let public = state.join("public");
            directory(&public, 0o700)?;
            write_private(&public.join("index.html"), FIXTURE_HTML.as_bytes())?;
            write_private(&public.join("app.css"), FIXTURE_CSS.as_bytes())?;
            set_mode(&public, 0o500)?;
            (public, false)
        };

        let (http_port, grpc_port) = free_port_pair()?;
        let log = state.join("server.log");
        let out = OpenOptions::new()
            .create_new(true)
            .append(true)
            .mode(0o600)
            .open(&log)
            .map_err(|e| format!("cannot create the server log: {e}"))?;
        let err = File::try_clone(&out).map_err(|e| format!("cannot share the server log: {e}"))?;

        let child = Command::new(executable)
            .env_clear()
            .env("TMPDIR", &tmp_dir)
            .env("GATEHOUSE_LOG_FORMAT", "text")
            .args(["server", "run"])
            .arg("--database-url-file")
            .arg(&db_url_file)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--bootstrap-actor")
            .arg(BOOTSTRAP_ACTOR)
            .arg("--bootstrap-token-file")
            .arg(&token_file)
            .arg("--tls-certificate")
            .arg(&cert_file)
            .arg("--tls-private-key")
            .arg(&key_file)
            .arg("--http-address")
            .arg(format!("127.0.0.1:{http_port}"))
            .arg("--grpc-address")
            .arg(format!("127.0.0.1:{grpc_port}"))
            .arg("--public-dir")
            .arg(&public_dir)
            .current_dir(&working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot start the candidate: {e}"))?;
        let group = i32::try_from(child.id()).ok().map(Pid::from_raw);
        Ok(Self {
            child,
            group,
            base: format!("http://127.0.0.1:{http_port}"),
            data_dir,
            working_dir,
            state_dir: state.to_path_buf(),
            is_image_bundle,
            log,
        })
    }

    /// Waits until `/ready` answers 200, failing early if the process exits.
    pub async fn ready(&mut self, http: &Http) -> Outcome {
        let deadline = Instant::now() + READY_WITHIN;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.group = None;
                return Err(format!("the candidate exited before readiness: {status}"));
            }
            if http
                .get("/ready")
                .await
                .is_ok_and(|reply| reply.status == 200)
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("the candidate did not become ready within 20 seconds".into())
    }

    /// The last 4 KiB the server logged, for a failure message.
    pub fn log_tail(&self) -> String {
        let bytes = std::fs::read(&self.log).unwrap_or_default();
        String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(4096)..]).into_owned()
    }

    async fn exit_within(&mut self, limit: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Some(status);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }

    /// SIGTERM, as a container runtime stops it, then a clean exit within 15 seconds.
    pub async fn stop(&mut self) -> Outcome {
        let Some(group) = self.group.take() else {
            return Err("the candidate already exited".into());
        };
        killpg(group, Signal::SIGTERM).map_err(|e| format!("cannot signal the candidate: {e}"))?;
        match self.exit_within(STOP_WITHIN).await {
            Some(status) if status.success() => Ok(()),
            Some(status) => Err(format!("the candidate stopped uncleanly: {status}")),
            None => {
                let _ = killpg(group, Signal::SIGKILL);
                let _ = self.child.wait();
                Err("the candidate ignored SIGTERM for 15 seconds".into())
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(group) = self.group.take() {
            let _ = killpg(group, Signal::SIGKILL);
            let _ = self.child.wait();
        }
    }
}
