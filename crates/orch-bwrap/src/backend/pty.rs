use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use orch_runtime::{
    EnvironmentValue, LaunchSpec, NetworkPolicy, PtySession, PtySpec, RuntimeError, RuntimeIdentity,
};

use super::helpers::generate_random_hex;
use super::lifecycle::BwrapBackend;
use crate::args::{BwrapArgOptions, UdsBridgeBindSpec, build_bwrap_args, encode_secret_env_nul};
use crate::network::{PastaHandle, attach_pasta_helper};
use crate::platform::{create_memfd, create_pipe_cloexec};
use crate::process::BwrapPtySession;
use crate::runner::SpawnBwrapPtyRequest;
use crate::seccomp::build_seccomp_bpf;

const PTY_INFO_FD_TIMEOUT: Duration = Duration::from_secs(10);

impl BwrapBackend {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn spawn_pty_inner(
        &self,
        spec: PtySpec,
    ) -> Result<Arc<dyn PtySession>, RuntimeError> {
        spec.ensure_valid()?;
        #[cfg(not(target_os = "linux"))]
        {
            return Err(RuntimeError::Unsupported("bubblewrap requires Linux"));
        }
        if !self.is_runtime_verified.load(Ordering::Acquire) {
            return Err(RuntimeError::Unsupported(
                "bubblewrap runtime is not verified for PTY execution",
            ));
        }
        if spec.identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "bubblewrap PTY requires RuntimeIdentity::Current",
            ));
        }
        let sandbox = self
            .active
            .lock()
            .await
            .get(&spec.process_id)
            .cloned()
            .ok_or_else(|| RuntimeError::ProcessUnavailable(spec.process_id.to_string()))?;

        let (program, arguments) = match &spec.command {
            Some(cmd) if !cmd.is_empty() => (cmd[0].clone(), cmd[1..].to_vec()),
            _ => ("/bin/sh".to_owned(), vec!["-i".to_owned()]),
        };

        let mut pty_launch =
            LaunchSpec::new(program, &spec.working_directory, &spec.home_directory);
        pty_launch.arguments = arguments;
        pty_launch.mounts = sandbox.mounts;
        pty_launch.network = sandbox.network;
        pty_launch.network_isolation = sandbox.network_isolation.clone();
        pty_launch.resource_limits = sandbox.limits.clone();

        let home_str = spec
            .home_directory
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("pty.home_directory", "must be valid UTF-8"))?;
        pty_launch.environment.insert_plain("HOME", home_str)?;
        pty_launch
            .environment
            .insert_plain("PATH", "/usr/local/bin:/usr/bin:/bin")?;
        pty_launch
            .environment
            .insert_plain("TERM", "xterm-256color")?;
        pty_launch.environment.insert_plain("LANG", "C.UTF-8")?;
        pty_launch.environment.insert_plain("SHELL", "/bin/sh")?;
        for (name, value) in &sandbox.egress_env {
            match value {
                EnvironmentValue::Plain(plain) => {
                    pty_launch.environment.insert_plain(name, plain)?;
                }
                EnvironmentValue::Secret(secret) => {
                    pty_launch
                        .environment
                        .insert_secret(name, secret.expose_secret())?;
                }
            }
        }

        let mut keep_fds: Vec<OwnedFd> = Vec::new();
        let secret_payload = encode_secret_env_nul(&pty_launch.environment);
        let secret_args_fd = if secret_payload.is_empty() {
            None
        } else {
            let fd = create_memfd(c"gh-bwrap-args", secret_payload)?;
            let raw = fd.as_raw_fd();
            keep_fds.push(fd);
            Some(raw)
        };
        let seccomp_fd = if let Some(bpf) = build_seccomp_bpf() {
            let fd = create_memfd(c"gh-bwrap-seccomp", bpf)?;
            let raw = fd.as_raw_fd();
            keep_fds.push(fd);
            Some(raw)
        } else {
            None
        };

        let use_pasta = sandbox.network == NetworkPolicy::Policy && self.config.enable_pasta;
        let use_uds_bridge = sandbox.network == NetworkPolicy::Policy && !self.config.enable_pasta;

        let uds_bridge = if use_uds_bridge {
            let sock_dir = sandbox.uds_socket_dir.ok_or_else(|| {
                RuntimeError::Backend("session UDS bridge socket directory missing".into())
            })?;
            let exe = self.resolve_net_bridge_executable()?;
            Some(UdsBridgeBindSpec {
                host_socket_dir: sock_dir,
                host_inbound_dir: None,
                bridge_executable: exe,
                outbound_mappings: sandbox.uds_outbound_mappings,
                inbound_mappings: Vec::new(),
            })
        } else {
            None
        };

        let mut info_read_fd = None;
        let mut block_write_fd = None;
        let mut info_raw = None;
        let mut block_raw = None;
        if use_pasta {
            let (ir, iw) = create_pipe_cloexec()?;
            let (br, bw) = create_pipe_cloexec()?;
            info_raw = Some(iw.as_raw_fd());
            block_raw = Some(br.as_raw_fd());
            keep_fds.push(iw);
            keep_fds.push(br);
            info_read_fd = Some(ir);
            block_write_fd = Some(bw);
        }

        let options = BwrapArgOptions {
            is_pty: true,
            is_disable_userns_supported: self.is_disable_userns_supported.load(Ordering::Acquire),
            secret_args_fd,
            seccomp_fd,
            info_fd: info_raw,
            block_fd: block_raw,
            uds_bridge,
            use_pasta,
        };
        let invocation = build_bwrap_args(&self.config, &pty_launch, &options)?;
        let pty = self
            .runner
            .spawn_pty(SpawnBwrapPtyRequest {
                program: self.config.bwrap_bin.clone(),
                args: invocation.into_args(),
                keep_fds,
                limits: sandbox.limits,
                columns: spec.columns,
                rows: spec.rows,
            })
            .await?;

        let pasta_handle: Option<PastaHandle> = if use_pasta {
            let iso = sandbox
                .network_isolation
                .as_ref()
                .ok_or(RuntimeError::Unsupported(
                    "missing network isolation metadata for PTY pasta",
                ))?;
            let ir = info_read_fd
                .take()
                .ok_or_else(|| RuntimeError::Backend("missing PTY --info-fd reader".into()))?;
            let bw = block_write_fd
                .take()
                .ok_or_else(|| RuntimeError::Backend("missing PTY --block-fd writer".into()))?;
            let pid_file = sandbox
                .sandbox_state_dir
                .join(format!("pasta-pty-{}.pid", generate_random_hex()?));
            match attach_pasta_helper(
                self.runner.as_ref(),
                &self.config.effective_pasta_bin(),
                iso,
                &[],
                &pid_file,
                ir,
                bw,
                PTY_INFO_FD_TIMEOUT,
            )
            .await
            {
                Ok(handle) => Some(handle),
                Err(error) => {
                    let _ = pty.close().await;
                    return Err(error);
                }
            }
        } else {
            None
        };

        let session = Arc::new(BwrapPtySession::new(pty, pasta_handle));
        let mut tracked = sandbox.ptys.lock().await;
        tracked.retain(|weak| weak.strong_count() > 0);
        tracked.push(Arc::downgrade(&session));
        drop(tracked);
        Ok(session)
    }
}
