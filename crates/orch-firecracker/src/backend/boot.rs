use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use orch_runtime::{LaunchSpec, RuntimeError, RuntimeIdentity};
use tokio::process::Child;
use tokio::time::Instant;

use super::model::FirecrackerBackend;
use crate::api::{
    BootSource, DriveConfig, FirecrackerApiClient, MachineConfig, NetworkInterfaceConfig,
    VsockConfigPayload,
};
use crate::config::{BootSourceConfig, FirecrackerBackendConfig};
use crate::jail::{SessionLayout, path_str};
use crate::rootfs::{PreparedBootAssets, prepare_byo_boot_assets, prepare_oci_boot_assets};
use crate::tap::TapAllocation;
use crate::vsock::{MAX_FRAME_BYTES, SupervisorClient, SupervisorConnectError, SupervisorRequest};

impl FirecrackerBackend {
    pub(super) async fn prepare_boot_assets(
        &self,
        layout: &SessionLayout,
        spec: &LaunchSpec,
    ) -> Result<PreparedBootAssets, RuntimeError> {
        match &self.config.boot_source {
            BootSourceConfig::OciImage { default_image, .. } => {
                let image = spec
                    .container_image
                    .as_deref()
                    .or(default_image.as_deref())
                    .ok_or_else(|| {
                        RuntimeError::invalid(
                            "container_image",
                            "Firecracker OCI mode requires a pinned container image",
                        )
                    })?;
                prepare_oci_boot_assets(
                    self.unpacker.as_ref(),
                    image,
                    &self.config.kernel_image_path,
                    self.config.kernel_image_sha256.as_deref(),
                    layout.kernel_staged_host.as_deref(),
                    &layout.rootfs_host,
                    self.config.rootfs_size_mib,
                )
                .await
            }
            BootSourceConfig::ByoDrive {
                rootfs_image_path,
                rootfs_image_sha256,
            } => {
                prepare_byo_boot_assets(
                    &self.config.kernel_image_path,
                    self.config.kernel_image_sha256.as_deref(),
                    rootfs_image_path,
                    rootfs_image_sha256.as_deref(),
                    layout.kernel_staged_host.as_deref(),
                    &layout.rootfs_host,
                    self.config.rootfs_size_mib,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn configure_and_boot_vmm(
        &self,
        layout: &SessionLayout,
        cid: u32,
        machine_config: MachineConfig,
        boot_assets: &PreparedBootAssets,
        has_scratch: bool,
        has_workspace: bool,
        tap: Option<&TapAllocation>,
    ) -> Result<(), RuntimeError> {
        let api = FirecrackerApiClient::new(&layout.api_socket_host);
        api.put_machine_config(&machine_config).await?;

        let mut boot_args = self.config.boot_args.clone();
        if let Some(extra) = &boot_assets.extra_boot_args {
            boot_args.push(' ');
            boot_args.push_str(extra);
        }
        api.put_boot_source(&BootSource {
            kernel_image_path: layout.vmm_kernel_path(&boot_assets.kernel_path)?,
            boot_args,
            initrd_path: None,
        })
        .await?;

        api.put_drive(&DriveConfig {
            drive_id: "rootfs".to_owned(),
            path_on_host: path_str(&layout.rootfs_vmm, "firecracker.rootfs")?.to_owned(),
            is_root_device: true,
            is_read_only: false,
        })
        .await?;

        if has_scratch {
            api.put_drive(&DriveConfig {
                drive_id: "scratch".to_owned(),
                path_on_host: path_str(&layout.scratch_vmm, "firecracker.scratch")?.to_owned(),
                is_root_device: false,
                is_read_only: false,
            })
            .await?;
        }

        if has_workspace {
            api.put_drive(&DriveConfig {
                drive_id: "workspace".to_owned(),
                path_on_host: path_str(&layout.workspace_vmm, "firecracker.workspace")?.to_owned(),
                is_root_device: false,
                is_read_only: false,
            })
            .await?;
        }

        api.put_vsock(&VsockConfigPayload {
            guest_cid: cid,
            uds_path: path_str(&layout.vsock_uds_vmm, "firecracker.vsock")?.to_owned(),
        })
        .await?;

        if let Some(nic) = tap {
            api.put_network_interface(&NetworkInterfaceConfig {
                iface_id: nic.iface_id.clone(),
                host_dev_name: nic.host_dev_name.clone(),
                guest_mac: nic.guest_mac.clone(),
            })
            .await?;
        }

        api.start_instance().await
    }
}

/// Retry transient vsock UDS/handshake rejections while the guest boots, failing fast if VMM exits.
pub(super) async fn connect_supervisor_with_retry(
    uds_path: &Path,
    port: u32,
    child: &mut Child,
    limit: Duration,
) -> Result<SupervisorClient, RuntimeError> {
    let deadline = Instant::now() + limit;
    let mut last_error: Option<String> = None;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| RuntimeError::io("poll Firecracker VMM during guest boot", error))?
        {
            return Err(RuntimeError::Backend(format!(
                "Firecracker VMM exited before guest supervisor connected (status {status})"
            )));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_error.map_or(
                RuntimeError::Timeout("connect to Firecracker vsock supervisor"),
                RuntimeError::Backend,
            ));
        }
        match SupervisorClient::try_connect(uds_path, port, remaining).await {
            Ok(client) => return Ok(client),
            Err(SupervisorConnectError::Fatal(error)) => return Err(error),
            Err(SupervisorConnectError::Transient(message)) => {
                last_error = Some(message);
                let now = Instant::now();
                if now >= deadline {
                    return Err(RuntimeError::Timeout(
                        "connect to Firecracker vsock supervisor",
                    ));
                }
                tokio::time::sleep((deadline - now).min(Duration::from_millis(25))).await;
            }
        }
    }
}

pub(super) fn build_exec_request(spec: &LaunchSpec) -> Result<SupervisorRequest, RuntimeError> {
    let mut environment = BTreeMap::new();
    for (key, value) in spec.environment.iter() {
        environment.insert(key.to_owned(), value.expose().to_owned());
    }
    let (uid, gid) = match spec.identity {
        RuntimeIdentity::Current => (None, None),
        RuntimeIdentity::Unix { uid, gid, .. } => (Some(uid), Some(gid)),
    };
    let request = SupervisorRequest::Exec {
        executable: spec.executable.clone(),
        arguments: spec.arguments.clone(),
        environment,
        working_directory: path_str(&spec.working_directory, "working_directory")?.to_owned(),
        home_directory: path_str(&spec.home_directory, "home_directory")?.to_owned(),
        uid,
        gid,
        proxy_ca_pem: spec.proxy_ca_pem.clone(),
        has_workspace_drive: spec.staged_workspace.is_some(),
    };
    // Validate serialized Exec frame fits within MAX_FRAME_BYTES before booting the VMM.
    let encoded = serde_json::to_vec(&request)
        .map_err(|error| RuntimeError::Backend(format!("serialize exec frame failed: {error}")))?;
    if encoded.len() > MAX_FRAME_BYTES {
        return Err(RuntimeError::OutputTooLarge);
    }
    Ok(request)
}

pub(super) fn resolve_machine_config(
    config: &FirecrackerBackendConfig,
    spec: &LaunchSpec,
) -> Result<MachineConfig, RuntimeError> {
    let vcpu_count = match spec.resource_limits.cpu_cores {
        Some(cores) => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let rounded = cores.ceil() as u64;
            let vcpus = u8::try_from(rounded).map_err(|_| {
                RuntimeError::invalid(
                    "resource_limits.cpu_cores",
                    "exceeds Firecracker vCPU range",
                )
            })?;
            if vcpus == 0 || vcpus > config.vcpu_count {
                return Err(RuntimeError::invalid(
                    "resource_limits.cpu_cores",
                    "exceeds configured Firecracker vCPU limit",
                ));
            }
            vcpus
        }
        None => config.vcpu_count,
    };

    let mem_size_mib = match spec.resource_limits.memory_bytes {
        Some(bytes) => {
            let mib = bytes.div_ceil(1024 * 1024);
            let mib = u32::try_from(mib).map_err(|_| {
                RuntimeError::invalid(
                    "resource_limits.memory_bytes",
                    "exceeds Firecracker RAM range",
                )
            })?;
            if mib < 128 || mib > config.memory_mib {
                return Err(RuntimeError::invalid(
                    "resource_limits.memory_bytes",
                    "must be between 128 MiB and configured Firecracker memory_mib",
                ));
            }
            mib
        }
        None => config.memory_mib,
    };

    Ok(MachineConfig {
        vcpu_count,
        mem_size_mib,
        smt: false,
        track_dirty_pages: false,
    })
}
