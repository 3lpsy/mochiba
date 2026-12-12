use super::content::{Concept, node};

fn agent_tools() -> Concept {
    Concept {
        title: "Agent tools",
        summary: "Agent tools expose Mochiba's authenticated MCP bridge inside a session so authorized agents can inspect sibling sessions, spawn child sessions, or launch on-demand orchestrators.",
        inputs: [
            node(
                "Profile ceiling",
                "Enabled tools, scope, targets, and limits",
                "profiles",
            ),
            node(
                "Session grants",
                "Per-session narrowing and explicit cross-session access",
                "agent-tools",
            ),
        ],
        steps: [
            node(
                "MCP bridge",
                "Delivers short-lived session-bound credentials",
                "machines",
            ),
            node(
                "Gatehouse",
                "Re-evaluates policy and records metadata-only audit",
                "agent-tools",
            ),
        ],
        points: [
            "Profiles are deny-by-default: enable the MCP bridge and select exact tools, target profiles, and JIT templates per profile.",
            "Running sessions may only narrow their profile ceiling; explicit cross-session grants remain strictly single-owner and immediately revocable.",
            "Stopping a parent session cascades token revocation to all spawned descendants, and every allow or deny decision is logged without prompts or file contents.",
        ],
        note: "Agent tool bearer tokens are isolated from user API tokens and never enter harness arguments, transcripts, or audit records.",
        related: ["profiles", "machines", "runtimes"],
    }
}

pub(super) fn lookup(key: &str) -> Option<Concept> {
    let value = match key {
        "agent-tools" => agent_tools(),
        "skills" => Concept {
            title: "Skills",
            summary: "Skills are reusable instructions and supporting files. Add a skill once, then enable it in the profiles that need it.",
            inputs: [
                node("Static", "Write the skill content", ""),
                node("Remote source", "URL or Git repository", ""),
            ],
            steps: [
                node("Skill catalog", "Gatehouse caches the content", "skills"),
                node("Profile", "Enables it for the harness", "profiles"),
            ],
            points: [
                "Use Static for content maintained in Mochiba.",
                "Use Remote URL or Git Repository to import a skill from a supported source.",
                "Refresh a remote skill to update its cache. New sessions use the refreshed version.",
            ],
            note: "The orchestrator places enabled skills in the harness's native skill directory. Assets are the separate option for files at an explicit destination.",
            related: ["profiles", "assets", "machines"],
        },
        "assets" => Concept {
            title: "Assets",
            summary: "Assets are files a profile places in a session. Use them for configuration, instructions and other project files that need a specific destination.",
            inputs: [
                node("File content", "Configuration or project data", ""),
                node("Destination", "An allowed relative path", ""),
            ],
            steps: [
                node("Profile asset", "Content and placement", "assets"),
                node("Session files", "Materialized at launch", ""),
            ],
            points: [
                "Choose the asset kind and its destination.",
                "Attach assets to the profile that should supply them.",
                "Keep passwords and tokens in Secrets rather than ordinary file content.",
            ],
            note: "Skills have their own catalog and harness-managed placement. Use a skill when the file is intended to teach the agent a reusable task.",
            related: ["profiles", "skills", "secrets"],
        },
        "secrets" => Concept {
            title: "Secrets",
            summary: "Secrets hold sensitive values used by tools and services, such as environment variables or registry credentials. AI provider authentication has its own AI Credentials section.",
            inputs: [
                node("Secret", "Value and delivery type", "secrets"),
                node("Use policy", "Owners, profiles and grants", "teams"),
            ],
            steps: [
                node("Profile binding", "Selects an allowed delivery", "profiles"),
                node("Runtime", "Receives it when authorized", "machines"),
            ],
            points: [
                "Choose a form that matches the secret's purpose.",
                "Allow reuse across the profiles and harnesses that need it.",
                "Profile bindings currently deliver environment secrets; other service types need their corresponding runtime integration.",
            ],
            note: "Shareable does not mean public. Owners manage secrets; explicit grants and delivery rules decide who may use them. Revocation cannot recall values already delivered.",
            related: ["profiles", "credentials", "teams"],
        },
        "machines" => Concept {
            title: "Orchestrators",
            summary: "An orchestrator connects Gatehouse to the environment where agents run. Orchestrators can be enrolled directly or provisioned on demand from templates.",
            inputs: [
                node(
                    "Provisioner or host",
                    "Enrolled host or on-demand template",
                    "machines",
                ),
                node("Profile", "Permitted runtime requirements", "profiles"),
            ],
            steps: [
                node(
                    "Orchestrator",
                    "Enrolls and advertises its runtime",
                    "machines",
                ),
                node("Session runtime", "Executes the harness", "runtimes"),
            ],
            points: [
                "Enroll persistent orchestrators directly or start on-demand orchestrators from Kubernetes, Docker, Podman, libvirt, Firecracker, Firemage, SSH, AWS EC2, boat.dev, or external bridge templates.",
                "Provisioning (where the orchestrator runs) is separate from the session runtime it reports after enrollment.",
                "Capability badges show what each orchestrator can enforce; the selected runtime must meet the profile's requirements before a session starts.",
            ],
            note: "Local processes, containers, Kubernetes pods and virtual machines expose different capabilities. Selecting a profile requirement does not add that capability to a runtime.",
            related: ["runtimes", "profiles", "secrets"],
        },
        _ => return None,
    };
    Some(value)
}
