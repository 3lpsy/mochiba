use std::collections::BTreeSet;

use gatehouse_wire::{ExecutionMechanism, RuntimeCapability, RuntimePlacement};
use orch_config::OrchestratorConfig;

pub(super) fn collect_limitations(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    placement: RuntimePlacement,
    mechanism: ExecutionMechanism,
) -> Vec<String> {
    let mut limitations = Vec::new();
    collect_local_limitations(config, capabilities, placement, mechanism, &mut limitations);
    collect_container_limitations(capabilities, mechanism, &mut limitations);
    if mechanism == ExecutionMechanism::FiremageVm {
        limitations.push(
            "Harnesses inside one Firemage guest share its guest OS user identity.".to_owned(),
        );
    }
    collect_bwrap_limitations(config, capabilities, mechanism, &mut limitations);
    if capabilities.contains(&RuntimeCapability::HttpPolicy)
        && !capabilities.contains(&RuntimeCapability::NetworkIsolation)
    {
        limitations.push(
            "Network policy enforcement uses a per-session HTTP/HTTPS proxy and does not provide host packet isolation."
                .to_owned(),
        );
    }
    if config.network.git_ssh_proxy && !capabilities.contains(&RuntimeCapability::GitSshProxy) {
        limitations.push(
            "Filtered Git SSH agent proxying is unavailable on this runtime because the session home socket is not directly reachable from the sandbox."
                .to_owned(),
        );
    }
    collect_vm_limitations(config, capabilities, mechanism, &mut limitations);
    limitations
}

fn collect_local_limitations(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    placement: RuntimePlacement,
    mechanism: ExecutionMechanism,
    limitations: &mut Vec<String>,
) {
    if mechanism != ExecutionMechanism::LocalProcess {
        return;
    }
    if matches!(
        placement,
        RuntimePlacement::SharedContainer | RuntimePlacement::KubernetesPod
    ) {
        limitations.push(
            "Harnesses run as child processes inside the orchestrator container; placement does not isolate sessions from each other or the orchestrator."
                .to_owned(),
        );
    }
    if config.local.is_current_identity_allowed {
        limitations.push(
            "Current-user launches share the orchestrator OS user identity with no filesystem or secret boundary."
                .to_owned(),
        );
        if !config.local.allowed_uids.is_empty() {
            limitations.push(
                "Both current-user and allowlisted-UID launches are enabled on this orchestrator."
                    .to_owned(),
            );
        }
    } else if config.local.allowed_uids.is_empty() || config.local.allowed_gids.is_empty() {
        limitations.push(
            "No local UIDs and GIDs are allowlisted; local launches fail closed until configured."
                .to_owned(),
        );
    }
    if config.local.is_root_allowed {
        limitations
            .push("Root harness execution is enabled in local backend configuration.".to_owned());
    }
    if capabilities.contains(&RuntimeCapability::ServiceTunnels) {
        limitations.push(
            "Local service tunnels share the orchestrator host loopback namespace across local sessions."
                .to_owned(),
        );
    }
}

fn collect_container_limitations(
    capabilities: &BTreeSet<RuntimeCapability>,
    mechanism: ExecutionMechanism,
    limitations: &mut Vec<String>,
) {
    if matches!(
        mechanism,
        ExecutionMechanism::DockerContainer | ExecutionMechanism::PodmanContainer
    ) {
        if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
            limitations.push(
                "Per-session network policy enforcement is not advertised by this container backend."
                    .to_owned(),
            );
        }
        if !capabilities.contains(&RuntimeCapability::Pty) {
            limitations.push("Container PTYs are not advertised by this backend.".to_owned());
        }
    }
    if mechanism == ExecutionMechanism::KubernetesPod {
        if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
            limitations.push(
                "Per-session Kubernetes NetworkPolicy enforcement is not verified or advertised by this backend."
                    .to_owned(),
            );
        }
        if !capabilities.contains(&RuntimeCapability::Pty) {
            limitations.push("Pod PTYs are not advertised by this Kubernetes backend.".to_owned());
        }
        limitations.push(
            "Pods use ephemeral emptyDir workspace and home volumes; host workspace sync and filesystem browsing are unavailable."
                .to_owned(),
        );
        limitations
            .push("Per-pod PID limits are not enforced by pod specifications alone.".to_owned());
    }
}

fn collect_bwrap_limitations(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    mechanism: ExecutionMechanism,
    limitations: &mut Vec<String>,
) {
    if mechanism != ExecutionMechanism::BwrapSandbox {
        return;
    }
    if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
        limitations.push(
            "Per-session network policy enforcement is not verified or advertised by this bubblewrap backend."
                .to_owned(),
        );
    }
    if !config.bwrap.is_netns_isolation_enabled {
        limitations.push(
            "Bubblewrap network namespace isolation is disabled in configuration.".to_owned(),
        );
    }
    if !capabilities.contains(&RuntimeCapability::Pty) {
        limitations.push(
            "Interactive sandbox PTYs are not verified or advertised by this bubblewrap backend."
                .to_owned(),
        );
    }
    limitations.push(
        "Bubblewrap shares the host Linux kernel and allowlisted read-only host OS roots."
            .to_owned(),
    );
    limitations.push(
        "Optional bubblewrap memory and PID limits enforce RLIMIT_AS and per-UID RLIMIT_NPROC rather than cgroup RSS."
            .to_owned(),
    );
}

fn collect_vm_limitations(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    mechanism: ExecutionMechanism,
    limitations: &mut Vec<String>,
) {
    if mechanism == ExecutionMechanism::LibvirtVm {
        if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
            limitations.push(
                "Per-session network policy enforcement is not advertised by this libvirt backend."
                    .to_owned(),
            );
        }
        if config.libvirt.nwfilter.is_none()
            && !capabilities.contains(&RuntimeCapability::NetworkIsolation)
        {
            limitations.push(
                "No libvirt nwfilter is configured for virtual network interfaces.".to_owned(),
            );
        }
        if config.libvirt.is_root_allowed {
            limitations.push(
                "Root guest execution is enabled in libvirt backend configuration.".to_owned(),
            );
        }
        if !capabilities.contains(&RuntimeCapability::Pty) {
            limitations.push("VM guest PTYs are not advertised by this backend.".to_owned());
        }
    }
    if mechanism == ExecutionMechanism::FirecrackerVm {
        if config.firecracker.jailer_bin.is_none() {
            limitations.push(
                "Firecracker jailer is not configured; VMM processes launch directly on the host."
                    .to_owned(),
            );
        }
        if config.firecracker.is_root_allowed {
            limitations.push(
                "Root guest execution is enabled in Firecracker backend configuration.".to_owned(),
            );
        }
        if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
            limitations.push(
                "Per-session network policy enforcement is not advertised by this Firecracker backend."
                    .to_owned(),
            );
        }
        if !capabilities.contains(&RuntimeCapability::Pty) {
            limitations
                .push("Guest PTYs are not advertised by this Firecracker backend.".to_owned());
        }
        limitations.push(
            "Host workspace bind mounts and native auth file delivery into Firecracker guests are not yet supported."
                .to_owned(),
        );
    }
}
