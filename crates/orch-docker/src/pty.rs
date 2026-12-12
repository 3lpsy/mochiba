use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use orch_runtime::{PtySession, PtySpec, RuntimeError, RuntimeIdentity};

/// Mockable launcher for interactive container `exec -i -t` PTYs.
#[async_trait]
pub trait PtyLauncher: Send + Sync {
    async fn launch(
        &self,
        executable: &str,
        args: &[String],
        columns: u16,
        rows: u16,
    ) -> Result<Arc<dyn PtySession>, RuntimeError>;
}

/// Production PTY launcher backed by `orch_terminal::HostPtyProcess`.
#[derive(Debug, Default)]
pub struct SystemPtyLauncher;

#[async_trait]
impl PtyLauncher for SystemPtyLauncher {
    async fn launch(
        &self,
        executable: &str,
        args: &[String],
        columns: u16,
        rows: u16,
    ) -> Result<Arc<dyn PtySession>, RuntimeError> {
        let mut env = vec![
            (
                "PATH".to_owned(),
                std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_owned()),
            ),
            ("TERM".to_owned(), "xterm-256color".to_owned()),
            ("LANG".to_owned(), "C.UTF-8".to_owned()),
        ];
        for key in ["DOCKER_HOST", "CONTAINER_HOST", "XDG_RUNTIME_DIR", "HOME"] {
            if let Ok(value) = std::env::var(key)
                && !value.is_empty()
            {
                env.push((key.to_owned(), value));
            }
        }
        let process = orch_terminal::HostPtyProcess::spawn(
            Path::new(executable),
            args,
            &env,
            None,
            columns,
            rows,
        )
        .map_err(|error| RuntimeError::io("spawn container pty", error))?;
        Ok(Arc::new(process))
    }
}

/// Build validated `exec -i -t` arguments for an in-container shell or command.
pub(crate) fn build_exec_pty_args(
    container_name: &str,
    spec: &PtySpec,
) -> Result<Vec<String>, RuntimeError> {
    spec.ensure_valid()?;
    let (uid, gid) = match spec.identity {
        RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
        RuntimeIdentity::Current => {
            return Err(RuntimeError::invalid(
                "pty.identity",
                "container PTY requires explicit Unix UID and GID",
            ));
        }
    };
    let workdir = spec
        .working_directory
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("pty.working_directory", "must be UTF-8"))?;
    let mut args = vec![
        "exec".to_owned(),
        "-i".to_owned(),
        "-t".to_owned(),
        "-e".to_owned(),
        "TERM=xterm-256color".to_owned(),
        "-e".to_owned(),
        "LANG=C.UTF-8".to_owned(),
        "-w".to_owned(),
        workdir.to_owned(),
        "--user".to_owned(),
        format!("{uid}:{gid}"),
        container_name.to_owned(),
    ];
    if let Some(command) = &spec.command {
        args.extend(command.iter().cloned());
    } else {
        args.push("/bin/sh".to_owned());
        args.push("-i".to_owned());
    }
    Ok(args)
}
