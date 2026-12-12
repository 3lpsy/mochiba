//! Networking settings catalog: Network Policies, Service Tunnels, and Global Live Egress Monitor.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use mochiba_webui_component_egress_monitor::{
    EgressMonitorScope, EgressMonitorWorkbench, TrafficFilter,
};
use mochiba_webui_settings_core::navigation::Route;

use super::detail::PolicyDetail;
use super::model::{mode_label, protocol_name};
use super::policy_form::PolicyForm;
use super::tunnel_form::TunnelForm;

#[component]
pub fn Networking(
    client: Client,
    is_admin: bool,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.network_policies().await?,
                api.tunnels().await?,
            ))
        }
    });
    let global_monitor_filter = use_signal(TrafficFilter::default);

    let selected =
        mochiba_webui_settings_core::record_page::selected_id(&route).unwrap_or_default();
    let is_monitor = selected == "monitor" && is_admin;
    let is_tunnels =
        selected == "tunnels" || selected.starts_with("tunnel-") || selected == "new-tunnel";
    let list_route = if is_tunnels {
        Route::Record {
            page: "networking".into(),
            id: "tunnels".into(),
        }
    } else if is_monitor {
        Route::Record {
            page: "networking".into(),
            id: "monitor".into(),
        }
    } else {
        Route::Page("networking".into())
    };

    if selected.starts_with("new-") {
        if !is_admin {
            return rsx! { p { role: "alert", "Administrator access is required." } };
        }
        return if is_tunnels {
            rsx! {
                TunnelForm {
                    client,
                    existing: None,
                    ondone: move |id| {
                        rows.restart();
                        onnavigate.call(Route::Record { page: "networking".into(), id: format!("tunnel-{id}") });
                    },
                    oncancel: move |()| onnavigate.call(list_route.clone()),
                }
            }
        } else {
            rsx! {
                PolicyForm {
                    client,
                    existing: None,
                    ondone: move |id| {
                        rows.restart();
                        onnavigate.call(Route::Record { page: "networking".into(), id: format!("policy-{id}") });
                    },
                    oncancel: move |()| onnavigate.call(list_route.clone()),
                }
            }
        };
    }

    if let Some((kind, id)) = selected.split_once('-') {
        if !matches!(kind, "policy" | "tunnel") {
            return rsx! { p { role: "alert", "Networking item unavailable." } };
        }
        return match &*rows.read_unchecked() {
            None => rsx! { p { role: "status", "Loading network configuration…" } },
            Some(Err(failure)) => rsx! {
                p { role: "alert", "{failure}" }
                button { onclick: move |_| rows.restart(), "Retry" }
            },
            Some(Ok((policies, tunnel_rows))) => {
                if kind == "policy" {
                    match policies.iter().find(|row| row.value.id == id) {
                        Some(row)
                            if mochiba_webui_settings_core::record_page::is_editing(&route)
                                && is_admin =>
                        {
                            rsx! {
                                PolicyForm {
                                    key: "{selected}-{row.revision}",
                                    client,
                                    existing: Some(row.clone()),
                                    ondone: move |id| {
                                        rows.restart();
                                        onnavigate.call(Route::Record { page: "networking".into(), id: format!("policy-{id}") });
                                    },
                                    oncancel: move |()| onnavigate.call(list_route.clone()),
                                }
                            }
                        }
                        Some(row) => rsx! {
                            PolicyDetail {
                                client: client.clone(),
                                row: row.clone(),
                                selected_id: selected.to_owned(),
                                is_admin,
                                onnavigate,
                            }
                        },
                        None => rsx! { p { role: "alert", "Policy unavailable." } },
                    }
                } else {
                    match tunnel_rows.iter().find(|row| row.value.id == id) {
                        Some(row)
                            if mochiba_webui_settings_core::record_page::is_editing(&route)
                                && is_admin =>
                        {
                            rsx! {
                                TunnelForm {
                                    key: "{selected}-{row.revision}",
                                    client,
                                    existing: Some(row.clone()),
                                    ondone: move |id| {
                                        rows.restart();
                                        onnavigate.call(Route::Record { page: "networking".into(), id: format!("tunnel-{id}") });
                                    },
                                    oncancel: move |()| onnavigate.call(list_route.clone()),
                                }
                            }
                        }
                        Some(row) => rsx! {
                            mochiba_webui_settings_core::record_page::DetailPage {
                                title: row.value.label.clone(),
                                page: "networking",
                                id: selected.to_owned(),
                                can_edit: is_admin,
                                onnavigate,
                                fields: vec![
                                    ("Destination".into(), format!("{}:{}", row.value.host, row.value.port)),
                                    ("Protocol".into(), protocol_name(row.value.protocol).into()),
                                    ("Route".into(), if row.value.route == gatehouse_wire::TunnelRoute::Gatehouse { "Gatehouse relay" } else { "Orchestrator" }.into()),
                                    ("Policy".into(), policies.iter().find(|p| p.value.id == row.value.policy_id).map_or_else(|| "Unavailable policy".into(), |p| format!("{} · revision {}", p.value.label, row.value.policy_revision))),
                                    ("Status".into(), if row.value.enabled { "Enabled" } else { "Disabled" }.into()),
                                ],
                                p { class: "settings-notice", "Enforced through orchestrators advertising service tunnel support or relayed via Gatehouse." }
                            }
                        },
                        None => rsx! { p { role: "alert", "Tunnel unavailable." } },
                    }
                }
            }
        };
    }

    let mut tabs = vec![
        ("policies".into(), "Network policies".into()),
        ("tunnels".into(), "Service tunnels".into()),
    ];
    if is_admin {
        tabs.push(("monitor".into(), "Monitor".into()));
    }
    let active_tab = if is_monitor {
        "monitor"
    } else if is_tunnels {
        "tunnels"
    } else {
        "policies"
    };

    rsx! {
        div { class: "settings-heading",
            h2 { "Networking" }
            if is_admin && !is_monitor {
                button {
                    class: "primary",
                    onclick: move |_| onnavigate.call(Route::Record {
                        page: "networking".into(),
                        id: if is_tunnels { "new-tunnel" } else { "new-policy" }.into(),
                    }),
                    if is_tunnels { "New tunnel" } else { "New policy" }
                }
            }
        }
        mochiba_webui_component_ui::FormTabs {
            id: "networking-list",
            label: "Networking",
            tabs,
            selected: active_tab,
            onchange: move |tab: String| {
                onnavigate.call(match tab.as_str() {
                    "tunnels" => Route::Record { page: "networking".into(), id: "tunnels".into() },
                    "monitor" => Route::Record { page: "networking".into(), id: "monitor".into() },
                    _ => Route::Page("networking".into()),
                });
            },
        }
        if is_monitor {
            {
                let available_policies: Vec<(String, String)> = rows
                    .read_unchecked()
                    .as_ref()
                    .and_then(|res| res.as_ref().ok())
                    .map(|(policies, _)| {
                        policies
                            .iter()
                            .map(|row| (row.value.id.clone(), row.value.label.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                rsx! {
                    EgressMonitorWorkbench {
                        scope: EgressMonitorScope::Global,
                        client: Some(client.clone()),
                        is_admin,
                        is_runtime_available: true,
                        available_policies,
                        on_open_policy: move |pid: String| {
                            onnavigate.call(Route::Record {
                                page: "networking".into(),
                                id: format!("policy-{pid}"),
                            });
                        },
                        persisted_filter: Some(global_monitor_filter),
                    }
                }
            }
        } else {
            p { "Attach named egress policies and service destinations from a profile's Network Access tab." }
            match &*rows.read_unchecked() {
                None => rsx! { p { role: "status", "Loading networking…" } },
                Some(Err(failure)) => rsx! {
                    p { role: "alert", "{failure}" }
                    button { onclick: move |_| rows.restart(), "Retry" }
                },
                Some(Ok((policies, tunnel_rows))) => rsx! {
                    ul { class: "settings-list",
                        if is_tunnels {
                            for row in tunnel_rows {
                                mochiba_webui_settings_core::record_page::RecordLink {
                                    title: row.value.label.clone(),
                                    subtitle: format!("{}:{} · {}", row.value.host, row.value.port, if row.value.enabled { "Enabled" } else { "Disabled" }),
                                    route: Route::Record { page: "networking".into(), id: format!("tunnel-{}", row.value.id) },
                                    onnavigate,
                                }
                            }
                            if tunnel_rows.is_empty() { p { "No service tunnels configured." } }
                        } else {
                            for row in policies {
                                mochiba_webui_settings_core::record_page::RecordLink {
                                    title: row.value.label.clone(),
                                    subtitle: format!(
                                        "{} · {} rules · {} legacy allow · {} legacy deny · rev {}",
                                        mode_label(row.value.mode),
                                        row.value.rules.len(),
                                        row.value.allow.len(),
                                        row.value.deny.len(),
                                        row.revision
                                    ),
                                    route: Route::Record { page: "networking".into(), id: format!("policy-{}", row.value.id) },
                                    onnavigate,
                                }
                            }
                            if policies.is_empty() { p { "No network policies configured." } }
                        }
                    }
                },
            }
        }
    }
}
