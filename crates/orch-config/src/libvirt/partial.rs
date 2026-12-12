use std::path::{Path, PathBuf};

use gatehouse_cli::{ConfigArgs, LibvirtImageSource, LibvirtSupervisorTransport};
use serde::Deserialize;

use crate::env_parse::EnvReader;
use crate::{ConfigError, LibvirtRuntimeConfig};

const DEFAULT_KERNEL_CMDLINE: &str = "console=ttyS0 root=/dev/vda rw init=/sbin/init";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PartialLibvirtConfig {
    pub connection_uri: Option<String>,
    pub state_directory: Option<PathBuf>,
    pub network: Option<String>,
    pub nwfilter: Option<String>,
    pub network_isolation_enabled: Option<bool>,
    pub enable_guest_pty: Option<bool>,
    pub enable_port_forward: Option<bool>,
    pub image_source: Option<LibvirtImageSource>,
    pub default_image: Option<String>,
    pub base_disk_image: Option<PathBuf>,
    pub kernel_path: Option<PathBuf>,
    pub initrd_path: Option<PathBuf>,
    pub kernel_cmdline: Option<String>,
    pub vcpus: Option<u16>,
    pub memory_bytes: Option<u64>,
    pub disk_bytes: Option<u64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub allow_root: Option<bool>,
    pub supervisor_transport: Option<LibvirtSupervisorTransport>,
    pub supervisor_socket_dir: Option<PathBuf>,
    pub virsh_executable: Option<String>,
    pub qemu_img_executable: Option<String>,
    pub oci_tool_executable: Option<String>,
    pub mkfs_ext4_executable: Option<String>,
    pub seed_tool_executable: Option<String>,
}

impl PartialLibvirtConfig {
    pub fn merge(&mut self, higher: Self) {
        macro_rules! replace {
            ($($field:ident),+ $(,)?) => {
                $(if higher.$field.is_some() { self.$field = higher.$field; })+
            };
        }
        replace!(
            connection_uri,
            state_directory,
            network,
            nwfilter,
            network_isolation_enabled,
            enable_guest_pty,
            enable_port_forward,
            image_source,
            default_image,
            base_disk_image,
            kernel_path,
            initrd_path,
            kernel_cmdline,
            vcpus,
            memory_bytes,
            disk_bytes,
            uid,
            gid,
            allow_root,
            supervisor_transport,
            supervisor_socket_dir,
            virsh_executable,
            qemu_img_executable,
            oci_tool_executable,
            mkfs_ext4_executable,
            seed_tool_executable,
        );
    }

    pub fn absolutize_paths(&mut self, base: &Path) {
        for slot in [
            &mut self.state_directory,
            &mut self.base_disk_image,
            &mut self.kernel_path,
            &mut self.initrd_path,
            &mut self.supervisor_socket_dir,
        ] {
            if let Some(path) = slot
                && !path.as_os_str().is_empty()
                && !path.is_absolute()
            {
                *path = base.join(&*path);
            }
        }
    }

    pub fn from_args(args: &ConfigArgs) -> Self {
        Self {
            connection_uri: args.libvirt_connection.clone(),
            state_directory: args.libvirt_state_dir.clone(),
            network: args.libvirt_network.clone(),
            nwfilter: args.libvirt_nwfilter.clone(),
            network_isolation_enabled: None,
            enable_guest_pty: None,
            enable_port_forward: None,
            image_source: args.libvirt_image_source,
            default_image: args.libvirt_default_image.clone(),
            base_disk_image: args.libvirt_base_disk_image.clone(),
            kernel_path: args.libvirt_kernel_path.clone(),
            initrd_path: args.libvirt_initrd_path.clone(),
            kernel_cmdline: args.libvirt_kernel_cmdline.clone(),
            vcpus: args.libvirt_vcpus,
            memory_bytes: args.libvirt_memory_bytes,
            disk_bytes: args.libvirt_disk_bytes,
            uid: args.libvirt_uid,
            gid: args.libvirt_gid,
            allow_root: args.libvirt_allow_root,
            supervisor_transport: args.libvirt_supervisor_transport,
            supervisor_socket_dir: args.libvirt_supervisor_socket_dir.clone(),
            virsh_executable: args.libvirt_virsh_executable.clone(),
            qemu_img_executable: args.libvirt_qemu_img_executable.clone(),
            oci_tool_executable: args.libvirt_oci_tool_executable.clone(),
            mkfs_ext4_executable: args.libvirt_mkfs_ext4_executable.clone(),
            seed_tool_executable: args.libvirt_seed_tool_executable.clone(),
        }
    }

    pub fn from_env(reader: &EnvReader<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            connection_uri: reader.string("GATEHOUSE_ORCH_LIBVIRT_CONNECTION")?,
            state_directory: reader.path("GATEHOUSE_ORCH_LIBVIRT_STATE_DIR")?,
            network: reader.string("GATEHOUSE_ORCH_LIBVIRT_NETWORK")?,
            nwfilter: reader.string("GATEHOUSE_ORCH_LIBVIRT_NWFILTER")?,
            network_isolation_enabled: reader
                .parse("GATEHOUSE_ORCH_LIBVIRT_NETWORK_ISOLATION_ENABLED")?,
            enable_guest_pty: reader.parse("GATEHOUSE_ORCH_LIBVIRT_ENABLE_GUEST_PTY")?,
            enable_port_forward: reader.parse("GATEHOUSE_ORCH_LIBVIRT_ENABLE_PORT_FORWARD")?,
            image_source: reader.parse("GATEHOUSE_ORCH_LIBVIRT_IMAGE_SOURCE")?,
            default_image: reader.string("GATEHOUSE_ORCH_LIBVIRT_DEFAULT_IMAGE")?,
            base_disk_image: reader.path("GATEHOUSE_ORCH_LIBVIRT_BASE_DISK_IMAGE")?,
            kernel_path: reader.path("GATEHOUSE_ORCH_LIBVIRT_KERNEL_PATH")?,
            initrd_path: reader.path("GATEHOUSE_ORCH_LIBVIRT_INITRD_PATH")?,
            kernel_cmdline: reader.string("GATEHOUSE_ORCH_LIBVIRT_KERNEL_CMDLINE")?,
            vcpus: reader.parse("GATEHOUSE_ORCH_LIBVIRT_VCPUS")?,
            memory_bytes: reader.parse("GATEHOUSE_ORCH_LIBVIRT_MEMORY_BYTES")?,
            disk_bytes: reader.parse("GATEHOUSE_ORCH_LIBVIRT_DISK_BYTES")?,
            uid: reader.parse("GATEHOUSE_ORCH_LIBVIRT_UID")?,
            gid: reader.parse("GATEHOUSE_ORCH_LIBVIRT_GID")?,
            allow_root: reader.parse("GATEHOUSE_ORCH_LIBVIRT_ALLOW_ROOT")?,
            supervisor_transport: reader.parse("GATEHOUSE_ORCH_LIBVIRT_SUPERVISOR_TRANSPORT")?,
            supervisor_socket_dir: reader.path("GATEHOUSE_ORCH_LIBVIRT_SUPERVISOR_SOCKET_DIR")?,
            virsh_executable: reader.string("GATEHOUSE_ORCH_LIBVIRT_VIRSH_EXECUTABLE")?,
            qemu_img_executable: reader.string("GATEHOUSE_ORCH_LIBVIRT_QEMU_IMG_EXECUTABLE")?,
            oci_tool_executable: reader.string("GATEHOUSE_ORCH_LIBVIRT_OCI_TOOL_EXECUTABLE")?,
            mkfs_ext4_executable: reader.string("GATEHOUSE_ORCH_LIBVIRT_MKFS_EXT4_EXECUTABLE")?,
            seed_tool_executable: reader.string("GATEHOUSE_ORCH_LIBVIRT_SEED_TOOL_EXECUTABLE")?,
        })
    }

    pub fn resolve(self, data_dir: &Path) -> LibvirtRuntimeConfig {
        let state_directory = self
            .state_directory
            .unwrap_or_else(|| data_dir.join("libvirt"));
        let supervisor_socket_dir = self
            .supervisor_socket_dir
            .unwrap_or_else(|| state_directory.join("sockets"));
        LibvirtRuntimeConfig {
            connection_uri: self
                .connection_uri
                .unwrap_or_else(|| "qemu:///system".to_owned()),
            state_directory,
            network: self.network.unwrap_or_else(|| "default".to_owned()),
            nwfilter: self.nwfilter,
            is_network_isolation_enabled: self.network_isolation_enabled.unwrap_or(false),
            is_guest_pty_enabled: self.enable_guest_pty.unwrap_or(true),
            is_port_forward_enabled: self.enable_port_forward.unwrap_or(true),
            image_source: self
                .image_source
                .unwrap_or(LibvirtImageSource::OciContainer),
            default_image: self.default_image,
            base_disk_image: self.base_disk_image,
            kernel_path: self.kernel_path,
            initrd_path: self.initrd_path,
            kernel_cmdline: self
                .kernel_cmdline
                .unwrap_or_else(|| DEFAULT_KERNEL_CMDLINE.to_owned()),
            vcpus: self.vcpus.unwrap_or(2),
            memory_bytes: self.memory_bytes.unwrap_or(4 * 1024 * 1024 * 1024),
            disk_bytes: self.disk_bytes.unwrap_or(10 * 1024 * 1024 * 1024),
            uid: self.uid.unwrap_or(10_001),
            gid: self.gid.unwrap_or(10_001),
            is_root_allowed: self.allow_root.unwrap_or(false),
            supervisor_transport: self
                .supervisor_transport
                .unwrap_or(LibvirtSupervisorTransport::VirtioSerial),
            supervisor_socket_dir,
            virsh_executable: self.virsh_executable.unwrap_or_else(|| "virsh".to_owned()),
            qemu_img_executable: self
                .qemu_img_executable
                .unwrap_or_else(|| "qemu-img".to_owned()),
            oci_tool_executable: self
                .oci_tool_executable
                .unwrap_or_else(|| "oras".to_owned()),
            mkfs_ext4_executable: self
                .mkfs_ext4_executable
                .unwrap_or_else(|| "mkfs.ext4".to_owned()),
            seed_tool_executable: self
                .seed_tool_executable
                .unwrap_or_else(|| "cloud-localds".to_owned()),
        }
    }
}
