use std::process::Stdio;
use std::time::Duration;

use orch_runtime::{BackendKind, HostIdentity, RuntimeError, RuntimeIdentity};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::model::DockerBackend;

impl DockerBackend {
    pub(super) async fn resolve_host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        if self.config.identity_mapping != crate::ContainerIdentityMapping::Host {
            return Err(RuntimeError::Unsupported("container identity mapping"));
        }
        let RuntimeIdentity::Unix { uid, gid, .. } = *identity else {
            return Err(RuntimeError::invalid(
                "identity",
                "container sessions require an explicit UID and GID",
            ));
        };
        self.ensure_host_identity().await?;
        Ok(Some(HostIdentity { uid, gid }))
    }

    pub(super) async fn ensure_host_identity(&self) -> Result<(), RuntimeError> {
        match self.kind {
            BackendKind::Podman => {
                let output = self
                    .identity_output(&[
                        "info",
                        "--format",
                        "{{.Host.Security.Rootless}} {{.Host.ServiceIsRemote}}",
                    ])
                    .await?;
                if output.trim() != "false false" {
                    return Err(RuntimeError::Unsupported(
                        "Podman rootless or remote UID mapping",
                    ));
                }
            }
            BackendKind::Docker => {
                if let Some(host) = std::env::var_os("DOCKER_HOST")
                    && !host.to_string_lossy().starts_with("unix://")
                {
                    return Err(RuntimeError::Unsupported("remote Docker host UID mapping"));
                }
                let endpoint = self
                    .identity_output(&[
                        "context",
                        "inspect",
                        "--format",
                        "{{.Endpoints.docker.Host}}",
                    ])
                    .await?;
                if !endpoint.trim().starts_with("unix://") {
                    return Err(RuntimeError::Unsupported(
                        "remote Docker context UID mapping",
                    ));
                }
                let output = self
                    .identity_output(&["info", "--format", "{{json .SecurityOptions}}"])
                    .await?;
                let options: Vec<String> = serde_json::from_str(&output).map_err(|_| {
                    RuntimeError::Unsupported("unrecognized Docker identity report")
                })?;
                if options
                    .iter()
                    .any(|option| option.contains("rootless") || option.contains("userns"))
                {
                    return Err(RuntimeError::Unsupported(
                        "Docker rootless or remapped UID mapping",
                    ));
                }
            }
            BackendKind::Local
            | BackendKind::Firemage
            | BackendKind::Kubernetes
            | BackendKind::Libvirt
            | BackendKind::Firecracker
            | BackendKind::Bwrap => {
                return Err(RuntimeError::Unsupported("container identity mapping"));
            }
        }
        Ok(())
    }

    pub(super) async fn ensure_created_identity(&self, name: &str) -> Result<(), RuntimeError> {
        let mode = self
            .identity_output(&["inspect", "--format", "{{.HostConfig.UsernsMode}}", name])
            .await?;
        if !matches!(mode.trim(), "" | "host") {
            return Err(RuntimeError::Unsupported("container UID remapping"));
        }
        Ok(())
    }

    async fn identity_output(&self, arguments: &[&str]) -> Result<String, RuntimeError> {
        let mut child = Command::new(&self.config.executable)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| RuntimeError::io("inspect engine identity", error))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RuntimeError::Backend("engine identity output unavailable".into()))?;
        let operation = async {
            let mut output = Vec::new();
            stdout
                .take(4_097)
                .read_to_end(&mut output)
                .await
                .map_err(|error| RuntimeError::io("read engine identity", error))?;
            if output.len() > 4_096 {
                return Err(RuntimeError::OutputTooLarge);
            }
            let status = child
                .wait()
                .await
                .map_err(|error| RuntimeError::io("wait for engine identity", error))?;
            if !status.success() {
                return Err(RuntimeError::Unsupported("engine identity verification"));
            }
            String::from_utf8(output)
                .map_err(|_| RuntimeError::Unsupported("engine identity encoding"))
        };
        tokio::time::timeout(Duration::from_secs(5), operation)
            .await
            .map_err(|_| RuntimeError::Unsupported("engine identity verification timeout"))?
    }
}
