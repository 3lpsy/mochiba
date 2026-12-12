use std::path::PathBuf;

use clap::{ArgAction, Args};

use crate::{
    BackendSelection, DockerNetwork, FirecrackerBootMode, KubernetesDnsPolicy, LibvirtImageSource,
    LibvirtSupervisorTransport, PlacementSelection,
};

#[derive(Debug, Clone, Default, Args)]
pub struct ConfigArgs {
    /// TOML configuration file. `GATEHOUSE_ORCH_CONFIG` is the env equivalent.
    #[arg(short, long)]
    pub config: Option<PathBuf>,
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    #[arg(long)]
    pub session_home_root: Option<PathBuf>,
    #[arg(long)]
    pub backend: Option<BackendSelection>,
    #[arg(long)]
    pub placement: Option<PlacementSelection>,
    #[arg(long = "allowed-workspace-root", action = ArgAction::Append)]
    pub allowed_workspace_roots: Option<Vec<PathBuf>>,
    #[arg(long = "workspace-git-origin", action = ArgAction::Append)]
    pub workspace_git_origins: Option<Vec<String>>,
    #[arg(long)]
    pub workspace_git_ca_file: Option<PathBuf>,
    #[arg(long)]
    pub workspace_git_ssh_known_hosts_file: Option<PathBuf>,
    #[arg(long)]
    pub agent_tools_endpoint: Option<String>,
    #[arg(long)]
    pub agent_tools_ca_file: Option<PathBuf>,
    #[arg(long)]
    pub mcp_bridge_executable: Option<PathBuf>,
    #[arg(long = "shared-storage-root", action = ArgAction::Append)]
    pub shared_storage_roots: Option<Vec<String>>,
    #[arg(long)]
    pub max_sessions: Option<usize>,
    #[arg(long)]
    pub shutdown_grace_ms: Option<u64>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub local_current_identity: Option<bool>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub local_allow_root: Option<bool>,
    #[arg(long = "local-allowed-uid", action = ArgAction::Append)]
    pub local_allowed_uids: Option<Vec<u32>>,
    #[arg(long = "local-allowed-gid", action = ArgAction::Append)]
    pub local_allowed_gids: Option<Vec<u32>>,
    #[arg(long)]
    pub docker_identity_mapping: Option<crate::ContainerIdentityMapping>,
    #[arg(long)]
    pub podman_identity_mapping: Option<crate::ContainerIdentityMapping>,
    #[arg(long)]
    pub docker_executable: Option<String>,
    #[arg(long)]
    pub docker_default_image: Option<String>,
    #[arg(long)]
    pub docker_network: Option<DockerNetwork>,
    #[arg(long)]
    pub docker_memory_bytes: Option<u64>,
    #[arg(long)]
    pub docker_cpu_cores: Option<f64>,
    #[arg(long)]
    pub docker_pids: Option<u32>,
    #[arg(long)]
    pub docker_tmpfs_bytes: Option<u64>,
    #[arg(long)]
    pub docker_uid: Option<u32>,
    #[arg(long)]
    pub docker_gid: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub docker_allow_root: Option<bool>,
    #[arg(long)]
    pub podman_executable: Option<String>,
    #[arg(long)]
    pub podman_default_image: Option<String>,
    #[arg(long)]
    pub podman_network: Option<DockerNetwork>,
    #[arg(long)]
    pub podman_memory_bytes: Option<u64>,
    #[arg(long)]
    pub podman_cpu_cores: Option<f64>,
    #[arg(long)]
    pub podman_pids: Option<u32>,
    #[arg(long)]
    pub podman_tmpfs_bytes: Option<u64>,
    #[arg(long)]
    pub podman_uid: Option<u32>,
    #[arg(long)]
    pub podman_gid: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub podman_allow_root: Option<bool>,
    #[arg(long)]
    pub kubernetes_api_url: Option<String>,
    #[arg(long)]
    pub kubernetes_namespace: Option<String>,
    #[arg(long)]
    pub kubernetes_token_file: Option<PathBuf>,
    #[arg(long)]
    pub kubernetes_ca_file: Option<PathBuf>,
    #[arg(long)]
    pub kubernetes_default_image: Option<String>,
    #[arg(long)]
    pub kubernetes_memory_bytes: Option<u64>,
    #[arg(long)]
    pub kubernetes_cpu_cores: Option<f64>,
    #[arg(long)]
    pub kubernetes_ephemeral_storage_bytes: Option<u64>,
    #[arg(long)]
    pub kubernetes_tmpfs_bytes: Option<u64>,
    #[arg(long)]
    pub kubernetes_uid: Option<u32>,
    #[arg(long)]
    pub kubernetes_gid: Option<u32>,
    #[arg(long)]
    pub kubernetes_runtime_class_name: Option<String>,
    #[arg(long)]
    pub kubernetes_service_account_name: Option<String>,
    #[arg(long)]
    pub kubernetes_dns_policy: Option<KubernetesDnsPolicy>,
    #[arg(long = "kubernetes-dns-nameserver", action = ArgAction::Append)]
    pub kubernetes_dns_nameservers: Option<Vec<String>>,
    #[arg(long = "kubernetes-dns-search", action = ArgAction::Append)]
    pub kubernetes_dns_searches: Option<Vec<String>>,
    #[arg(long = "kubernetes-image-pull-secret", action = ArgAction::Append)]
    pub kubernetes_image_pull_secrets: Option<Vec<String>>,
    #[arg(long)]
    pub kubernetes_active_deadline_seconds: Option<u64>,
    #[arg(long)]
    pub kubernetes_termination_grace_seconds: Option<u64>,
    #[arg(long)]
    pub libvirt_connection: Option<String>,
    #[arg(long)]
    pub libvirt_state_dir: Option<PathBuf>,
    #[arg(long)]
    pub libvirt_network: Option<String>,
    #[arg(long)]
    pub libvirt_nwfilter: Option<String>,
    #[arg(long)]
    pub libvirt_image_source: Option<LibvirtImageSource>,
    #[arg(long)]
    pub libvirt_default_image: Option<String>,
    #[arg(long)]
    pub libvirt_base_disk_image: Option<PathBuf>,
    #[arg(long)]
    pub libvirt_kernel_path: Option<PathBuf>,
    #[arg(long)]
    pub libvirt_initrd_path: Option<PathBuf>,
    #[arg(long)]
    pub libvirt_kernel_cmdline: Option<String>,
    #[arg(long)]
    pub libvirt_vcpus: Option<u16>,
    #[arg(long)]
    pub libvirt_memory_bytes: Option<u64>,
    #[arg(long)]
    pub libvirt_disk_bytes: Option<u64>,
    #[arg(long)]
    pub libvirt_uid: Option<u32>,
    #[arg(long)]
    pub libvirt_gid: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub libvirt_allow_root: Option<bool>,
    #[arg(long)]
    pub libvirt_supervisor_transport: Option<LibvirtSupervisorTransport>,
    #[arg(long)]
    pub libvirt_supervisor_socket_dir: Option<PathBuf>,
    #[arg(long)]
    pub libvirt_virsh_executable: Option<String>,
    #[arg(long)]
    pub libvirt_qemu_img_executable: Option<String>,
    #[arg(long)]
    pub libvirt_oci_tool_executable: Option<String>,
    #[arg(long)]
    pub libvirt_mkfs_ext4_executable: Option<String>,
    #[arg(long)]
    pub libvirt_seed_tool_executable: Option<String>,
    #[arg(long)]
    pub firecracker_bin: Option<PathBuf>,
    #[arg(long)]
    pub firecracker_jailer_bin: Option<PathBuf>,
    #[arg(long)]
    pub firecracker_jailer_uid: Option<u32>,
    #[arg(long)]
    pub firecracker_jailer_gid: Option<u32>,
    #[arg(long)]
    pub firecracker_state_dir: Option<PathBuf>,
    #[arg(long)]
    pub firecracker_boot_mode: Option<FirecrackerBootMode>,
    #[arg(long)]
    pub firecracker_kernel_image_path: Option<PathBuf>,
    #[arg(long)]
    pub firecracker_kernel_image_sha256: Option<String>,
    #[arg(long)]
    pub firecracker_boot_args: Option<String>,
    #[arg(long)]
    pub firecracker_default_image: Option<String>,
    #[arg(long)]
    pub firecracker_image_puller_bin: Option<String>,
    #[arg(long)]
    pub firecracker_mkfs_ext4_bin: Option<String>,
    #[arg(long)]
    pub firecracker_rootfs_image_path: Option<PathBuf>,
    #[arg(long)]
    pub firecracker_rootfs_image_sha256: Option<String>,
    #[arg(long)]
    pub firecracker_vcpu_count: Option<u8>,
    #[arg(long)]
    pub firecracker_memory_mib: Option<u32>,
    #[arg(long)]
    pub firecracker_rootfs_size_mib: Option<u64>,
    #[arg(long)]
    pub firecracker_scratch_size_mib: Option<u64>,
    #[arg(long)]
    pub firecracker_vsock_cid_min: Option<u32>,
    #[arg(long)]
    pub firecracker_vsock_cid_max: Option<u32>,
    #[arg(long)]
    pub firecracker_vsock_supervisor_port: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub firecracker_network_enabled: Option<bool>,
    #[arg(long)]
    pub firecracker_tap_prefix: Option<String>,
    #[arg(long)]
    pub firecracker_ip_helper_bin: Option<String>,
    #[arg(long)]
    pub firecracker_uid: Option<u32>,
    #[arg(long)]
    pub firecracker_gid: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub firecracker_allow_root: Option<bool>,
    #[arg(long)]
    pub bwrap_bin: Option<PathBuf>,
    #[arg(long)]
    pub bwrap_pasta_bin: Option<PathBuf>,
    #[arg(long)]
    pub bwrap_state_dir: Option<PathBuf>,
    #[arg(long = "bwrap-ro-bind-path", action = ArgAction::Append)]
    pub bwrap_ro_bind_paths: Option<Vec<PathBuf>>,
    #[arg(long)]
    pub bwrap_tmpfs_size_mib: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub bwrap_enable_netns_isolation: Option<bool>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub bwrap_enable_pasta: Option<bool>,
    #[arg(long)]
    pub bwrap_max_memory_mib: Option<u64>,
    #[arg(long)]
    pub bwrap_max_pids: Option<u32>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub antigravity_enabled: Option<bool>,
    #[arg(long)]
    pub antigravity_executable: Option<String>,
    #[arg(long)]
    pub antigravity_image: Option<String>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub codex_enabled: Option<bool>,
    #[arg(long)]
    pub codex_executable: Option<String>,
    #[arg(long)]
    pub codex_image: Option<String>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub claude_enabled: Option<bool>,
    #[arg(long)]
    pub claude_executable: Option<String>,
    #[arg(long)]
    pub claude_image: Option<String>,
    #[arg(long)]
    pub claude_max_line_bytes: Option<usize>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub opencode_enabled: Option<bool>,
    #[arg(long)]
    pub opencode_executable: Option<String>,
    #[arg(long)]
    pub opencode_image: Option<String>,
    #[arg(long)]
    pub opencode_startup_timeout_ms: Option<u64>,
    #[arg(long)]
    pub opencode_request_timeout_ms: Option<u64>,
    #[arg(long)]
    pub opencode_container_port: Option<u16>,
    #[arg(long)]
    pub opencode_max_sse_reconnects: Option<u8>,
    #[arg(long, action = ArgAction::Set, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub network_service_tunnels: Option<bool>,
    #[arg(long = "network-reserved-loopback-port", action = ArgAction::Append)]
    pub network_reserved_loopback_ports: Option<Vec<u16>>,
}
