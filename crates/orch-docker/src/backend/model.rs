use std::collections::BTreeMap;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};

use orch_network::NetworkEnforcer;
use orch_runtime::{LaunchSpec, ProcessEndpoint, PtySession, RuntimeError, RuntimeProcessId};
use tokio::sync::Mutex;

use super::network::IsolatedNetworkState;
use crate::DockerBackendConfig;
use crate::process::DockerProcess;
use crate::pty::{PtyLauncher, SystemPtyLauncher};
use crate::runner::{CommandOutput, ContainerCommandRunner, SystemContainerCommandRunner};

pub struct DockerBackend {
    pub(super) kind: orch_runtime::BackendKind,
    pub(super) config: DockerBackendConfig,
    pub(super) registry_access: Option<super::registry::RegistryAccess>,
    pub(super) enforcer: Option<Arc<dyn NetworkEnforcer>>,
    pub(super) network_isolation_verified: AtomicBool,
    pub(super) runner: Arc<dyn ContainerCommandRunner>,
    pub(super) pty_launcher: Arc<dyn PtyLauncher>,
    pub(super) processes: Mutex<BTreeMap<RuntimeProcessId, Weak<DockerProcess>>>,
    pub(super) active_networks: Mutex<BTreeMap<RuntimeProcessId, IsolatedNetworkState>>,
    pub(super) active_ptys: Mutex<BTreeMap<RuntimeProcessId, Vec<Weak<dyn PtySession>>>>,
}

impl DockerBackend {
    pub fn new(config: DockerBackendConfig) -> Result<Self, RuntimeError> {
        config.ensure_valid()?;
        Ok(Self {
            config,
            kind: orch_runtime::BackendKind::Docker,
            registry_access: None,
            enforcer: None,
            network_isolation_verified: AtomicBool::new(false),
            runner: Arc::new(SystemContainerCommandRunner),
            pty_launcher: Arc::new(SystemPtyLauncher),
            processes: Mutex::new(BTreeMap::new()),
            active_networks: Mutex::new(BTreeMap::new()),
            active_ptys: Mutex::new(BTreeMap::new()),
        })
    }

    /// Use Podman's CLI dialect while sharing process and hardening mechanics.
    pub fn new_podman(config: DockerBackendConfig) -> Result<Self, RuntimeError> {
        let mut backend = Self::new(config)?;
        backend.kind = orch_runtime::BackendKind::Podman;
        Ok(backend)
    }

    #[must_use]
    pub fn with_network_enforcer(mut self, enforcer: Arc<dyn NetworkEnforcer>) -> Self {
        self.enforcer = Some(enforcer);
        self
    }

    #[must_use]
    pub fn with_command_runner(mut self, runner: Arc<dyn ContainerCommandRunner>) -> Self {
        self.runner = runner;
        self
    }

    #[must_use]
    pub fn with_pty_launcher(mut self, launcher: Arc<dyn PtyLauncher>) -> Self {
        self.pty_launcher = launcher;
        self
    }

    /// Probe firewall enforcement (and rootful local Podman) before advertising `NetworkIsolation`.
    pub async fn verify_network_isolation(&self) -> Result<bool, RuntimeError> {
        super::network::verify_isolation(self).await
    }

    pub(super) fn prefix(&self) -> &'static str {
        match self.kind {
            orch_runtime::BackendKind::Podman => "podman:",
            _ => "docker:",
        }
    }

    pub(super) async fn output(
        &self,
        args: &[&str],
        operation: &'static str,
    ) -> Result<CommandOutput, RuntimeError> {
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        self.runner
            .run(&self.config.executable, &os_args, operation)
            .await
    }

    pub(super) async fn output_os(
        &self,
        args: &[OsString],
        operation: &'static str,
    ) -> Result<CommandOutput, RuntimeError> {
        self.runner
            .run(&self.config.executable, args, operation)
            .await
    }

    pub(super) async fn run(
        &self,
        args: &[&str],
        operation: &'static str,
    ) -> Result<Vec<u8>, RuntimeError> {
        let output = self.output(args, operation).await?;
        if !output.is_success {
            return Err(RuntimeError::Backend(format!("{operation} was rejected")));
        }
        Ok(output.stdout)
    }

    pub(super) async fn remove_container(&self, name: &str) -> Result<(), RuntimeError> {
        let output = self
            .output(&["rm", "--force", name], "remove Docker container")
            .await?;
        if output.is_success || is_missing_container(&output.stderr) {
            Ok(())
        } else {
            Err(RuntimeError::Backend(
                "remove Docker container was rejected".to_owned(),
            ))
        }
    }

    pub(super) async fn endpoints(
        &self,
        name: &str,
        spec: &LaunchSpec,
    ) -> Result<Vec<ProcessEndpoint>, RuntimeError> {
        let mut endpoints = Vec::new();
        for port in &spec.published_ports {
            let mapping = self
                .run(
                    &["port", name, &format!("{}/tcp", port.container_port)],
                    "inspect Docker port",
                )
                .await?;
            let mapping = std::str::from_utf8(&mapping)
                .map_err(|_| RuntimeError::Backend("Docker returned a non-UTF-8 port".to_owned()))?
                .trim();
            let address = SocketAddr::from_str(mapping).map_err(|_| {
                RuntimeError::Backend("Docker returned an invalid port mapping".to_owned())
            })?;
            if !address.ip().is_loopback() {
                return Err(RuntimeError::Backend(
                    "Docker published a harness port beyond loopback".to_owned(),
                ));
            }
            endpoints.push(ProcessEndpoint {
                name: port.name.clone(),
                address,
            });
        }
        Ok(endpoints)
    }
}

pub(super) fn ensure_output_size(output: &std::process::Output) -> Result<(), RuntimeError> {
    if output.stdout.len() > crate::runner::MAX_DOCKER_OUTPUT_BYTES
        || output.stderr.len() > crate::runner::MAX_DOCKER_OUTPUT_BYTES
    {
        Err(RuntimeError::OutputTooLarge)
    } else {
        Ok(())
    }
}

pub(super) fn is_missing_container(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    stderr.contains("no such container")
        || stderr.contains("no such object")
        || stderr.contains("no container with name or id")
}
