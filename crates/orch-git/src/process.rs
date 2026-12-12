use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

pub(super) struct Output {
    pub bytes: Vec<u8>,
    pub is_success: bool,
    pub is_truncated: bool,
}

pub(super) async fn run(workspace: &Path, home: &Path, args: &[&str]) -> io::Result<Output> {
    let config = raw_run(
        workspace,
        home,
        &[
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|process|smudge|required)$",
        ],
    )
    .await?;
    if config.is_truncated {
        return Err(io::Error::other("Git filter configuration exceeds bounds"));
    }
    let mut overrides = Vec::new();
    for key in config.bytes.split(|b| *b == 0).filter(|k| !k.is_empty()) {
        let key =
            std::str::from_utf8(key).map_err(|_| io::Error::other("invalid Git filter name"))?;
        if !key.starts_with("filter.")
            || ![".clean", ".process", ".smudge", ".required"]
                .iter()
                .any(|suffix| key.ends_with(suffix))
        {
            return Err(io::Error::other("invalid Git filter configuration"));
        }
        overrides.push("-c".to_owned());
        overrides.push(format!(
            "{key}={}",
            if key.ends_with(".required") {
                "false"
            } else {
                ""
            }
        ));
    }
    let mut safe_args: Vec<&str> = overrides.iter().map(String::as_str).collect();
    safe_args.extend_from_slice(args);
    raw_run(workspace, home, &safe_args).await
}

async fn raw_run(workspace: &Path, home: &Path, args: &[&str]) -> io::Result<Output> {
    let mut command = Command::new("/usr/bin/git");
    command
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(workspace)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    crate::placement::configure(&mut command);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let _group = ProcessGroup(child.id());
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Git stdout unavailable"))?;
    let mut reader = stdout.take(65537);
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let truncated = bytes.len() > 65536;
        if truncated {
            child.kill().await?;
            bytes.truncate(65536);
        }
        let status = child.wait().await?;
        Ok::<_, io::Error>(Output {
            bytes,
            is_success: status.success() || truncated,
            is_truncated: truncated,
        })
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Git query timed out"))?
}

pub(super) struct ProcessGroup(pub(super) Option<u32>);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.and_then(|id| i32::try_from(id).ok()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}
