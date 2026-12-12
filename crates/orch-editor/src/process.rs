use orch_runtime::RuntimeIdentity;
use std::os::unix::fs::PermissionsExt;
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    net::UnixStream,
    process::{Child, Command},
};

pub struct Editor {
    child: Child,
    group: Option<i32>,
    readers: Vec<tokio::task::JoinHandle<()>>,
    socket: PathBuf,
    _home: tempfile::TempDir,
}

impl Editor {
    pub async fn launch(workspace: &Path, identity: &RuntimeIdentity) -> io::Result<Self> {
        let executable =
            std::env::var("GATEHOUSE_EDITOR_EXECUTABLE").unwrap_or_else(|_| "code-server".into());
        Self::launch_with(&executable, workspace, identity).await
    }

    pub(crate) async fn launch_with(
        executable: &str,
        workspace: &Path,
        identity: &RuntimeIdentity,
    ) -> io::Result<Self> {
        if !workspace.is_absolute() || !workspace.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "editor workspace must be an absolute directory",
            ));
        }
        // Shared-user development is explicit. Dedicated-user runtimes need their own editor adapter.
        if !matches!(identity, RuntimeIdentity::Current) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "editor runtime identity is unsupported",
            ));
        }
        let home = tempfile::Builder::new()
            .prefix("mochiba-editor-")
            .tempdir()?;
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket = home.path().join("editor.sock");
        let settings = home.path().join("data/User");
        std::fs::create_dir_all(&settings)?;
        std::fs::write(settings.join("settings.json"), br#"{"workbench.colorTheme":"Default Dark Modern","workbench.startupEditor":"none","workbench.secondarySideBar.defaultVisibility":"hidden","telemetry.telemetryLevel":"off","chat.disableAIFeatures":true,"security.workspace.trust.enabled":true}"#)?;
        let mut command = Command::new(executable);
        command
            .args([
                "--auth",
                "none",
                "--disable-telemetry",
                "--disable-update-check",
                "--disable-proxy",
                "--socket",
            ])
            .arg(&socket)
            .arg("--user-data-dir")
            .arg(home.path().join("data"))
            .arg("--extensions-dir")
            .arg(home.path().join("extensions"))
            .arg(workspace)
            .current_dir(workspace)
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("VSCODE_SKIP_BUILTIN_EXTENSIONS", "GitHub.copilot-chat")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        let mut child = command.spawn().inspect_err(|error| {
            tracing::warn!(reason="spawn_failed",kind=?error.kind(),"workspace editor startup failed");
        })?;
        let group = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .ok_or_else(|| io::Error::other("editor process has no ID"))?;
        let diagnostic = std::sync::Arc::new(std::sync::Mutex::new("no_diagnostic"));
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            readers.push(tokio::spawn(crate::diagnostics::drain(
                stdout,
                diagnostic.clone(),
            )));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(tokio::spawn(crate::diagnostics::drain(
                stderr,
                diagnostic.clone(),
            )));
        }
        let mut editor = Self {
            child,
            group: Some(group),
            readers,
            socket,
            _home: home,
        };
        for _ in 0..300 {
            if let Some(status) = editor.child.try_wait()? {
                let reason = diagnostic.lock().map_or("diagnostic_unavailable", |d| *d);
                tracing::warn!(reason,exit_code=?status.code(),"workspace editor exited during startup");
                return Err(io::Error::other(format!(
                    "workspace editor exited during startup: {reason}"
                )));
            }
            if UnixStream::connect(&editor.socket).await.is_ok() {
                return Ok(editor);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tracing::warn!(
            reason = "startup_timeout",
            "workspace editor startup failed"
        );
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "workspace editor did not start",
        ))
    }

    pub fn is_running(&mut self) -> io::Result<bool> {
        self.child.try_wait().map(|status| status.is_none())
    }

    pub async fn connect(&mut self) -> io::Result<UnixStream> {
        if !self.is_running()? {
            self.kill_group();
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "workspace editor stopped",
            ));
        }
        UnixStream::connect(&self.socket).await
    }

    pub async fn close(&mut self) -> io::Result<()> {
        self.kill_group();
        self.child.wait().await.map(|_| ())
    }

    fn kill_group(&mut self) {
        if let Some(group) = self.group.take() {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(group),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.kill_group();
        for reader in &self.readers {
            reader.abort();
        }
    }
}
