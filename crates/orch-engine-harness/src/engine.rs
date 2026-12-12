//! The two rootful engines, reached through non-interactive sudo from the guest's job account.

use serde::Deserialize;
use std::{
    ffi::OsString,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::Duration,
};
use tokio::process::Command;

const OUTPUT_LIMIT: usize = 64 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Docker,
    Podman,
}

impl Engine {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "docker" => Some(Self::Docker),
            "podman" => Some(Self::Podman),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }

    // The backend runs one executable; a link named after the engine re-enters this binary,
    // which then becomes `sudo -n <engine> <arguments>`.
    pub fn wrapper(self, case: &Path) -> Result<PathBuf, String> {
        let directory = case.join("bin");
        std::fs::create_dir(&directory).map_err(|error| format!("wrapper directory: {error}"))?;
        let link = directory.join(self.name());
        let current = std::env::current_exe().map_err(|error| format!("harness path: {error}"))?;
        std::os::unix::fs::symlink(current, &link).map_err(|error| format!("wrapper: {error}"))?;
        Ok(link)
    }

    pub async fn run(self, arguments: &[&str]) -> Result<String, String> {
        let command = format!("sudo -n {} {}", self.name(), arguments.join(" "));
        let output = Command::new("sudo")
            .args(["-n", "--", self.name()])
            .args(arguments)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(COMMAND_TIMEOUT, output)
            .await
            .map_err(|_| format!("`{command}` timed out"))?
            .map_err(|error| format!("`{command}` did not start: {error}"))?;
        if output.stdout.len() > OUTPUT_LIMIT {
            return Err(format!("`{command}` printed more than 64 KiB"));
        }
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.chars().take(1024).collect::<String>();
            return Err(format!(
                "`{command}` failed ({}): {}",
                output.status,
                detail.trim()
            ));
        }
        String::from_utf8(output.stdout).map_err(|_| format!("`{command}` printed non-UTF-8"))
    }

    // A Docker CLI answered by anything but Docker Engine (Podman's API, say) qualifies nothing.
    pub async fn ensure_endpoint(self) -> Result<(), String> {
        match self {
            Self::Docker => {
                let components = self
                    .run(&["version", "--format", "{{json .Server.Components}}"])
                    .await
                    .map_err(|error| format!("no rootful Docker Engine endpoint: {error}"))?;
                ensure_docker_engine(&components)
            }
            Self::Podman => self.run(&["version"]).await.map(|_| ()),
        }
    }
}

/// Wrapper mode: replaces this process with the engine running as root.
pub fn exec_rootful(engine: Engine, arguments: &[OsString]) -> ExitCode {
    let error = std::process::Command::new("sudo")
        .args(["-n", "--", engine.name()])
        .args(arguments)
        .exec();
    eprintln!(
        "orch-engine-harness: cannot run sudo -n {}: {error}",
        engine.name()
    );
    ExitCode::from(127)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Component {
    name: String,
}

pub fn ensure_docker_engine(components: &str) -> Result<(), String> {
    let components: Vec<Component> = serde_json::from_str(components.trim())
        .map_err(|_| "unrecognized Docker server component report".to_owned())?;
    let is_podman = components
        .iter()
        .any(|component| component.name.to_ascii_lowercase().contains("podman"));
    if is_podman
        || !components
            .iter()
            .any(|component| component.name == "Engine")
    {
        return Err("the Docker endpoint is not Docker Engine".into());
    }
    Ok(())
}

/// The digest-pinned reference an engine recorded for `repository`, from its `RepoDigests` JSON.
pub fn pinned_reference(repository: &str, repo_digests: &str) -> Result<String, String> {
    let digests: Vec<String> = serde_json::from_str(repo_digests.trim())
        .map_err(|_| "unrecognized image digest report".to_owned())?;
    digests
        .into_iter()
        .find(|reference| {
            reference
                .strip_prefix(repository)
                .and_then(|rest| rest.strip_prefix("@sha256:"))
                .is_some_and(|digest| {
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                })
        })
        .ok_or_else(|| format!("the engine recorded no sha256 digest for {repository}"))
}
