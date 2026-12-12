use crate::navigation::Route;
use dioxus::prelude::*;

#[component]
pub fn Menu(
    page: String,
    is_admin: bool,
    is_open: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    type Item = (&'static str, &'static str, bool);
    let groups: &[(&str, &[Item])] = &[
        (
            "Personal",
            &[
                ("me", "My account", false),
                ("appearance", "Appearance", false),
                ("keybindings", "Keybindings", false),
            ],
        ),
        (
            "Agent setup",
            &[
                ("profiles", "Profiles", false),
                ("agent-tools", "Agent tools", false),
                ("accounts", "Accounts", false),
                ("providers", "Providers", false),
                ("credentials", "AI Credentials", false),
            ],
        ),
        (
            "Workspace",
            &[
                ("workspaces", "Workspaces", false),
                ("git-connections", "Git Connections", false),
                ("workflows", "Workflows", false),
                ("skills", "Skills", false),
                ("assets", "Assets", false),
                ("secrets", "Secrets", false),
            ],
        ),
        (
            "Infrastructure",
            &[
                ("machines", "Orchestrators", true),
                ("runtimes", "Runtimes", false),
                ("networking", "Networking", false),
                ("mcp-servers", "MCP Servers", false),
            ],
        ),
        (
            "Organization",
            &[
                ("users", "Users", true),
                ("teams", "Teams", false),
                ("usage", "Usage", false),
                ("ratecards", "Rate Cards", true),
            ],
        ),
    ];
    rsx! {
        div { class: "settings-sidebar",
            nav {
                id: "settings-navigation", class: if is_open { "settings-tabs is-open" } else { "settings-tabs" },
                aria_label: "Settings pages",
                for &(group, items) in groups {
                    div { class: "settings-nav-group", key: "{group}",
                        h2 { "{group}" }
                        for &(key, label, admin) in items {
                            if is_admin || !admin {
                                a {
                                    href: "/settings/{key}", key: "{key}",
                                    aria_current: if page == key { Some("page") } else { None },
                                    onclick: move |event| {
                                        if event.modifiers().is_empty() {
                                            event.prevent_default();
                                            onnavigate.call(Route::Page(key.into()));
                                        }
                                    },
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
