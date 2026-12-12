use super::{diagnostics, model::Result, process::Process};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs::{self, File},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub struct Fixture {
    pub origin: String,
    pub webdriver: String,
    pub workspace: PathBuf,
    pub output: PathBuf,
    pub root: PathBuf,
    pub editor: bool,
    pub processes: Vec<Process>,
    directory: tempfile::TempDir,
}

pub fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl Fixture {
    pub async fn start(purpose: super::journeys::Journey) -> Result<Self> {
        with_free_ports(|| Self::start_once(purpose)).await
    }

    #[allow(unsafe_code)]
    async fn start_once(purpose: super::journeys::Journey) -> Result<Self> {
        if unsafe { libc::geteuid() } == 0 {
            return Err("browser fixtures require an unprivileged test process".into());
        }
        let root = repository().canonicalize()?;
        let public = root.join("dist");
        if !public.join("index.html").is_file() {
            return Err("browser assets missing: run just cargo-ui-build".into());
        }
        let driver = std::env::var("CHROMEDRIVER")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "chromedriver".into());
        let directory = tempfile::Builder::new()
            .prefix("gatehouse-browser-")
            .tempdir()?;
        let path = directory.path();
        let mut startup = diagnostics::Startup::new(path);
        let workspace = path.join("workspace");
        fs::create_dir(&workspace)?;
        fs::write(workspace.join("hello.txt"), "Workspace fixture contents\n")?;
        let mocks = path.join("mocks");
        fs::create_dir(&mocks)?;
        // The mock provider picks its protocol from the name it runs under.
        for name in ["claude", "codex", "opencode"] {
            fs::copy(
                env!("CARGO_BIN_EXE_gatehouse-mock-provider"),
                mocks.join(name),
            )?;
            fs::set_permissions(mocks.join(name), fs::Permissions::from_mode(0o700))?;
        }
        let [http, grpc, driver_port, editor_port] = ports()?;
        let origin = format!("http://localhost:{http}");
        let log = File::create(path.join("server.log"))?;
        let mut server = Command::new(env!("CARGO_BIN_EXE_gatehouse"));
        environment(&mut server, path, &log)?;
        server.args([
            "server",
            "dev",
            "--editor-address",
            &format!("127.0.0.1:{editor_port}"),
            "--editor-origin",
            &format!("http://localhost:{editor_port}"),
            "--preview-address",
            "127.0.0.1:0",
            "--address",
            &format!("127.0.0.1:{http}"),
            "--grpc-address",
            &format!("127.0.0.1:{grpc}"),
            "--browser-origin",
            &origin,
        ]);
        server
            .arg("--data-dir")
            .arg(path.join("state"))
            .arg("--workspace")
            .arg(&workspace)
            .arg("--public-dir")
            .arg(public)
            .arg("--remote-worker-dir")
            .arg(path.join("bootstrap"))
            .arg("--worker-endpoint")
            .arg(format!("https://localhost:{grpc}"));
        let sources = path.join("secret-sources.toml");
        fs::write(
            &sources,
            "[sources.subscription]
provider='one_password'
executable='/usr/bin/false'
token_file='/unconfigured'
reference='op://Test/Subscription/login'
",
        )?;
        server
            .env("MOCHIBA_SECRET_PROVIDERS", sources)
            .env("GATEHOUSE_DEV_USERNAME", "browser-test")
            .env("GATEHOUSE_DEV_PASSWORD", "browser-fixture-password-123")
            .env("GATEHOUSE_ORCH_CLAUDE_EXECUTABLE", mocks.join("claude"))
            .env("GATEHOUSE_ORCH_CODEX_ENABLED", "true")
            .env("GATEHOUSE_ORCH_OPENCODE_ENABLED", "true")
            .env("GATEHOUSE_ORCH_CODEX_EXECUTABLE", mocks.join("codex"))
            .env("GATEHOUSE_ORCH_OPENCODE_EXECUTABLE", mocks.join("opencode"));
        let editor = std::env::var("MOCHIBA_BROWSER_EDITOR_EXECUTABLE")
            .ok()
            .filter(|value| !value.is_empty());
        if let Some(executable) = &editor {
            server.env("GATEHOUSE_EDITOR_EXECUTABLE", executable);
        }
        let mut processes = vec![Process::start(&mut server)?];
        let mut worker = Command::new(env!("CARGO_BIN_EXE_gatehouse"));
        environment(&mut worker, path, &log)?;
        worker
            .args(["orch", "dev-worker"])
            .arg("--bootstrap-dir")
            .arg(path.join("bootstrap"))
            .arg("--data-dir")
            .arg(path.join("worker"))
            .arg("--workspace")
            .arg(&workspace);
        worker
            .env("GATEHOUSE_ORCH_CLAUDE_EXECUTABLE", mocks.join("claude"))
            .env("GATEHOUSE_ORCH_CODEX_ENABLED", "true")
            .env("GATEHOUSE_ORCH_OPENCODE_ENABLED", "true")
            .env("GATEHOUSE_ORCH_CODEX_EXECUTABLE", mocks.join("codex"))
            .env("GATEHOUSE_ORCH_OPENCODE_EXECUTABLE", mocks.join("opencode"));
        if let Some(executable) = &editor {
            worker.env("GATEHOUSE_EDITOR_EXECUTABLE", executable);
        }
        processes.push(Process::start(&mut worker)?);
        let mut browser = Command::new(driver);
        environment(&mut browser, path, &File::create(path.join("driver.log"))?)?;
        browser
            .arg(format!("--port={driver_port}"))
            .arg("--verbose")
            .env("CHROME_LOG_FILE", path.join("chrome.log"));
        processes.push(Process::start(&mut browser)?);
        let output = std::env::var_os("MOCHIBA_BROWSER_OUTPUT")
            .filter(|value| !value.is_empty())
            .map_or_else(
                || path.join("captures"),
                |value| PathBuf::from(value).join(purpose.capture_name()),
            );
        fs::create_dir_all(&output)?;
        startup.finish();
        let mut fixture = Self {
            origin,
            webdriver: format!("http://127.0.0.1:{driver_port}"),
            workspace,
            output,
            root,
            editor: editor.is_some(),
            processes,
            directory,
        };
        if let Err(error) = fixture.ensure_ready().await {
            let logs = fixture.logs();
            eprintln!("browser readiness failed:{logs}");
            if let Err(cleanup) = fixture.close() {
                eprintln!("browser startup cleanup: {cleanup}");
            }
            return Err(port_conflict(error, &logs));
        }
        Ok(fixture)
    }

    async fn ensure_ready(&mut self) -> Result {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            for (index, process) in self.processes.iter_mut().enumerate() {
                process.ensure_running(["server", "worker", "chromedriver"][index])?;
            }
            if client
                .get(format!("{}/health", self.origin))
                .send()
                .await
                .is_ok_and(|response| response.status() == reqwest::StatusCode::OK)
                && client
                    .get(format!("{}/status", self.webdriver))
                    .send()
                    .await
                    .is_ok_and(|response| response.status() == reqwest::StatusCode::OK)
            {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("browser fixture services did not become ready".into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    pub fn profile(&self) -> PathBuf {
        self.directory.path().join("chrome-profile")
    }

    pub fn logs(&self) -> String {
        diagnostics::logs(self.directory.path())
    }
    pub fn close(&mut self) -> Result {
        let mut errors = Vec::new();
        for process in self.processes.iter_mut().rev() {
            if let Err(error) = process.stop() {
                errors.push(error.to_string());
            }
        }
        self.processes.clear();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; ").into())
        }
    }
}
const PORT_CONFLICT: &str = "a fixture port was taken before its process bound it";

// CI jobs share one loopback, so a picked port can be lost before the child binds it. Picks come
// from outside the kernel's ephemeral range and stay bound together until all N are distinct.
pub(super) fn ports<const N: usize>() -> Result<[u16; N]> {
    let range = fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap_or_default();
    let mut bounds = range
        .split_whitespace()
        .filter_map(|value| value.parse::<u16>().ok());
    let (low, high) = (
        bounds.next().unwrap_or(32768),
        bounds.next().unwrap_or(60999),
    );
    let mut reserved = Vec::with_capacity(N);
    let mut chosen = [0_u16; N];
    if low >= 4096 || high < 61440 {
        let (floor, ceiling) = if low >= 4096 {
            (low / 2, low)
        } else {
            (high + 1, u16::MAX)
        };
        for slot in &mut chosen {
            let listener = (0..64)
                .find_map(|_| {
                    let offset = uuid::Uuid::now_v7().as_u128() % u128::from(ceiling - floor);
                    let candidate = floor + u16::try_from(offset).ok()?;
                    TcpListener::bind(("127.0.0.1", candidate)).ok()
                })
                .ok_or("no free loopback port outside the ephemeral range")?;
            *slot = listener.local_addr()?.port();
            reserved.push(listener);
        }
    } else {
        for slot in &mut chosen {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            *slot = listener.local_addr()?.port();
            reserved.push(listener);
        }
    }
    drop(reserved);
    Ok(chosen)
}

// Marks a startup failure as a lost port when a child's log reports it, so the caller retries.
pub(super) fn port_conflict(
    error: Box<dyn std::error::Error + Send + Sync>,
    logs: &str,
) -> Box<dyn std::error::Error + Send + Sync> {
    if logs.contains("Address already in use") {
        format!("{error}: {PORT_CONFLICT}").into()
    } else {
        error
    }
}

// Starts again with new ports, at most three times, when another process took a picked one.
pub(super) async fn with_free_ports<T, F>(mut start: impl FnMut() -> F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 1;
    loop {
        match start().await {
            Err(error) if attempt < 3 && error.to_string().contains(PORT_CONFLICT) => {
                eprintln!("browser fixture attempt {attempt}: {error}; retrying");
                attempt += 1;
            }
            result => return result,
        }
    }
}
pub(super) fn environment(command: &mut Command, root: &Path, log: &File) -> Result {
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("LANG", "C.UTF-8")
        .env("TMPDIR", root)
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log.try_clone()?));
    Ok(())
}
