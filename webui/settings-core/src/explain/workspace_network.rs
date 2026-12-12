use super::content::{Concept, node};
pub(super) fn lookup(key: &str) -> Option<Concept> {
    if key == "git-connections" {
        return Some(git_connections());
    }
    Some(match key {
        "workflows" => Concept {
            title: "Workflows",
            summary: "Run a sequence of prompts in order, on demand or on a schedule.",
            inputs: [
                node(
                    "Source thread",
                    "Supplies the profile and permissions",
                    "profiles",
                ),
                node("Steps", "Prompts in execution order", "workflows"),
            ],
            steps: [
                node(
                    "Choose a target",
                    "Use this thread, a fresh session or an on-demand orchestrator template",
                    "machines",
                ),
                node(
                    "Review runs",
                    "Open a run to see its steps and their session",
                    "workflows",
                ),
            ],
            points: [
                "Each step waits for the previous turn to complete.",
                "Pause a workflow to hold future steps.",
                "Archive a workflow to keep its run history.",
            ],
            note: "Access is checked again before each dispatch.",
            related: ["profiles", "machines", "workspaces"],
        },
        "workspaces" => Concept {
            title: "Workspaces",
            summary: "A workspace is a reusable project and its files. A profile controls what an agent may do with those files.",
            inputs: [
                node(
                    "Source",
                    "Empty files, Git, or an existing folder",
                    "workspaces",
                ),
                node("Access", "Owner, users, teams, and profiles", "teams"),
            ],
            steps: [
                node(
                    "Placement",
                    "A physical directory on an orchestrator",
                    "machines",
                ),
                node("Session", "Uses the selected files and profile", "profiles"),
            ],
            points: [
                "Keep persistent workspaces across sessions. Scratch workspaces can be kept later without changing their identity.",
                "An orchestrator folder is borrowed. Gatehouse never owns or deletes it.",
                "HTTPS Git acquisition requires a trusted origin on the selected service. Sharing a definition does not share storage between orchestrators; moving an existing checkout is not connected yet.",
            ],
            note: "Only the owner or an administrator can edit a workspace. Allowed profiles and runtime capabilities still apply when a shared user starts a session.",
            related: ["profiles", "machines", "networking"],
        },
        "networking" => Concept {
            title: "Networking",
            summary: "Network policies enforce ordered L7 egress rules, credentialless API injection, filtered Git SSH proxying, SOCKS5/WebSockets, and live traffic monitoring across Tier 1 orchestrators and Tier 2 Gatehouse-relayed zero-secret workers.",
            inputs: [
                node(
                    "Policy",
                    "Default mode, ordered L7/Git-SSH rules, and presets",
                    "networking",
                ),
                node(
                    "Secrets",
                    "Vault egress:<slot> and git-ssh:<slot> credentials",
                    "secrets",
                ),
            ],
            steps: [
                node(
                    "Profile",
                    "Pins a policy revision, tunnels, and secret slots",
                    "profiles",
                ),
                node(
                    "Monitor",
                    "Inspect live traffic and promote rules in one click",
                    "networking",
                ),
            ],
            points: [
                "Global deny rules always win across all three modes: default deny blocks unmatched traffic, default allow permits unmatched public hosts, and prompt user asks you to allow once, allow for the session, or deny. Private, loopback, link-local, and metadata IPs stay blocked unless explicitly allowed.",
                "Credentialless egress injects Vault secrets (egress:<slot>) at the HTTP/HTTPS boundary with response scrubbing and placeholder leak blocking, while the filtered Git SSH proxy signs allowed host-bound requests (git-ssh:<slot>) without exposing private keys to sandboxes.",
                "Tier 1 host orchestrators enforce policies locally, while Tier 2 JIT workers tunnel egress and service tunnels through Gatehouse so zero secrets ever enter untrusted worker VMs.",
            ],
            note: "Sessions fail closed when required runtime capabilities are unavailable. Use the embedded dry-run simulator on any policy to verify rules and shadowed warnings before attaching a revision to profiles.",
            related: ["profiles", "workspaces", "secrets"],
        },
        "mcp-servers" => mcp_servers(),
        _ => return None,
    })
}

fn mcp_servers() -> Concept {
    Concept {
        title: "MCP Servers",
        summary: "Governed external Model Context Protocol servers give sessions controlled access to external tools without exposing raw credentials or bypassing network lockdown.",
        inputs: [
            node(
                "Catalog entry",
                "Stdio path or HTTPS URL, tool filters, and timeout",
                "mcp-servers",
            ),
            node(
                "Secrets",
                "Vault credential leases scoped to mcp:<id>",
                "secrets",
            ),
        ],
        steps: [
            node(
                "Profile allowlist",
                "Profiles explicitly enable approved servers",
                "profiles",
            ),
            node(
                "Governance proxy",
                "Enforces SSRF, tool deny rules, and audit",
                "networking",
            ),
        ],
        points: [
            "Profiles default to an empty allowlist, preserving strict MCP lockdown unless an administrator approves a server and binds it to the profile.",
            "Stdio servers require clean absolute executable paths without a shell, while Streamable HTTP and SSE servers require public HTTPS endpoints with redirects disabled and DNS-pinned public IP checks.",
            "Vault credentials are delivered via short-lived leases only at session launch, with denied tools taking precedence over allowed tools across every harness.",
        ],
        note: "Editing a server's transport or credential bindings clears its approval until an administrator explicitly approves the updated configuration.",
        related: ["profiles", "secrets", "networking"],
    }
}

fn git_connections() -> Concept {
    Concept {
        title: "Git Connections",
        summary: "Connect GitHub, GitLab, Forgejo, Bitbucket, Azure DevOps, or generic HTTPS Git repositories using Vault credentials for one-click clone, push, and pull requests.",
        inputs: [
            node(
                "Vault credential",
                "Git hosting or Git HTTPS token stored in Secrets",
                "secrets",
            ),
            node(
                "Profile",
                "Limits which workspace profile may use the connection",
                "profiles",
            ),
        ],
        steps: [
            node(
                "Clone",
                "Create a credential-free workspace from an enabled connection",
                "workspaces",
            ),
            node(
                "Push and review",
                "Run repository actions from the session Changes panel",
                "git-connections",
            ),
        ],
        points: [
            "Database-managed connections apply immediately without restarting Gatehouse.",
            "Tokens stay in the Vault; agent sandboxes never receive Git API or push credentials.",
            "Static connections loaded from MOCHIBA_GIT_CONNECTIONS appear as read-only rows.",
        ],
        note: "Non-administrators manage only their own connections. Administrators can configure connections for other enabled users when the user is authorized for the chosen credential.",
        related: ["workspaces", "secrets", "profiles"],
    }
}
