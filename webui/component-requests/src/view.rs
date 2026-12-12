use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, ApprovalDecision, HarnessCommand, ServiceProtocol, SessionId};

use crate::state::{Request, RequestKind, Requests, in_flight_guard};

fn protocol_label(protocol: ServiceProtocol) -> &'static str {
    match protocol {
        ServiceProtocol::Https => "HTTPS",
        ServiceProtocol::Http => "HTTP",
        ServiceProtocol::Tcp => "TCP",
        ServiceProtocol::Ws => "WS",
        ServiceProtocol::Wss => "WSS",
        ServiceProtocol::Socks5 => "SOCKS5",
        ServiceProtocol::GitSsh => "Git SSH",
    }
}

#[component]
pub fn PendingRequests(client: Client, actor: ActorId, session: SessionId) -> Element {
    let state = use_context::<Signal<Requests>>();
    let pending = state
        .read()
        .sessions
        .get(&session)
        .cloned()
        .unwrap_or_default();
    rsx! { if !pending.is_empty() { section { class:"pending-requests", aria_label:"Agent requests",
        div { class:"request-count", "{pending.len()} awaiting response" }
        for request in pending { RequestControl { key:"{request.id}", client:client.clone(), actor, session, request } }
    } } }
}

#[component]
fn RequestControl(client: Client, actor: ActorId, session: SessionId, request: Request) -> Element {
    let mut state = use_context::<Signal<Requests>>();
    let mut value = use_signal(String::new);
    let mut error = use_signal(String::new);
    let key = (session, request.id);
    let response = state.read().responses.get(&key).cloned();
    let is_busy = state.read().is_in_flight(session, request.id);
    let mut send = move |command: HarnessCommand, label: String| {
        let Some(envelope) = state
            .write()
            .try_begin_request(session, request.id, actor, command)
        else {
            return;
        };
        let client = client.clone();
        let guard = in_flight_guard(state, session, request.id);
        spawn(async move {
            let guard = guard;
            match client.command(&envelope).await {
                Ok(_) => {
                    guard.disarm();
                    state
                        .write()
                        .finish_request(session, request.id, Some(label));
                    error.set(String::new());
                }
                Err(failure) => {
                    guard.disarm();
                    state.write().finish_request(session, request.id, None);
                    error.set(failure.to_string());
                }
            }
        });
    };
    let is_network = matches!(request.kind, RequestKind::NetworkAccess { .. });
    rsx! { section { class:"approval",
        match request.kind {
            RequestKind::ToolApproval { summary, details } => rsx! {
                h3 { "Approval needed" }
                p { "{summary}" }
                details { summary { "Operation details" } pre { tabindex:0, "{details}" } }
                if response.is_none() { div { class:"toolbar",
                    for (label, decision) in [("Allow once", ApprovalDecision::AllowOnce), ("Allow this session", ApprovalDecision::AllowSession), ("Deny", ApprovalDecision::Deny)] {
                        button { disabled:is_busy, onclick:{let mut send=send.clone(); move |_| send(HarnessCommand::RespondApproval { request_id: request.id, decision }, label.into())}, "{label}" }
                    }
                } }
            },
            RequestKind::UserInput { prompt } => rsx! {
                h3 { "Agent question" }
                p { "{prompt}" }
                if response.is_none() { form { onsubmit:move |event| { event.prevent_default(); if !value().trim().is_empty() { send(HarnessCommand::RespondUserInput { request_id: request.id, value: value() }, "Reply".into()); } },
                    input {
                        aria_label: "Reply to agent",
                        "data-user-input-reply": "{request.id}",
                        value,
                        oninput: move |event| value.set(event.value()),
                        disabled: is_busy,
                    }
                    button { r#type:"submit", disabled:is_busy || value().trim().is_empty(), "Reply" }
                } }
            },
            RequestKind::NetworkAccess { host, port, protocol, resolved_addresses, policy_id, policy_revision, policy_label, method, path, git_host_alias, .. } => {
                let addresses = resolved_addresses.join(", ");
                let policy_name = policy_label.as_deref().unwrap_or(&policy_id);
                rsx! {
                    h3 { "Network access requested" }
                    dl { class:"network-prompt-details",
                        dt { "Destination" } dd { code { "{host}:{port}" } }
                        dt { "Protocol" } dd { {protocol_label(protocol)} }
                        if let Some(http_method) = method {
                            dt { "Method" } dd { code { "{http_method}" } }
                        }
                        if let Some(http_path) = path {
                            dt { "Path" } dd { code { "{http_path}" } }
                        }
                        if let Some(alias) = git_host_alias {
                            dt { "Git remote" } dd { code { "{alias}" } }
                        }
                        dt { "Resolved IPs" } dd { code { "{addresses}" } }
                        dt { "Policy" } dd { "{policy_name} · rev {policy_revision}" }
                    }
                    if response.is_none() { div { class:"toolbar",
                        for (label, decision) in [("Allow once", ApprovalDecision::AllowOnce), ("Allow for session", ApprovalDecision::AllowSession), ("Deny", ApprovalDecision::Deny)] {
                            button { disabled:is_busy, onclick:{let mut send=send.clone(); move |_| send(HarnessCommand::RespondNetworkPrompt { request_id: request.id, decision }, label.into())}, "{label}" }
                        }
                    } }
                }
            }
        }
        if let Some(response) = response {
            p { role:"status", if is_network { "{response} queued. Resuming network request." } else { "{response} queued. Waiting for the agent." } }
        }
        if !error().is_empty() { p { class:"error", role:"alert", "{error}" } }
    } }
}
