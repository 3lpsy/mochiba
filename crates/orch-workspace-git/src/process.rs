use crate::{GitError, GitFailure, Limits, auth::AuthFiles};
use gatehouse_trace_context::{Operation, Unit};
use std::{path::Path, process::Stdio};
use tokio::{io::AsyncReadExt, process::Command};

/// Runs one `git` command. A run with credentials reaches a forge and is an outbound unit
/// named by its stage; the repository and the arguments never ride on it.
pub(crate) async fn run(
    directory: &Path,
    home: &Path,
    auth: Option<&AuthFiles>,
    limits: &Limits,
    stage: &'static str,
    args: &[&str],
) -> Result<Vec<u8>, GitError> {
    let execution = execute(directory, home, auth, limits, stage, args);
    if auth.is_none() {
        return execution.await;
    }
    Unit::new(Operation::GitCommand)
        .with_action(stage)
        .run_result(execution)
        .await
}

async fn execute(
    directory: &Path,
    home: &Path,
    auth: Option<&AuthFiles>,
    limits: &Limits,
    stage: &'static str,
    args: &[&str],
) -> Result<Vec<u8>, GitError> {
    let mut command = command(directory, home, auth, limits, args);
    let mut child = command.spawn()?;
    let _group = ProcessGroup(child.id());
    let stdout = child.stdout.take().ok_or(GitError::Invalid("Git output"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(GitError::Invalid("Git diagnostics"))?;
    let maximum = limits.max_files.saturating_mul(512).max(65_536);
    let work = async {
        let output = async {
            let mut bytes = Vec::new();
            stdout
                .take((maximum + 1) as u64)
                .read_to_end(&mut bytes)
                .await?;
            if bytes.len() > maximum {
                return Err(GitError::Limit);
            }
            Ok::<_, GitError>(bytes)
        };
        let diagnostic = async {
            let mut bytes = Vec::new();
            stderr.take(65_537).read_to_end(&mut bytes).await?;
            if bytes.len() > 65_536 {
                return Err(GitError::Limit);
            }
            Ok::<_, GitError>(bytes)
        };
        let (bytes, diagnostic) = tokio::try_join!(output, diagnostic)?;
        let status = child.wait().await?;
        // Only a run with credentials is a unit of its own.
        if let Some(code) = status.code().filter(|_| auth.is_some()) {
            gatehouse_trace_context::note_exit_code(code);
        }
        if !status.success() {
            return Err(GitError::Command {
                stage,
                reason: reason(&diagnostic),
                code: status.code(),
            });
        }
        Ok(bytes)
    };
    let monitor = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            crate::tree::ensure_disk(directory, limits)?;
        }
    };
    tokio::time::timeout(limits.timeout, async {
        tokio::select! {result=work=>result,result=monitor=>result}
    })
    .await
    .map_err(|_| GitError::Limit)?
}
fn command(
    directory: &Path,
    home: &Path,
    auth: Option<&AuthFiles>,
    limits: &Limits,
    args: &[&str],
) -> Command {
    let mut command = Command::new("/usr/bin/git");
    command
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "init.templateDir=",
            "-c",
            "credential.helper=",
            "-c",
            "credential.interactive=false",
            "-c",
            "credential.useHttpPath=true",
            "-c",
            "http.sslVerify=true",
            "-c",
            "http.followRedirects=false",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "fetch.recurseSubmodules=false",
            "-c",
            "fetch.unpackLimit=0",
            "-c",
            "fetch.fsckObjects=true",
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "gc.auto=0",
        ])
        .args(args)
        .current_dir(directory)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            auth.map_or_else(|| Path::new("/dev/null"), |auth| auth.config.as_path()),
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(ssh) = auth.and_then(|a| a.ssh_command.as_ref()) {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    #[cfg(unix)]
    {
        command.process_group(0);
        install_limits(&mut command, limits);
    }
    command
}

fn reason(bytes: &[u8]) -> GitFailure {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("authentication")
        || text.contains("could not read username")
        || text.contains("permission denied")
    {
        GitFailure::Authentication
    } else if text.contains("certificate") || text.contains("ssl") {
        GitFailure::TlsVerification
    } else if text.contains("host key verification") || text.contains("remote host identification")
    {
        GitFailure::HostVerification
    } else if text.contains("remote ref")
        || text.contains("couldn't find")
        || text.contains("not our ref")
    {
        GitFailure::ReferenceUnavailable
    } else if text.contains("connect") || text.contains("resolve host") || text.contains("http") {
        GitFailure::Transport
    } else {
        GitFailure::InvalidRepository
    }
}
#[cfg(unix)]
#[allow(unsafe_code)]
fn install_limits(command: &mut Command, limits: &Limits) {
    let file = limits.disk_limit();
    // The child only changes rlimits before exec; no allocation or shared state is accessed.
    unsafe {
        command.pre_exec(move || {
            use nix::sys::resource::{Resource, setrlimit};
            setrlimit(Resource::RLIMIT_FSIZE, file, file).map_err(std::io::Error::from)?;
            setrlimit(Resource::RLIMIT_AS, 1_073_741_824, 1_073_741_824)
                .map_err(std::io::Error::from)?;
            Ok(())
        });
    }
}
struct ProcessGroup(Option<u32>);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.and_then(|value| i32::try_from(value).ok()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}
