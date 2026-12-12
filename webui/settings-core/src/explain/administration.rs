use super::content::{Concept, node};

pub(super) fn lookup(key: &str) -> Option<Concept> {
    let value = match key {
        "me" => Concept {
            title: "Me",
            summary: "Me contains your Gatehouse identity and personal preferences. It is separate from the AI accounts agents use.",
            inputs: [
                node("Your identity", "Gatehouse username and role", "users"),
                node("Your preferences", "Default session profile", "profiles"),
            ],
            steps: [
                node("Me", "Personal account settings", "me"),
                node("Security", "Password and API tokens", ""),
            ],
            points: [
                "Use Info to review your identity and choose your default profile.",
                "Use Security to change your password and manage API tokens.",
                "An AI subscription or provider key belongs in AI Credentials and Accounts.",
            ],
            note: "A personal default chooses the starting profile; it does not grant access to an otherwise unavailable profile.",
            related: ["profiles", "accounts", "credentials"],
        },
        "users" => Concept {
            title: "Users",
            summary: "Users are people who sign in to Gatehouse. Administrators manage their access; users can belong to teams and own credentials.",
            inputs: [
                node("User", "Gatehouse login", "users"),
                node("Role", "Member or administrator", ""),
            ],
            steps: [
                node("Teams and grants", "Authorized shared access", "teams"),
                node("Sessions", "Work owned by the user", ""),
            ],
            points: [
                "Create a user and choose whether they can administer the server.",
                "Add users to teams when they need shared credential access.",
                "Disable an account to prevent further authorized use.",
            ],
            note: "Team membership alone does not make someone an administrator.",
            related: ["teams", "me", "credentials"],
        },
        "teams" => Concept {
            title: "Teams",
            summary: "Teams group Gatehouse users so credentials can be shared through explicit use grants.",
            inputs: [
                node("Members", "Gatehouse users", "users"),
                node(
                    "Credential grant",
                    "Permission to use a secret",
                    "credentials",
                ),
            ],
            steps: [
                node("Team", "Named group of users", "teams"),
                node(
                    "Authorized use",
                    "Still checks profile and type",
                    "profiles",
                ),
            ],
            points: [
                "Add the users who should share access.",
                "Grant the team permission to use a credential from its detail page.",
                "Remove members or deactivate a team when shared access is no longer appropriate.",
            ],
            note: "Joining a team does not expose credential values or bypass profile and harness restrictions.",
            related: ["users", "credentials", "secrets"],
        },
        "usage" => usage_concept(),
        "ratecards" => Concept {
            title: "Rate Cards",
            summary: "Rate cards turn reported token counts into cost estimates. They can also assign an internal compute value to tokens from a self-hosted service.",
            inputs: [
                node("Usage", "Reported token counters", ""),
                node("Rate card", "Prices for those counters", "ratecards"),
            ],
            steps: [
                node("Estimate", "An explicit valuation", ""),
                node("Session usage", "Counts and estimated cost", ""),
            ],
            points: [
                "Choose the rates and currency for the models you want to value.",
                "Keep provider-reported costs separate from internal estimates.",
                "Use versioned rates so the basis of an estimate remains clear.",
            ],
            note: "Missing counters are unknown, not zero. An estimate does not establish a provider bill or a subscription charge.",
            related: ["providers", "accounts", "profiles"],
        },
        _ => return None,
    };
    Some(value)
}

fn usage_concept() -> Concept {
    Concept {
        title: "Usage Report",
        summary: "Cross-session token counts, coverage state, and internal API rate-card estimates.",
        inputs: [
            node("Session events", "Observed token counters", ""),
            node("Rate card", "Optional API estimate rules", "ratecards"),
        ],
        steps: [
            node("Coverage", "Observed, partial, or unavailable", ""),
            node("Report", "Breakdowns by model, account, and user", "usage"),
        ],
        points: [
            "Members see only their own sessions; administrators can aggregate across users.",
            "Subscription sessions are reported separately from API rate-card estimates.",
            "Retired provider accounts retain historical attribution.",
        ],
        note: "Missing usage observations remain unknown rather than zero. Internal estimates do not replace provider bills.",
        related: ["ratecards", "accounts", "providers"],
    }
}
