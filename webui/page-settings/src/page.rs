use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use mochiba_webui_settings_core::{
    FORMS_STYLE, ManagementDrafts, NAVIGATION_STYLE, STYLE, explain, menu, navigation, shared,
};
use mochiba_webui_view_settings_account::{
    KeybindingsSettings, Me, RateCards, Teams, UsageReportView, Users,
};
use mochiba_webui_view_settings_agents::{
    Accounts, AgentToolsGovernance, Assets, Credentials, Profiles, Providers, Skills,
};
use mochiba_webui_view_settings_infra::{
    GIT_CONNECTIONS_STYLE, GitConnections, MCP_SERVERS_STYLE, Machines, McpServers,
    NETWORKING_STYLE, Networking, Runtimes, WORKSPACES_STYLE, Workspaces,
};

#[component]
pub fn Settings(client: Client, principal: Principal, mut menu_open: Signal<bool>) -> Element {
    let mut route = use_signal(navigation::current);
    let mut navigation_error = use_signal(String::new);
    let mut drafts = use_context::<Signal<ManagementDrafts>>();
    let _history = use_hook(move || {
        std::rc::Rc::new(navigation::Listener::new(move || {
            let next = navigation::current();
            if !matches!(
                &next,
                navigation::Route::Record { page, id }
                    if id == "new" && matches!(page.as_str(), "providers" | "credentials")
            ) {
                drafts.write().connection_return = None;
            }
            menu_open.set(false);
            route.set(next);
        }))
    });
    let go = use_callback(move |next: navigation::Route| {
        if menu_open() {
            menu_open.set(false);
            document::eval("document.getElementById('settings-menu-toggle')?.focus()");
        }
        drafts.write().connection_return = None;
        if let Err(error) = navigation::navigate(&next) {
            navigation_error.set(error);
        }
    });
    let page = route().page();
    rsx! {
        style { {STYLE} {FORMS_STYLE} {NAVIGATION_STYLE} {WORKSPACES_STYLE} {NETWORKING_STYLE} {MCP_SERVERS_STYLE} {GIT_CONNECTIONS_STYLE} }
        section {
            class: "settings",
            aria_label: "Settings",
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && menu_open() {
                    menu_open.set(false);
                    document::eval("document.getElementById('settings-menu-toggle')?.focus()");
                }
            },
            div { class: "settings-layout",
                menu::Menu { page: page.clone(), is_admin: principal.is_admin, is_open: menu_open(), onnavigate: go }
                div { class: "settings-content",
                    shared::Notice { message: navigation_error() }
                    if let navigation::Route::Explain(concept) = route() {
                        explain::Explain {
                            concept,
                            onback: move |page| go.call(navigation::Route::Page(page)),
                        }
                    } else {
                        if !matches!(page.as_str(), "appearance" | "keybindings") {
                            div { class: "settings-concept-info", explain::InfoLink { concept: page.clone() } }
                        }
                        match page.as_str() {
                            "usage" => rsx! { UsageReportView { client, is_admin: principal.is_admin } },
                            "ratecards" => rsx! { RateCards { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "appearance" => rsx! { mochiba_webui_appearance::AppearanceSettings {} },
                            "keybindings" => rsx! { KeybindingsSettings { actor: principal.actor_id } },
                            "me" => rsx! {
                                Me {
                                    client,
                                    principal,
                                    tab: match route() {
                                        navigation::Route::Record { id, .. } if id == "security" => "security".to_owned(),
                                        _ => "info".to_owned(),
                                    },
                                    ontab: move |id| go.call(navigation::Route::Record { page: "me".to_owned(), id }),
                                }
                            },
                            "skills" => rsx! { Skills { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "secrets" => rsx! { Credentials { key: "{page}", client, principal, general_secrets: true, route: route(), onnavigate: go } },
                            "providers" => rsx! { Providers { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "accounts" => rsx! { Accounts { client, principal, route: route(), onnavigate: go } },
                            "runtimes" => rsx! { Runtimes { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "networking" => rsx! { Networking { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "mcp-servers" => rsx! { McpServers { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "workspaces" => rsx! { Workspaces { client, principal, route: route(), onnavigate: go } },
                            "git-connections" => rsx! { GitConnections { client, principal, route: route(), onnavigate: go } },
                            "workflows" => rsx! { mochiba_webui_workflows::Workflows { client } },
                            "profiles" => rsx! { Profiles { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "agent-tools" => rsx! { AgentToolsGovernance { client, is_admin: principal.is_admin, onnavigate: go } },
                            "assets" => rsx! { Assets { client, is_admin: principal.is_admin, route: route(), onnavigate: go } },
                            "machines" if principal.is_admin => rsx! { Machines { client, route: route(), onnavigate: go } },
                            "teams" => rsx! { Teams { client, principal, route: route(), onnavigate: go } },
                            "users" if principal.is_admin => rsx! { Users { client, principal, route: route(), onnavigate: go } },
                            "users" | "machines" => rsx! { shared::Notice { message: "Administrator access is required.".to_owned() } },
                            _ => rsx! { Credentials { key: "{page}", client, principal, route: route(), onnavigate: go } },
                        }
                    }
                }
            }
        }
    }
}
