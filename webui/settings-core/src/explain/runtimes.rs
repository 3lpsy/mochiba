use super::content::{Concept, node};

pub(super) fn lookup(key: &str) -> Option<Concept> {
    if key != "runtimes" {
        return None;
    }
    Some(Concept {
        title: "Runtimes",
        summary: "A runtime is how an orchestrator launches a harness. It is separate from where the orchestrator is deployed or how it is provisioned.",
        inputs: [
            node(
                "Provisioner or host",
                "Enrolled host or on-demand template",
                "machines",
            ),
            node("Profile", "Requested runtime and permissions", "profiles"),
        ],
        steps: [
            node(
                "Orchestrator",
                "Enrolls and reports its runtime",
                "machines",
            ),
            node("Session runtime", "Launches the harness", "runtimes"),
        ],
        points: [
            "Provisioning and session runtime are two independent layers: an orchestrator provisioned on Kubernetes, Docker, Podman, libvirt, Firecracker, Firemage, SSH, AWS EC2, boat.dev, or an external bridge can run any session runtime it is configured to support.",
            "Runtimes lists authenticated backend and capability reports from connected orchestrators alongside on-demand templates advertising each runtime.",
            "Configure runtimes on the orchestrator or template. A profile cannot enable a backend that its orchestrator does not support.",
        ],
        note: "On-demand templates provision a fresh orchestrator on Kubernetes, Docker, Podman, libvirt, Firecracker, Firemage, SSH, AWS EC2, boat.dev, or an external bridge before it enrolls and reports its runtime. Start or release on-demand orchestrators from Settings -> Orchestrators or the session launcher.",
        related: ["machines", "profiles", "networking"],
    })
}
