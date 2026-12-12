use crate::turn_view;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, HarnessEvent, NetworkPromptOutcome, ServiceProtocol, SessionId, TurnId,
};

#[component]
pub(crate) fn ProposedPlan(text: String) -> Element {
    rsx! { article {class:"agent-message proposed-plan",aria_label:"Proposed plan", h3 {class:"message-author","Proposed plan"} mochiba_webui_component_ui::Markdown {text} } }
}

#[component]
pub(crate) fn Event(
    event: HarnessEvent,
    client: Client,
    actor: ActorId,
    session: SessionId,
) -> Element {
    match event {
        HarnessEvent::PlanProposed { text, .. } => rsx! {ProposedPlan{text}},
        HarnessEvent::Ready { .. } | HarnessEvent::Status { .. } => rsx! {},
        HarnessEvent::ToolStarted { name, summary, .. } => {
            rsx! { details { class: "tool", summary { "↳ {name}" } p { "{summary.as_deref().unwrap_or_default()}" } } }
        }
        HarnessEvent::ToolCompleted {
            tool_id,
            is_success,
            output,
            ..
        } => {
            rsx! { details { class: "tool", summary { if is_success { "✓ {tool_id}" } else { "✕ {tool_id}" } } pre { "{output.as_deref().unwrap_or_default()}" } } }
        }
        HarnessEvent::ApprovalRequested { summary, .. } => {
            rsx! { details { class:"request-history",summary{"Approval requested"}p{"{summary}"} } }
        }
        HarnessEvent::UserInputRequested { prompt, .. } => {
            rsx! { details { class:"request-history",summary{"Agent question"}p{"{prompt}"} } }
        }
        HarnessEvent::NetworkPromptRequested {
            host,
            port,
            protocol,
            resolved_addresses,
            policy_id,
            policy_revision,
            policy_label,
            method,
            path,
            git_host_alias,
            ..
        } => {
            let addresses = resolved_addresses.join(", ");
            let policy = policy_label.as_deref().unwrap_or(&policy_id);
            let proto = network_protocol_label(protocol);
            let target = match (method.as_deref(), path.as_deref()) {
                (Some(m), Some(p)) => format!("{m} {host}:{port}{p}"),
                (Some(m), None) => format!("{m} {host}:{port}"),
                (None, Some(p)) => format!("{host}:{port}{p}"),
                (None, None) => format!("{host}:{port}"),
            };
            let alias = git_host_alias
                .as_deref()
                .filter(|a| !a.is_empty())
                .map(|a| format!(" · alias {a}"))
                .unwrap_or_default();
            rsx! { details { class:"request-history",
                summary { "Network access requested · {target}" }
                p { "{proto}{alias} · {addresses} · {policy} (rev {policy_revision})" }
            } }
        }
        HarnessEvent::NetworkPromptResolved {
            host,
            port,
            protocol,
            decision,
            ..
        } => {
            let proto = network_protocol_label(protocol);
            let outcome = network_outcome_label(decision);
            rsx! { p { class:"request-history", "Network access · {host}:{port} ({proto}) · {outcome}" } }
        }
        HarnessEvent::Error { code, .. } if code == "controls_rejected" => rsx! {},
        HarnessEvent::Error { message, .. } => {
            rsx! { p { class: "error", role: "alert", "{message}" } }
        }
        HarnessEvent::TurnCompleted {
            is_success,
            summary,
            ..
        } => {
            rsx! { details { class: "turn-summary", open:true, summary { if is_success { "Turn complete" } else { "Turn failed" } } if let Some(text)=summary.filter(|s|!s.is_empty()){pre{class:"prose","{text}"}} } }
        }
        _ => rsx! {},
    }
}

#[component]
pub(crate) fn UserMessage(
    message: gatehouse_webui_api::UserMessage,
    session: SessionId,
    is_delivered: bool,
) -> Element {
    let mut preview = use_signal(|| None::<String>);
    let attachment_ids: std::collections::BTreeSet<gatehouse_wire::RequestId> = message
        .attachments
        .iter()
        .map(|item| item.attachment_id)
        .collect();
    let legacy_images: Vec<_> = message
        .images
        .into_iter()
        .filter(|image| !attachment_ids.contains(&image.image_id))
        .collect();
    rsx! { article { class: "user-message", aria_label:"Your message",
        div { class: "message-author", "You" span {class:"message-time",{turn_view::message_time(message.submitted_at_unix_ms)}} if !is_delivered { " · {message.delivery_status}" } }
        pre { class: "prose", "{message.text}" }
        if message.delivery_status == "rejected" {
            p { class:"error", role:"alert", {message.rejection_reason.as_deref().unwrap_or("The harness rejected this message. Check the session error or orchestrator logs before retrying.")} }
        }
        if !legacy_images.is_empty() {
            div { class: "transcript-images", for image in legacy_images {
                button { onclick: move |_| preview.set(Some(format!("/api/v1/sessions/{session}/images/{}", image.image_id))),
                    img { src: "/api/v1/sessions/{session}/images/{image.image_id}", alt: "Attached image", loading: "lazy" }
                }
            } }
        }
        crate::attachments::MessageAttachments { session, attachments: message.attachments }
        if let Some(url) = preview() { div { class: "image-dialog", role: "dialog", aria_modal: "true", aria_label: "Attached image preview",
            button { autofocus: true, onclick: move |_| preview.set(None), "Close preview" } img { src: url, alt: "Attached image" }
        } }
    } }
}

pub(crate) fn event_turn(event: &HarnessEvent) -> Option<TurnId> {
    match event {
        HarnessEvent::PlanProposed { turn_id, .. }
        | HarnessEvent::TextDelta { turn_id, .. }
        | HarnessEvent::ReasoningDelta { turn_id, .. }
        | HarnessEvent::ToolStarted { turn_id, .. }
        | HarnessEvent::ToolCompleted { turn_id, .. }
        | HarnessEvent::UsageObserved { turn_id, .. }
        | HarnessEvent::Usage { turn_id, .. }
        | HarnessEvent::TurnCompleted { turn_id, .. } => Some(*turn_id),
        HarnessEvent::ApprovalRequested { turn_id, .. }
        | HarnessEvent::UserInputRequested { turn_id, .. }
        | HarnessEvent::NetworkPromptRequested { turn_id, .. }
        | HarnessEvent::NetworkPromptResolved { turn_id, .. } => *turn_id,
        _ => None,
    }
}

fn network_protocol_label(protocol: ServiceProtocol) -> &'static str {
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

fn network_outcome_label(decision: NetworkPromptOutcome) -> &'static str {
    match decision {
        NetworkPromptOutcome::AllowOnce => "Allowed once",
        NetworkPromptOutcome::AllowSession => "Allowed for session",
        NetworkPromptOutcome::Deny => "Denied",
        NetworkPromptOutcome::TimedOut => "Timed out (denied)",
    }
}
