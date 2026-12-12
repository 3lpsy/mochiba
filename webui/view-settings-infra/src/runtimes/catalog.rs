use gatehouse_wire::RuntimeBackend;

#[derive(PartialEq)]
pub(super) struct Runtime {
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub benefit: &'static str,
    pub boundary: &'static str,
    pub setup: &'static str,
    pub backend: Option<RuntimeBackend>,
}

pub(super) const RUNTIMES: &[Runtime] = &[
    Runtime {
        id: "local",
        name: "Local process",
        backend: Some(RuntimeBackend::Local),
        summary: "Launch the harness as a child process in the orchestrator's environment.",
        benefit: "Fast startup and direct access to local project files. The current-user mode supports the workbench terminal, file browser and hosted editor.",
        boundary: "The profile chooses the orchestrator user or a configured Unix identity. A child running as the same user has no filesystem or network isolation from its orchestrator.",
        setup: "Configure the orchestrator with the local backend. This also covers a harness sharing a Docker or Podman container with its orchestrator; the container is the deployment, not a separate runtime for each session.",
    },
    Runtime {
        id: "docker",
        name: "Docker",
        backend: Some(RuntimeBackend::Docker),
        summary: "Launch each session in a separate Docker container.",
        benefit: "Use a reproducible image, container resource limits and independent session cleanup.",
        boundary: "Requires an accessible Docker engine and verified host identity mapping. Supports configurable verified host firewall NetworkIsolation, guest PTYs, loopback-only host port forwarding (OpenCode), and staged Git workspaces. Gatehouse registry-secret delivery is not connected to this launch path.",
        setup: "Configure the orchestrator with the Docker backend and engine access, or register a single-host on-demand Docker template. Profiles select a digest-pinned harness image and container identity.",
    },
    Runtime {
        id: "podman",
        name: "Podman",
        backend: Some(RuntimeBackend::Podman),
        summary: "Launch each session in a separate Podman container.",
        benefit: "Use OCI images, container resource limits and independent session cleanup through the Podman engine.",
        boundary: "Requires a local rootful Podman engine and verified host identity mapping for NetworkIsolation; rootless or remote engines fail isolation verification closed. Supports guest PTYs, loopback-only host port forwarding (OpenCode), and staged Git workspaces. Runtime policy support comes from reported capabilities.",
        setup: "Configure the orchestrator with the Podman backend, or register a single-host on-demand Podman template. Profiles select a digest-pinned harness image and identity. Gatehouse registry-secret delivery is not connected to this launch path.",
    },
    Runtime {
        id: "firemage",
        name: "Firemage microVM",
        backend: Some(RuntimeBackend::Firemage),
        summary: "Run the harness inside an enrolled Firemage guest.",
        benefit: "An on-demand orchestrator boots from a pinned image and releases its VM when the lease ends.",
        boundary: "Harnesses in one VM share its Unix identity. The Firemage network policy routes authorized destinations through the configured upstream proxy.",
        setup: "Select the Firemage backend in the orchestrator configuration and profile. Use an enrolled guest or choose an on-demand Firemage template when starting a session.",
    },
    Runtime {
        id: "firecracker",
        name: "Firecracker microVM",
        backend: Some(RuntimeBackend::Firecracker),
        summary: "Launch each session in a dedicated Firecracker microVM.",
        benefit: "Isolate each session in a minimal Linux microVM with its own kernel, vsock control channel, and either a digest-pinned OCI image or BYO rootfs drive.",
        boundary: "Requires a Linux KVM host, pinned guest kernel, and vsock guest supervisor. Supports configurable TAP firewall NetworkIsolation, vsock guest PTYs, private loopback vsock port forwarding (OpenCode), and staged Git workspace drives. Host workspace bind mounts and native auth file delivery are not advertised.",
        setup: "Configure the orchestrator with the Firecracker backend, guest kernel, optional jailer, and either an OCI image or BYO rootfs drive. Profiles select guest UID/GID and an optional digest-pinned OCI image.",
    },
    Runtime {
        id: "libvirt",
        name: "libvirt / QEMU",
        backend: Some(RuntimeBackend::Libvirt),
        summary: "Launch each session in a separate transient virtual machine managed through libvirt.",
        benefit: "Isolates sessions in a KVM guest using digest-pinned OCI container images or VM disk overlays with explicit vCPU, memory, disk and guest supervisor boundaries.",
        boundary: "Requires libvirt and KVM access on the virtualization host. Supports configurable managed nwfilter NetworkIsolation, virtio-serial guest PTYs, private loopback port forwarding (OpenCode), and staged Git workspaces. Loopback-only VM networking is not advertised.",
        setup: "Configure the orchestrator with the libvirt backend, connection URI, image source mode (OCI container with guest kernel or VM disk overlay) and optional nwfilter. Profiles choose guest UID/GID and an optional digest-pinned image or disk blob.",
    },
    Runtime {
        id: "kubernetes",
        name: "Kubernetes / k3s",
        backend: Some(RuntimeBackend::Kubernetes),
        summary: "Launch each session in a restricted, digest-pinned Kubernetes pod.",
        benefit: "Cluster scheduling, non-root pod security, explicit resource limits and UID-verified cleanup.",
        boundary: "Requires scoped namespace RBAC, a digest-pinned image, and a non-root UID/GID. Supports verified per-session NetworkPolicy NetworkIsolation (when CNI enforcement is attested), exec guest PTYs, private loopback port forwarding (OpenCode), and bounded staged Git bundle workspaces. Ephemeral emptyDir volumes do not support host filesystem browsing, and per-pod PID limits are not enforced by pod specs alone.",
        setup: "Configure the orchestrator with the Kubernetes backend, API URL, namespace and ServiceAccount token and CA files. Profiles select a digest-pinned image and non-root UID/GID.",
    },
    Runtime {
        id: "bwrap",
        name: "Bubblewrap (bwrap)",
        backend: Some(RuntimeBackend::Bwrap),
        summary: "Launch each session in a rootless Linux bubblewrap namespace sandbox.",
        benefit: "Fast rootless startup without a container daemon, isolated user, PID, mount, IPC, UTS, and network namespaces, bounded /tmp tmpfs, and direct staged workspace and Git SSH proxy support.",
        boundary: "Requires Linux unprivileged user namespaces and allowlisted read-only host system paths. Supports zero-network Disabled mode (--unshare-net), loopback-only mode, verified NetworkIsolation via a bind-mounted UDS egress bridge or pasta --splice-only, interactive PTYs, and host workspace browsing. Shares the host kernel and orchestrator OS UID outside the user namespace; optional memory and PID limits apply RLIMIT_AS and per-UID RLIMIT_NPROC rather than cgroup RSS.",
        setup: "Configure the orchestrator with backend = \"bwrap\" and [bwrap] settings (bwrap_bin, optional pasta_bin, state_dir, ro_bind_paths, tmpfs_size_mib, enable_netns_isolation, enable_pasta, max_memory_mib, max_pids). Profiles select the Bubblewrap (bwrap) execution target.",
    },
    Runtime {
        id: "in-process",
        name: "In process",
        backend: None,
        summary: "Planned embedded execution inside the orchestrator process.",
        benefit: "Intended for development and lightweight embedded integrations without a separate harness process.",
        boundary: "No process, user or network isolation. Production Claude, Codex and OpenCode adapters currently run as external processes.",
        setup: "Not available for session launch. Deterministic test fixtures are separate from a deployable embedded runtime.",
    },
];

pub fn lookup(id: &str) -> Option<&'static Runtime> {
    RUNTIMES.iter().find(|runtime| runtime.id == id)
}
