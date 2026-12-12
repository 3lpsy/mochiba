use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use orch_network::{EnforcementTarget, NetworkEnforcer as _};
use orch_runtime::{LaunchSpec, NetworkPolicy, RunningProcess, RuntimeError, RuntimeProcessId};
use tokio::fs;
use uuid::Uuid;

use super::model::LibvirtBackend;
use crate::config::ImageSourceMode;
use crate::image::{
    OciRootfsRequest, PreparedMedia, VmDiskRequest, prepare_oci_rootfs, prepare_vm_disk,
};
use crate::process::{LibvirtProcess, LibvirtProcessSpec};
use crate::supervisor::{SupervisorExecSpec, SupervisorRequest, ensure_ready_uuid};
use crate::xml::{DomainXmlSpec, build_domain_xml};

const VIRSH_CREATE_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_MEMORY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024 * 1024;

impl LibvirtBackend {
    pub(super) async fn spawn_inside_dir(
        &self,
        spec: &LaunchSpec,
        domain_name: &str,
        domain_uuid: Uuid,
        session_dir: &Path,
        managed_nwfilter: Option<&str>,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        if let Some(filter_name) = managed_nwfilter {
            let isolation = spec
                .network_isolation
                .as_ref()
                .ok_or(RuntimeError::Unsupported("missing network isolation spec"))?;
            self.enforcer
                .apply(
                    &EnforcementTarget::LibvirtDomain {
                        domain_name: domain_name.to_owned(),
                        filter_name: filter_name.to_owned(),
                    },
                    isolation,
                )
                .await?;
        }
        let media = self
            .prepare_media(spec, domain_name, domain_uuid, session_dir)
            .await?;
        let vcpus = resolve_vcpus(self, spec)?;
        let memory_kib = resolve_memory_kib(self, spec)?;
        let supervisor_endpoint = self.supervisor_endpoint(domain_name, domain_uuid);
        let active_nwfilter = if spec.network == NetworkPolicy::Policy {
            managed_nwfilter
        } else {
            self.config.nwfilter.as_deref()
        };
        let xml = build_domain_xml(&DomainXmlSpec {
            domain_name,
            domain_uuid,
            vcpus,
            memory_kib,
            disk_path: &media.disk_path,
            seed_iso_path: media.seed_iso_path.as_deref(),
            image_source: &self.config.image_source,
            network_policy: spec.network,
            network_name: &self.config.network,
            nwfilter: active_nwfilter,
            mounts: &spec.mounts,
            supervisor: &supervisor_endpoint,
        })?;

        let xml_path = session_dir.join("domain.xml");
        fs::write(&xml_path, &xml)
            .await
            .map_err(|error| RuntimeError::io("write libvirt domain XML", error))?;
        let _ = fs::set_permissions(&xml_path, std::fs::Permissions::from_mode(0o600)).await;

        let xml_str = xml_path
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("domain.xml", "must be valid UTF-8"))?;
        let create_out = self
            .virsh(&["create", xml_str], VIRSH_CREATE_TIMEOUT)
            .await?;
        if !create_out.is_success() {
            return Err(RuntimeError::Backend(
                "virsh rejected transient domain creation".to_owned(),
            ));
        }

        let mut stream = self
            .supervisor_connector
            .connect(&supervisor_endpoint, domain_uuid)
            .await?;
        // Guest must prove its domain UUID from VM metadata before the host sends any secrets.
        let ready = tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.reader.recv_event())
            .await
            .map_err(|_| RuntimeError::Timeout("libvirt guest supervisor handshake"))??
            .ok_or_else(|| {
                RuntimeError::Backend("guest supervisor closed before Ready handshake".to_owned())
            })?;
        ensure_ready_uuid(ready, domain_uuid)?;

        let exec_spec = SupervisorExecSpec::from_launch_spec(spec)?;
        tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            stream
                .writer
                .send_request(&SupervisorRequest::Exec(exec_spec)),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("libvirt guest supervisor exec send"))??;

        let id = RuntimeProcessId::parse(format!("libvirt:{domain_name}"))?;
        let process = LibvirtProcess::new(LibvirtProcessSpec {
            id: id.clone(),
            domain_name: domain_name.to_owned(),
            domain_uuid,
            artifact_dir: session_dir.to_path_buf(),
            nwfilter_name: managed_nwfilter.map(str::to_owned),
            published_ports: spec.published_ports.clone(),
            stream,
            runner: Arc::clone(&self.runner),
            virsh_executable: self.config.tools.virsh.clone(),
            connection_uri: self.config.connection_uri.clone(),
        })
        .await?;
        self.processes
            .lock()
            .await
            .insert(id, Arc::downgrade(&process));
        Ok(process as Arc<dyn RunningProcess>)
    }

    async fn prepare_media(
        &self,
        spec: &LaunchSpec,
        domain_name: &str,
        domain_uuid: Uuid,
        session_dir: &Path,
    ) -> Result<PreparedMedia, RuntimeError> {
        match &self.config.image_source {
            ImageSourceMode::OciContainer { default_image, .. } => {
                let image = spec
                    .container_image
                    .as_deref()
                    .or(default_image.as_deref())
                    .ok_or_else(|| {
                        RuntimeError::invalid(
                            "container_image",
                            "OCI container mode requires a digest-pinned image",
                        )
                    })?;
                let registry_creds = self.redeem_registry_credentials(image).await?;
                let auth_config = registry_creds
                    .as_ref()
                    .map(|creds| creds.config_directory().join("config.json"));
                prepare_oci_rootfs(
                    &self.config,
                    self.runner.as_ref(),
                    &OciRootfsRequest {
                        image_ref: image,
                        domain_name,
                        domain_uuid,
                        session_dir,
                        registry_config: auth_config.as_deref(),
                    },
                )
                .await
            }
            ImageSourceMode::VmDisk {
                base_disk_image,
                default_disk_blob,
            } => {
                let blob_ref = spec
                    .container_image
                    .as_deref()
                    .or(default_disk_blob.as_deref());
                let registry_creds = match blob_ref {
                    Some(blob) => self.redeem_registry_credentials(blob).await?,
                    None => None,
                };
                let auth_config = registry_creds
                    .as_ref()
                    .map(|creds| creds.config_directory().join("config.json"));
                prepare_vm_disk(
                    &self.config,
                    self.runner.as_ref(),
                    &VmDiskRequest {
                        requested_blob: spec.container_image.as_deref(),
                        base_disk_image: base_disk_image.as_deref(),
                        default_disk_blob: default_disk_blob.as_deref(),
                        domain_name,
                        domain_uuid,
                        session_dir,
                        registry_config: auth_config.as_deref(),
                    },
                )
                .await
            }
        }
    }
}

pub(super) fn ensure_media_available(
    source: &ImageSourceMode,
    spec: &LaunchSpec,
) -> Result<(), RuntimeError> {
    match source {
        ImageSourceMode::OciContainer { default_image, .. } => {
            if spec.container_image.is_none() && default_image.is_none() {
                return Err(RuntimeError::invalid(
                    "container_image",
                    "OCI container mode requires a digest-pinned image",
                ));
            }
        }
        ImageSourceMode::VmDisk {
            base_disk_image,
            default_disk_blob,
        } => {
            if spec.container_image.is_none()
                && base_disk_image.is_none()
                && default_disk_blob.is_none()
            {
                return Err(RuntimeError::invalid(
                    "container_image",
                    "VM disk mode requires a base disk image or digest-pinned disk blob",
                ));
            }
        }
    }
    Ok(())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn resolve_vcpus(
    backend: &LibvirtBackend,
    spec: &LaunchSpec,
) -> Result<u16, RuntimeError> {
    match spec.resource_limits.cpu_cores {
        None => Ok(backend.config.defaults.vcpus),
        Some(cores) => {
            let rounded = cores.ceil();
            if !(1.0..=64.0).contains(&rounded) {
                return Err(RuntimeError::invalid(
                    "resource_limits.cpu_cores",
                    "libvirt vCPU count must be between 1 and 64",
                ));
            }
            Ok(rounded as u16)
        }
    }
}

pub(super) fn resolve_memory_kib(
    backend: &LibvirtBackend,
    spec: &LaunchSpec,
) -> Result<u64, RuntimeError> {
    let bytes = spec
        .resource_limits
        .memory_bytes
        .unwrap_or(backend.config.defaults.memory_bytes);
    if !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&bytes) {
        return Err(RuntimeError::invalid(
            "resource_limits.memory_bytes",
            "libvirt memory must be between 128 MiB and 256 GiB",
        ));
    }
    Ok(bytes.div_ceil(1024))
}
