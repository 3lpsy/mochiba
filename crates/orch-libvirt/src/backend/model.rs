use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use orch_runtime::{RuntimeError, RuntimeProcessId};
use tokio::fs;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::config::{LibvirtBackendConfig, SupervisorTransport};
use crate::nwfilter::LibvirtNwFilterEnforcer;
use crate::process::LibvirtProcess;
use crate::runner::{CommandOutput, CommandRunner, SystemCommandRunner, virsh_args};
use crate::supervisor::{SupervisorConnector, SupervisorEndpoint, UnixSupervisorConnector};
use orch_network::NetworkEnforcer as _;

const DEFAULT_VSOCK_PORT: u32 = 5_252;

pub struct LibvirtBackend {
    pub(super) config: LibvirtBackendConfig,
    pub(super) runner: Arc<dyn CommandRunner>,
    pub(super) supervisor_connector: Arc<dyn SupervisorConnector>,
    pub(super) enforcer: LibvirtNwFilterEnforcer,
    pub(super) registry_access: Option<super::registry::RegistryAccess>,
    pub(super) processes: Mutex<BTreeMap<RuntimeProcessId, Weak<LibvirtProcess>>>,
}

impl LibvirtBackend {
    pub fn new(config: LibvirtBackendConfig) -> Result<Self, RuntimeError> {
        Self::with_deps(
            config,
            Arc::new(SystemCommandRunner),
            Arc::new(UnixSupervisorConnector),
        )
    }

    /// Construct a backend with injected command runner and supervisor connector (used by tests).
    pub fn with_deps(
        config: LibvirtBackendConfig,
        runner: Arc<dyn CommandRunner>,
        supervisor_connector: Arc<dyn SupervisorConnector>,
    ) -> Result<Self, RuntimeError> {
        config.ensure_valid()?;
        if matches!(config.supervisor_transport, SupervisorTransport::Vsock)
            && !supervisor_connector.is_vsock_supported()
        {
            return Err(RuntimeError::Unsupported(
                "libvirt vsock host transport is not supported by this connector",
            ));
        }
        let enforcer = LibvirtNwFilterEnforcer::new(
            config.connection_uri.clone(),
            config.tools.virsh.clone(),
            config.state_directory.clone(),
            config.is_network_isolation_enabled,
            Arc::clone(&runner),
        );
        Ok(Self {
            config,
            runner,
            supervisor_connector,
            enforcer,
            registry_access: None,
            processes: Mutex::new(BTreeMap::new()),
        })
    }

    /// Verify libvirt `nwfilter` availability before advertising `NetworkIsolation`.
    pub async fn verify_network_isolation(&self) -> Result<bool, RuntimeError> {
        let status = self.enforcer.verify().await?;
        Ok(status.is_verified)
    }

    pub(super) async fn virsh(
        &self,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutput, RuntimeError> {
        let full = virsh_args(&self.config.connection_uri, args);
        self.runner
            .run(&self.config.tools.virsh, &full, None, timeout)
            .await
    }

    pub(super) async fn ensure_state_dirs(&self) -> Result<(), RuntimeError> {
        ensure_private_root(&self.config.state_directory).await?;
        if let SupervisorTransport::VirtioSerial { socket_directory } =
            &self.config.supervisor_transport
        {
            ensure_private_root(socket_directory).await?;
        }
        Ok(())
    }

    pub(super) fn session_dir(&self, domain_name: &str) -> PathBuf {
        self.config.state_directory.join(domain_name)
    }

    pub(super) fn supervisor_endpoint(
        &self,
        domain_name: &str,
        domain_uuid: Uuid,
    ) -> SupervisorEndpoint {
        match &self.config.supervisor_transport {
            SupervisorTransport::VirtioSerial { socket_directory } => {
                SupervisorEndpoint::VirtioSerial {
                    socket_path: socket_directory.join(format!("{domain_name}.sock")),
                }
            }
            SupervisorTransport::Vsock => SupervisorEndpoint::Vsock {
                cid: derive_guest_cid(domain_uuid),
                port: DEFAULT_VSOCK_PORT,
            },
        }
    }
}

pub(super) fn domain_name_from_id(process_id: &RuntimeProcessId) -> Result<&str, RuntimeError> {
    let name = process_id
        .as_str()
        .strip_prefix("libvirt:")
        .ok_or_else(|| RuntimeError::invalid("process_id", "is not a libvirt process"))?;
    let valid = name.starts_with("gatehouse-")
        && name.len() <= 256
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !valid {
        return Err(RuntimeError::invalid(
            "process_id",
            "has an invalid libvirt domain name",
        ));
    }
    Ok(name)
}

async fn ensure_private_root(path: &Path) -> Result<(), RuntimeError> {
    let current_uid = nix::unistd::geteuid().as_raw();
    match fs::symlink_metadata(path).await {
        Ok(metadata) => {
            if !metadata.is_dir()
                || metadata.uid() != current_uid
                || metadata.permissions().mode() & 0o077 != 0
            {
                return Err(RuntimeError::invalid(
                    "libvirt.state_directory",
                    "managed directory must be owned by the orchestrator with 0700 permissions",
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder
                .create(path)
                .await
                .map_err(|err| RuntimeError::io("create libvirt state directory", err))
        }
        Err(error) => Err(RuntimeError::io("inspect libvirt state directory", error)),
    }
}

/// Derive a deterministic guest vsock CID >= 3 (CIDs 0..=2 are reserved by vsock).
fn derive_guest_cid(uuid: Uuid) -> u32 {
    let bytes = uuid.as_bytes();
    let raw = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    3 + (raw % (u32::MAX - 3))
}
