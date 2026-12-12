use super::content::{Concept, node};

pub(super) fn lookup(key: &str) -> Option<Concept> {
    let value = match key {
        "profiles" => Concept {
            title: "Profiles",
            summary: "A profile defines where agents can run, what they may do, and which skills and secrets are available. Choose an account separately to decide which AI service a session uses.",
            inputs: [
                node("Profile", "Rules, skills and secrets", "profiles"),
                node("Account", "Provider and AI credential", "accounts"),
            ],
            steps: [
                node("Session", "Your workspace and agent", ""),
                node("Orchestrator", "Launches the harness", "machines"),
            ],
            points: [
                "Choose the harnesses and execution targets the profile permits.",
                "Configure permissions, network access, skills and secret bindings.",
                "Choose your default profile on Me. Different users can have different defaults.",
            ],
            note: "Changing session permissions cannot exceed the options allowed by its profile.",
            related: ["accounts", "skills", "secrets"],
        },
        "accounts" => Concept {
            title: "Accounts",
            summary: "An account connects a provider to an AI credential. Sessions select an account so Mochiba knows which service, login or API key to use.",
            inputs: [
                node("Provider", "Service, endpoints and models", "providers"),
                node(
                    "AI credential",
                    "API key or subscription login",
                    "credentials",
                ),
            ],
            steps: [
                node("Account", "Owned and allowed for profiles", "accounts"),
                node("Session", "Uses this AI connection", ""),
            ],
            points: [
                "Create separate accounts for separate subscriptions or API keys.",
                "Choose the profiles allowed to use each account.",
                "Credential ownership and grants also control who can use the account.",
            ],
            note: "One harness can use several accounts. An account's credential type and provider protocol determine which harnesses are compatible.",
            related: ["providers", "credentials", "profiles"],
        },
        "providers" => Concept {
            title: "Providers",
            summary: "A provider describes an AI service or gateway: its connection protocol, endpoint and available models. The secret used to authenticate is stored separately as an AI credential.",
            inputs: [
                node("Connection", "Service default or gateway URL", ""),
                node("Model catalog", "Models offered by the service", ""),
            ],
            steps: [
                node("Provider", "Shared connection settings", "providers"),
                node("Accounts", "Separate keys and subscriptions", "accounts"),
            ],
            points: [
                "Use service defaults for a supported hosted service, or configure a gateway.",
                "A gateway may expose several protocols. The harness must support the selected protocol.",
                "Configure model IDs for custom endpoints so sessions can list the right choices.",
            ],
            note: "Endpoints become locked after credentials or accounts reference the provider. This prevents a URL change from redirecting existing credentials to another service.",
            related: ["accounts", "credentials", "profiles"],
        },
        "credentials" => Concept {
            title: "AI Credentials",
            summary: "An AI credential stores authentication for a provider. It is typed: an API key, a Claude subscription login, a Codex subscription login, or an OpenCode Zen key.",
            inputs: [
                node("Provider", "Intended service and protocol", "providers"),
                node("Authentication", "Secret key or native login", ""),
            ],
            steps: [
                node("AI credential", "Type, owner and use grants", "credentials"),
                node("Account", "Selects it for sessions", "accounts"),
            ],
            points: [
                "Bind the credential to its intended provider.",
                "Keep a credential personal or grant its use to authorized users and teams.",
                "Sessions receive credentials through the orchestrator. Lists do not reveal secret values.",
            ],
            note: "Native login imports are snapshots. Refreshing a session's copy does not currently update the vault or the source login file.",
            related: ["accounts", "providers", "teams"],
        },
        _ => return None,
    };
    Some(value)
}
