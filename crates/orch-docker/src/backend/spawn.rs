use std::process::Stdio;
use std::sync::Arc;

use orch_runtime::{
    BackendKind, ExecutionBackend as _, LaunchSpec, NetworkPolicy, RunningProcess, RuntimeError,
    RuntimeProcessId,
};
use tokio::process::Command;
use uuid::Uuid;

use super::model::DockerBackend;
use super::network::{IsolatedNetworkState, cleanup_isolated_network, create_isolated_network};
use crate::command::CreateCommand;
use crate::env_file::EnvironmentFile;
use crate::process::DockerProcess;

impl DockerBackend {
    pub(super) async fn spawn_container(
        &self,
        spec: LaunchSpec,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        self.ensure_host_identity().await?;
        self.ensure_registry_image(&spec).await?;
        orch_runtime::prepare_auth_files(&spec)?;
        let name = format!("gatehouse-{}", Uuid::now_v7().simple());
        let isolated = if spec.network == NetworkPolicy::Policy {
            let iso = spec
                .network_isolation
                .as_ref()
                .ok_or(RuntimeError::Unsupported("missing network isolation spec"))?;
            Some(create_isolated_network(self, &name, iso).await?)
        } else {
            None
        };

        let result = self
            .create_and_start_container(&name, &spec, isolated.as_ref())
            .await;
        match result {
            Ok(process) => Ok(process),
            Err(error) => {
                let _ = self.remove_container(&name).await;
                self.rollback_isolated_network(isolated.as_ref()).await;
                Err(error)
            }
        }
    }

    async fn create_and_start_container(
        &self,
        name: &str,
        spec: &LaunchSpec,
        isolated: Option<&IsolatedNetworkState>,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let env_file = EnvironmentFile::create(
            &self.config.state_directory.join("environment"),
            name,
            &spec.environment,
        )?;
        let mut create = match CreateCommand::build(
            &self.config,
            self.kind,
            name,
            spec,
            env_file.as_ref().map(EnvironmentFile::path),
            isolated.map(|n| n.network_name.as_str()),
        ) {
            Ok(cmd) => cmd,
            Err(error) => {
                if let Some(file) = env_file {
                    let _ = file.remove();
                }
                return Err(error);
            }
        };
        if self.kind == BackendKind::Podman {
            create.args.insert(1, "--read-only-tmpfs=false".into());
            for argument in &mut create.args {
                if argument == "--security-opt=no-new-privileges:true" {
                    *argument = "--security-opt=no-new-privileges".into();
                }
            }
        }
        let output = self
            .output_os(&create.args, "create Docker container")
            .await?;
        let create_result = if output.is_success {
            Ok(())
        } else {
            Err(RuntimeError::Backend(
                "Docker rejected the container create request".to_owned(),
            ))
        };
        let env_result = env_file.map(EnvironmentFile::remove).transpose();
        create_result.and(env_result)?;

        self.ensure_created_identity(name).await?;
        let mut child = Command::new(&self.config.executable);
        child
            .args(["start", "--attach", "--interactive", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        let child = child
            .spawn()
            .map_err(|error| RuntimeError::io("start Docker container", error))?;
        let endpoints = self.endpoints(name, spec).await?;
        let id = RuntimeProcessId::parse(format!("{}{name}", self.prefix()))?;
        let process = DockerProcess::new(
            id.clone(),
            name.to_owned(),
            isolated.map(|n| n.network_name.clone()),
            isolated.map(|n| n.firewall_handle.clone()),
            self.config.executable.clone(),
            endpoints,
            child,
        )?;
        self.processes
            .lock()
            .await
            .insert(id.clone(), Arc::downgrade(&process));
        if let Some(net) = isolated.cloned() {
            self.active_networks.lock().await.insert(id, net);
        }
        Ok(process as Arc<dyn RunningProcess>)
    }

    async fn rollback_isolated_network(&self, net: Option<&IsolatedNetworkState>) {
        if let Some(net) = net {
            let _ = cleanup_isolated_network(
                self,
                Some(net.network_name.as_str()),
                Some(net.firewall_handle.as_str()),
            )
            .await;
        }
    }
}

pub(super) fn container_name<'a>(
    process_id: &'a RuntimeProcessId,
    prefix: &str,
) -> Result<&'a str, RuntimeError> {
    let name = process_id
        .as_str()
        .strip_prefix(prefix)
        .ok_or_else(|| RuntimeError::invalid("process_id", "is not a Docker process"))?;
    let valid = name.starts_with("gatehouse-")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !valid {
        return Err(RuntimeError::invalid(
            "process_id",
            "has an invalid Docker container name",
        ));
    }
    Ok(name)
}
