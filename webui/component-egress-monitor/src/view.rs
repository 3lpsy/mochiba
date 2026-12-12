//! Shared live egress traffic workbench for session and global admin views.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{EgressPlacement, EgressRule, EgressTrafficEvent, SessionId};

use crate::row::TrafficRow;
use crate::state::{ProtocolFilter, TrafficFilter, TrafficRing, TrafficSummary, VerdictFilter};
use crate::state_format::{known_slots_for_protocol, verdict_stat_class};
use crate::stream::{MonitorConnection, run_egress_stream};

pub const EGRESS_MONITOR_STYLE: &str = include_str!("style.css");

/// Scope of live egress traffic rendered by `EgressMonitorWorkbench`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EgressMonitorScope {
    Session(SessionId),
    Global,
}

/// Shared live egress monitor workbench for session and global views.
#[component]
pub fn EgressMonitorWorkbench(
    scope: EgressMonitorScope,
    #[props(default)] client: Option<Client>,
    #[props(default = false)] is_admin: bool,
    #[props(default = true)] is_runtime_available: bool,
    #[props(default)] policy_id: Option<String>,
    #[props(default)] available_policies: Vec<(String, String)>,
    #[props(default)] on_promote_rule: Option<EventHandler<EgressRule>>,
    #[props(default)] on_open_policy: Option<EventHandler<String>>,
    #[props(default)] initial_events: Vec<EgressTrafficEvent>,
    #[props(default)] persisted_filter: Option<Signal<TrafficFilter>>,
) -> Element {
    let api = client
        .or_else(try_use_context::<Client>)
        .unwrap_or_default();
    let local_filter = use_signal(TrafficFilter::default);
    let mut filter = persisted_filter.unwrap_or(local_filter);
    let mut search_input = use_signal(|| filter.peek().search.clone());
    let mut session_input = use_signal(|| filter.peek().session_query.clone());
    let mut search_debounce_gen = use_signal(|| 0_u64);
    let mut session_debounce_gen = use_signal(|| 0_u64);

    let mut ring = use_signal(|| {
        let mut initial = TrafficRing::default();
        for event in initial_events {
            initial.push_incoming(event);
        }
        initial
    });
    let mut connection = use_signal(|| MonitorConnection::Connecting);
    let mut feedback = use_signal(|| None::<(bool, String)>);
    let mut active_scope = use_signal(|| scope.clone());
    let mut stream_gen = use_signal(|| 0_u64);
    let mut stream_task = use_signal(|| None::<dioxus::core::Task>);

    if *active_scope.peek() != scope {
        active_scope.set(scope.clone());
        ring.write().reset();
        connection.set(MonitorConnection::Connecting);
        let next_gen = stream_gen.peek().wrapping_add(1);
        stream_gen.set(next_gen);
    }

    let stream_client = api.clone();
    use_effect(move || {
        let current_scope = active_scope();
        let _gen = stream_gen();
        if let Some(prev) = stream_task.write().take() {
            prev.cancel();
        }
        let client_for_task = stream_client.clone();
        let task = spawn(async move {
            run_egress_stream(client_for_task, current_scope, ring, connection).await;
        });
        stream_task.set(Some(task));
    });

    let creds_client = api.clone();
    let credentials_res = use_resource(move || {
        let client = creds_client.clone();
        async move {
            if is_admin {
                client.credentials().await.unwrap_or_default()
            } else {
                Vec::new()
            }
        }
    });
    let credentials = credentials_res.read().clone().unwrap_or_default();

    let is_global = matches!(scope, EgressMonitorScope::Global);
    let snapshot = ring.read();
    let active_filter = filter.read();
    let total_events = snapshot.events.len();
    let has_active_filter = !active_filter.is_empty();
    let filtered: Vec<EgressTrafficEvent> = snapshot
        .events
        .iter()
        .filter(|event| active_filter.is_match(event))
        .cloned()
        .collect();
    let summary = TrafficSummary::from_events(snapshot.events.iter());
    let is_paused = snapshot.is_paused;
    let buffered = snapshot.buffered_count();
    let conn = connection();
    drop(snapshot);
    drop(active_filter);

    let mut trigger_reconnect = move || {
        ring.write().last_event_id = None;
        connection.set(MonitorConnection::Connecting);
        let next_gen = stream_gen.peek().wrapping_add(1);
        stream_gen.set(next_gen);
    };

    rsx! {
        style { {EGRESS_MONITOR_STYLE} }
        section { class: "egress-monitor-workbench", aria_label: if is_global { "Global egress monitor" } else { "Session egress monitor" },
            div { class: "egress-monitor-head",
                div { class: "egress-monitor-status",
                    span { class: "egress-conn-dot {conn.css_class()}" }
                    strong { if is_global { "Global Egress Monitor" } else { "Session Egress Traffic" } }
                    span { class: "muted", "{conn.label()}" }
                }
                div { class: "egress-monitor-controls",
                    if matches!(conn, MonitorConnection::Revoked | MonitorConnection::Reconnecting(_)) {
                        button {
                            r#type: "button",
                            class: "subtle",
                            onclick: move |_| trigger_reconnect(),
                            "Reconnect"
                        }
                    }
                    button {
                        r#type: "button",
                        class: if is_paused { "primary" } else { "subtle" },
                        onclick: move |_| ring.write().set_paused(!is_paused),
                        if is_paused {
                            if buffered > 0 { "{buffered} buffered - Resume" } else { "Resume" }
                        } else {
                            "Pause"
                        }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        onclick: move |_| ring.write().clear(),
                        "Clear"
                    }
                }
            }
            div { class: "egress-filter-bar",
                div { class: "egress-counter-chips", role: "group", aria_label: "Traffic summary and verdict filters",
                    for chip in VerdictFilter::ALL {
                        {
                            let pressed = filter.read().verdicts.contains(&chip);
                            let count = summary.count_for(chip);
                            let stat_cls = verdict_stat_class(chip);
                            rsx! {
                                button {
                                    key: "{chip.label()}",
                                    r#type: "button",
                                    class: "egress-chip egress-counter-chip {stat_cls}",
                                    aria_pressed: pressed,
                                    onclick: move |_| {
                                        let mut guard = filter.write();
                                        if !guard.verdicts.remove(&chip) {
                                            guard.verdicts.insert(chip);
                                        }
                                    },
                                    span { "{chip.label()}" }
                                    strong { "{count}" }
                                }
                            }
                        }
                    }
                }
                div { class: "egress-filter-row",
                    input {
                        aria_label: "Filter by host, path, rule, or slot",
                        placeholder: "Filter host, path, rule, slot, or SSH user...",
                        value: search_input(),
                        oninput: move |ev| {
                            let next = ev.value();
                            search_input.set(next.clone());
                            let seq = search_debounce_gen().wrapping_add(1);
                            search_debounce_gen.set(seq);
                            spawn(async move {
                                gloo_timers::future::TimeoutFuture::new(250).await;
                                if search_debounce_gen() == seq {
                                    filter.write().search = next;
                                }
                            });
                        },
                    }
                    select {
                        aria_label: "Filter protocol",
                        value: filter.read().protocol.id(),
                        onchange: move |ev| {
                            filter.write().protocol = ProtocolFilter::from_id(&ev.value());
                        },
                        for proto in ProtocolFilter::ALL {
                            option { value: proto.id(), selected: filter.read().protocol == proto, "{proto.label()}" }
                        }
                    }
                    if is_global {
                        input {
                            aria_label: "Filter by session ID",
                            placeholder: "Session ID...",
                            value: session_input(),
                            oninput: move |ev| {
                                let next = ev.value();
                                session_input.set(next.clone());
                                let seq = session_debounce_gen().wrapping_add(1);
                                session_debounce_gen.set(seq);
                                spawn(async move {
                                    gloo_timers::future::TimeoutFuture::new(250).await;
                                    if session_debounce_gen() == seq {
                                        filter.write().session_query = next;
                                    }
                                });
                            },
                        }
                        select {
                            aria_label: "Filter placement",
                            value: match filter.read().placement {
                                None => "all",
                                Some(EgressPlacement::Gatehouse) => "gatehouse",
                                Some(EgressPlacement::Orchestrator) => "orchestrator",
                                Some(EgressPlacement::Auto) => "auto",
                            },
                            onchange: move |ev| {
                                filter.write().placement = match ev.value().as_str() {
                                    "gatehouse" => Some(EgressPlacement::Gatehouse),
                                    "orchestrator" => Some(EgressPlacement::Orchestrator),
                                    "auto" => Some(EgressPlacement::Auto),
                                    _ => None,
                                };
                            },
                            option { value: "all", "All placements" }
                            option { value: "gatehouse", "Gatehouse" }
                            option { value: "orchestrator", "Orchestrator" }
                        }
                    }
                    if has_active_filter {
                        button {
                            r#type: "button",
                            class: "subtle",
                            onclick: move |_| {
                                filter.set(TrafficFilter::default());
                                search_input.set(String::new());
                                session_input.set(String::new());
                            },
                            "Reset"
                        }
                    }
                }
            }
            if let Some((is_err, msg)) = feedback() {
                div {
                    class: if is_err { "egress-feedback egress-feedback-error" } else { "egress-feedback" },
                    role: if is_err { "alert" } else { "status" },
                    span { "{msg}" }
                    button {
                        r#type: "button",
                        class: "subtle",
                        aria_label: "Dismiss message",
                        onclick: move |_| feedback.set(None),
                        "x"
                    }
                }
            }
            div { class: "egress-feed",
                if filtered.is_empty() {
                    div { class: "egress-empty",
                        if total_events > 0 && has_active_filter {
                            p { "No egress traffic matching current filters ({total_events} total events)." }
                            button {
                                r#type: "button",
                                class: "subtle",
                                onclick: move |_| {
                                    filter.set(TrafficFilter::default());
                                    search_input.set(String::new());
                                    session_input.set(String::new());
                                },
                                "Reset filters"
                            }
                        } else {
                            match conn {
                                MonitorConnection::Connecting => rsx! { p { "Connecting to live egress stream…" } },
                                MonitorConnection::Reconnecting(n) => rsx! {
                                    p { "Reconnecting to live egress stream (attempt {n})…" }
                                    button { r#type: "button", class: "subtle", onclick: move |_| trigger_reconnect(), "Reconnect now" }
                                },
                                MonitorConnection::Revoked => rsx! {
                                    p { "Live egress stream access was revoked." }
                                    button { r#type: "button", class: "subtle", onclick: move |_| trigger_reconnect(), "Reconnect" }
                                },
                                MonitorConnection::Live => rsx! { p { "No egress traffic observed yet." } },
                            }
                        }
                    }
                } else {
                    for event in filtered {
                        {
                            let known_slots = known_slots_for_protocol(&credentials, event.protocol);
                            rsx! {
                                TrafficRow {
                                    key: "{event.event_id}",
                                    client: api.clone(),
                                    event,
                                    is_global,
                                    is_admin,
                                    is_runtime_available,
                                    policy_id: policy_id.clone(),
                                    available_policies: available_policies.clone(),
                                    known_slots,
                                    on_promote_rule,
                                    on_open_policy,
                                    on_feedback: move |item: (bool, String)| feedback.set(Some(item)),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
