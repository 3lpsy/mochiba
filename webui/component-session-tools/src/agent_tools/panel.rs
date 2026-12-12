use dioxus::prelude::*;
use gatehouse_webui_api::{
    AgentSpawnedChildView, AgentToolAuditPage, ApiError, Client, CrossSessionAccessGrant,
    SessionAgentToolsView,
};
use gatehouse_wire::SessionId;
use mochiba_webui_provider_workbench::PollGate;

use super::audit::AuditSection;
use super::children::ChildrenSection;
use super::format::STYLE;
use super::grants::GrantsSection;
use super::permissions::PermissionsSection;

#[derive(Clone, PartialEq)]
struct Snapshot {
    view: SessionAgentToolsView,
    grants: Vec<CrossSessionAccessGrant>,
    children: Vec<AgentSpawnedChildView>,
    audit: AgentToolAuditPage,
}

async fn load_snapshot(
    client: &Client,
    session: SessionId,
    audit_cursor: Option<&str>,
) -> Result<Snapshot, ApiError> {
    let view = client.session_agent_tools(session).await?;
    let grants = client.session_cross_session_grants(session).await?;
    let children = client.session_agent_tool_children(session).await?;
    let audit = client
        .session_agent_tool_audit(session, audit_cursor)
        .await?;
    Ok(Snapshot {
        view,
        grants,
        children,
        audit,
    })
}

/// Session workbench right-panel tab for live MCP agent-tool permissions, grants, children, and audit.
#[component]
pub fn AgentToolsPanel(client: Client, session: SessionId, is_runtime_available: bool) -> Element {
    let gate = try_use_context::<PollGate>();
    let mut audit_cursor = use_signal(|| Option::<String>::None);
    let mut refresh_nonce = use_signal(|| 0u64);
    let mut snapshot = use_signal(|| Option::<Result<Snapshot, ApiError>>::None);

    let poll_client = client.clone();
    use_future(move || {
        let api = poll_client.clone();
        async move {
            let mut last_nonce = *refresh_nonce.peek();
            let mut last_cursor = audit_cursor.peek().clone();
            loop {
                if let Some(gate) = gate {
                    gate.wait(Some(session)).await;
                }
                let cursor_now = audit_cursor.peek().clone();
                match load_snapshot(&api, session, cursor_now.as_deref()).await {
                    Ok(data) => snapshot.set(Some(Ok(data))),
                    Err(err) => {
                        if let Some(gate) = gate {
                            gate.failed(Some(session), err);
                        }
                        snapshot.set(Some(Err(err)));
                    }
                }
                let is_active = is_runtime_available
                    && snapshot
                        .peek()
                        .as_ref()
                        .and_then(|res| res.as_ref().ok())
                        .is_some_and(|s| s.view.effective_policy.enabled);
                let interval_ms = if is_active { 3_000 } else { 15_000 };
                let mut elapsed = 0u32;
                while elapsed < interval_ms {
                    gloo_timers::future::TimeoutFuture::new(250).await;
                    elapsed = elapsed.saturating_add(250);
                    let nonce_now = *refresh_nonce.peek();
                    let cur_now = audit_cursor.peek().clone();
                    if nonce_now != last_nonce || cur_now != last_cursor {
                        last_nonce = nonce_now;
                        last_cursor = cur_now;
                        break;
                    }
                }
            }
        }
    });

    let trigger_refresh = use_callback(move |()| {
        let next = refresh_nonce().wrapping_add(1);
        refresh_nonce.set(next);
    });

    rsx! {
        style { {STYLE} }
        div { class: "agent-tools-panel",
            div { class: "at-header",
                h2 { "Agent tools" }
                button {
                    r#type: "button",
                    onclick: move |_| trigger_refresh.call(()),
                    "Refresh"
                }
            }

            match snapshot() {
                None => rsx! { p { class: "at-muted", role: "status", "Loading agent tools..." } },
                Some(Err(err)) => rsx! {
                    p { class: "at-error", role: "alert", "Could not load agent tools: {err}" }
                    button { r#type: "button", onclick: move |_| trigger_refresh.call(()), "Retry" }
                },
                Some(Ok(data)) => rsx! {
                    PermissionsSection {
                        client: client.clone(),
                        session,
                        view: data.view.clone(),
                        is_runtime_available,
                        onupdated: trigger_refresh,
                    }
                    GrantsSection {
                        client: client.clone(),
                        session,
                        grants: data.grants,
                        allow_explicit_grants: data.view.effective_policy.enabled
                            && data.view.effective_policy.allow_explicit_grants,
                        is_runtime_available,
                        onupdated: trigger_refresh,
                    }
                    ChildrenSection {
                        client: client.clone(),
                        items: data.children,
                        onupdated: trigger_refresh,
                    }
                    AuditSection {
                        page: data.audit,
                        has_cursor: audit_cursor().is_some(),
                        onnext: move |next| audit_cursor.set(next),
                    }
                },
            }
        }
    }
}
