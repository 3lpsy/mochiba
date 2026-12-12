use std::path::{Component, Path, PathBuf};

use orch_runtime::RuntimeError;

const MIN_MEMORY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024 * 1024;
const MIN_DISK_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DISK_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSourceMode {
    /// Pull and unpack a digest-pinned OCI container image into a private VM rootfs disk.
    OciContainer {
        kernel_path: PathBuf,
        initrd_path: Option<PathBuf>,
        kernel_cmdline: String,
        default_image: Option<String>,
    },
    /// Boot a private qcow2 overlay over a local base disk or a digest-pinned OCI raw disk blob.
    VmDisk {
        base_disk_image: Option<PathBuf>,
        default_disk_blob: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorTransport {
    VirtioSerial { socket_directory: PathBuf },
    Vsock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPaths {
    pub virsh: String,
    pub qemu_img: String,
    pub oci_tool: String,
    pub mkfs_ext4: String,
    pub seed_tool: String,
}

impl Default for ToolPaths {
    fn default() -> Self {
        Self {
            virsh: "virsh".to_owned(),
            qemu_img: "qemu-img".to_owned(),
            oci_tool: "oras".to_owned(),
            mkfs_ext4: "mkfs.ext4".to_owned(),
            seed_tool: "cloud-localds".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainDefaults {
    pub vcpus: u16,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
    pub uid: u32,
    pub gid: u32,
    pub is_root_allowed: bool,
}

impl Default for DomainDefaults {
    fn default() -> Self {
        Self {
            vcpus: 2,
            memory_bytes: 4 * 1024 * 1024 * 1024,
            disk_bytes: 10 * 1024 * 1024 * 1024,
            uid: 10_001,
            gid: 10_001,
            is_root_allowed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct LibvirtBackendConfig {
    pub connection_uri: String,
    pub state_directory: PathBuf,
    pub network: String,
    pub nwfilter: Option<String>,
    pub is_network_isolation_enabled: bool,
    pub is_guest_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub image_source: ImageSourceMode,
    pub supervisor_transport: SupervisorTransport,
    pub defaults: DomainDefaults,
    pub tools: ToolPaths,
}

impl LibvirtBackendConfig {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        if !is_valid_connection_uri(&self.connection_uri) {
            return Err(RuntimeError::invalid(
                "libvirt.connection_uri",
                "must be a valid qemu libvirt URI",
            ));
        }
        ensure_clean_path(&self.state_directory, "libvirt.state_directory")?;
        if !is_valid_identifier(&self.network) {
            return Err(RuntimeError::invalid(
                "libvirt.network",
                "must be an ASCII libvirt network name up to 63 bytes",
            ));
        }
        if let Some(filter) = &self.nwfilter
            && !is_valid_identifier(filter)
        {
            return Err(RuntimeError::invalid(
                "libvirt.nwfilter",
                "must be an ASCII libvirt nwfilter name up to 63 bytes",
            ));
        }
        self.ensure_defaults_valid()?;
        self.ensure_tools_valid()?;
        self.ensure_image_source_valid()?;
        if let SupervisorTransport::VirtioSerial { socket_directory } = &self.supervisor_transport {
            ensure_clean_path(socket_directory, "libvirt.supervisor_socket_dir")?;
        }
        Ok(())
    }

    fn ensure_defaults_valid(&self) -> Result<(), RuntimeError> {
        if !(1..=64).contains(&self.defaults.vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&self.defaults.memory_bytes)
            || !(MIN_DISK_BYTES..=MAX_DISK_BYTES).contains(&self.defaults.disk_bytes)
        {
            return Err(RuntimeError::invalid(
                "libvirt.defaults",
                "vcpus, memory_bytes, and disk_bytes must be within supported bounds",
            ));
        }
        if !self.defaults.is_root_allowed && (self.defaults.uid == 0 || self.defaults.gid == 0) {
            return Err(RuntimeError::invalid(
                "libvirt.defaults.uid",
                "root guest identity requires is_root_allowed",
            ));
        }
        Ok(())
    }

    fn ensure_tools_valid(&self) -> Result<(), RuntimeError> {
        for (field, executable) in [
            ("libvirt.tools.virsh", &self.tools.virsh),
            ("libvirt.tools.qemu_img", &self.tools.qemu_img),
            ("libvirt.tools.oci_tool", &self.tools.oci_tool),
            ("libvirt.tools.mkfs_ext4", &self.tools.mkfs_ext4),
            ("libvirt.tools.seed_tool", &self.tools.seed_tool),
        ] {
            if executable.trim().is_empty() || executable.len() > 4_096 || executable.contains('\0')
            {
                return Err(RuntimeError::invalid(
                    field,
                    "must be a non-empty command name",
                ));
            }
        }
        Ok(())
    }

    fn ensure_image_source_valid(&self) -> Result<(), RuntimeError> {
        match &self.image_source {
            ImageSourceMode::OciContainer {
                kernel_path,
                initrd_path,
                kernel_cmdline,
                default_image,
            } => {
                ensure_clean_path(kernel_path, "libvirt.kernel_path")?;
                if let Some(initrd) = initrd_path {
                    ensure_clean_path(initrd, "libvirt.initrd_path")?;
                }
                if kernel_cmdline.len() > 2_048 || kernel_cmdline.chars().any(char::is_control) {
                    return Err(RuntimeError::invalid(
                        "libvirt.kernel_cmdline",
                        "must be single-line text up to 2048 bytes",
                    ));
                }
                if let Some(image) = default_image {
                    ensure_pinned_image(image, "libvirt.default_image")?;
                }
            }
            ImageSourceMode::VmDisk {
                base_disk_image,
                default_disk_blob,
            } => {
                if base_disk_image.is_none() && default_disk_blob.is_none() {
                    return Err(RuntimeError::invalid(
                        "libvirt.image_source",
                        "VM disk mode requires base_disk_image or default_disk_blob",
                    ));
                }
                if let Some(base) = base_disk_image {
                    ensure_clean_path(base, "libvirt.base_disk_image")?;
                }
                if let Some(blob) = default_disk_blob {
                    ensure_pinned_image(blob, "libvirt.default_disk_blob")?;
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn is_valid_connection_uri(uri: &str) -> bool {
    matches!(
        uri,
        "qemu:///system" | "qemu:///session" | "qemu+unix:///system" | "qemu+unix:///session"
    )
}

pub(crate) fn is_valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

pub(crate) fn ensure_clean_path(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeError::invalid(
            field,
            "must be a clean absolute path",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_pinned_image(image: &str, field: &'static str) -> Result<(), RuntimeError> {
    if orch_image_ref::ensure_digest_pinned(image).is_err() {
        return Err(RuntimeError::invalid(
            field,
            "must be pinned with an sha256 digest",
        ));
    }
    Ok(())
}
