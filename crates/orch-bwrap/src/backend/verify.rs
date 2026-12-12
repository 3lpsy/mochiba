use std::sync::atomic::Ordering;
use std::time::Duration;

use orch_runtime::RuntimeError;

use super::lifecycle::BwrapBackend;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

impl BwrapBackend {
    /// Probe `bwrap --version`, full namespace/filesystem launch, and `--disable-userns` support.
    /// Advertises `RuntimeCapability::Pty` only when verification succeeds.
    pub async fn verify_runtime(&self) -> Result<(), RuntimeError> {
        #[cfg(not(target_os = "linux"))]
        {
            return Err(RuntimeError::Unsupported("bubblewrap requires Linux"));
        }
        #[cfg(target_os = "linux")]
        {
            let version = self
                .runner
                .probe_command(
                    &self.config.bwrap_bin,
                    &["--version".to_owned()],
                    PROBE_TIMEOUT,
                )
                .await?;
            if !version.is_success {
                self.is_runtime_verified.store(false, Ordering::Release);
                return Err(RuntimeError::Unsupported(
                    "bubblewrap executable failed --version probe",
                ));
            }

            let base_args = base_probe_args(false, false);
            let base_probe = self
                .runner
                .probe_command(&self.config.bwrap_bin, &base_args, PROBE_TIMEOUT)
                .await?;
            if !base_probe.is_success {
                self.is_runtime_verified.store(false, Ordering::Release);
                return Err(RuntimeError::Unsupported(
                    "bubblewrap namespace probe failed (check unprivileged userns and /proc mount support)",
                ));
            }

            let disable_userns_args = base_probe_args(true, false);
            let disable_userns_probe = self
                .runner
                .probe_command(&self.config.bwrap_bin, &disable_userns_args, PROBE_TIMEOUT)
                .await
                .is_ok_and(|out| out.is_success);
            self.is_disable_userns_supported
                .store(disable_userns_probe, Ordering::Release);
            self.is_runtime_verified.store(true, Ordering::Release);
            Ok(())
        }
    }

    /// Probe `--unshare-net` and (when enabled) `pasta --version` + `--splice-only` support.
    /// Advertises `RuntimeCapability::NetworkIsolation` only when verification succeeds.
    pub async fn verify_network_isolation(&self) -> Result<(), RuntimeError> {
        #[cfg(not(target_os = "linux"))]
        {
            return Err(RuntimeError::Unsupported("bubblewrap requires Linux"));
        }
        #[cfg(target_os = "linux")]
        {
            self.is_network_isolation_verified
                .store(false, Ordering::Release);
            if !self.config.enable_netns_isolation {
                return Err(RuntimeError::Unsupported(
                    "bubblewrap network namespace isolation is disabled in configuration",
                ));
            }

            let netns_args = base_probe_args(false, true);
            let netns_probe = self
                .runner
                .probe_command(&self.config.bwrap_bin, &netns_args, PROBE_TIMEOUT)
                .await?;
            if !netns_probe.is_success {
                return Err(RuntimeError::Unsupported(
                    "bubblewrap --unshare-net probe failed",
                ));
            }

            if self.config.enable_pasta {
                let pasta_bin = self.config.effective_pasta_bin();
                let pasta_ver = self
                    .runner
                    .probe_command(&pasta_bin, &["--version".to_owned()], PROBE_TIMEOUT)
                    .await?;
                if !pasta_ver.is_success {
                    return Err(RuntimeError::Unsupported(
                        "pasta executable failed --version probe",
                    ));
                }
                let pasta_help = self
                    .runner
                    .probe_command(&pasta_bin, &["--help".to_owned()], PROBE_TIMEOUT)
                    .await?;
                let combined = format!("{}\n{}", pasta_help.stdout, pasta_help.stderr);
                if !pasta_help.is_success || !combined.contains("--splice-only") {
                    return Err(RuntimeError::Unsupported(
                        "pasta executable does not support --splice-only",
                    ));
                }
            } else {
                let bridge_exe = self.resolve_net_bridge_executable()?;
                if !bridge_exe.is_absolute() {
                    return Err(RuntimeError::Unsupported(
                        "net-bridge executable path must be absolute",
                    ));
                }
            }

            self.is_network_isolation_verified
                .store(true, Ordering::Release);
            Ok(())
        }
    }
}

/// Build probe flags matching the namespace and base filesystem flags used by `build_bwrap_args`.
#[cfg(target_os = "linux")]
fn base_probe_args(with_disable_userns: bool, with_unshare_net: bool) -> Vec<String> {
    let mut args = vec![
        "--unshare-user".to_owned(),
        "--unshare-pid".to_owned(),
        "--unshare-ipc".to_owned(),
        "--unshare-uts".to_owned(),
    ];
    if with_disable_userns {
        args.push("--disable-userns".to_owned());
    }
    if with_unshare_net {
        args.push("--unshare-net".to_owned());
    }
    args.extend([
        "--proc".to_owned(),
        "/proc".to_owned(),
        "--dev".to_owned(),
        "/dev".to_owned(),
        "--tmpfs".to_owned(),
        "/tmp".to_owned(),
        "--ro-bind".to_owned(),
        "/usr".to_owned(),
        "/usr".to_owned(),
        "--ro-bind-try".to_owned(),
        "/bin".to_owned(),
        "/bin".to_owned(),
        "--ro-bind-try".to_owned(),
        "/lib".to_owned(),
        "/lib".to_owned(),
        "--ro-bind-try".to_owned(),
        "/lib64".to_owned(),
        "/lib64".to_owned(),
        "--".to_owned(),
        "/bin/true".to_owned(),
    ]);
    args
}
