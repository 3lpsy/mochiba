use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, CredentialAuditAction, CredentialAuditRecord, CredentialAuditTargetKind,
};
use mochiba_webui_settings_core::shared::Notice;

const PAGE_SIZE: u64 = 20;

#[component]
pub(crate) fn CredentialAuditSection(client: Client) -> Element {
    let mut filter = use_signal(|| None::<CredentialAuditTargetKind>);
    let mut cursor = use_signal(|| None::<String>);
    let mut items = use_signal(Vec::<CredentialAuditRecord>::new);
    let mut next = use_signal(|| None::<String>);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut refresh = use_signal(|| 0u64);

    let api = client.clone();
    use_effect(move || {
        let selected = filter();
        let before = cursor();
        let _nonce = refresh();
        let api = api.clone();
        loading.set(true);
        error.set(String::new());
        spawn(async move {
            match api
                .credential_audit(before.as_deref(), Some(PAGE_SIZE), selected)
                .await
            {
                Ok(page) => {
                    if before.is_some() {
                        items.write().extend(page.items);
                    } else {
                        items.set(page.items);
                    }
                    next.set(page.next);
                }
                Err(err) => error.set(err.to_string()),
            }
            loading.set(false);
        });
    });

    rsx! {
        section { class: "settings-section", aria_label: "Credential audit log",
            div { class: "settings-heading",
                h3 { "Credential audit log" }
                div { class: "settings-actions",
                    select {
                        aria_label: "Filter audit events",
                        value: kind_value(filter()),
                        onchange: move |event| {
                            cursor.set(None);
                            filter.set(parse_kind(&event.value()));
                        },
                        option { value: "", "All events" }
                        option { value: "team", "Teams" }
                        option { value: "credential", "Credentials" }
                        option { value: "grant", "Grants" }
                        option { value: "lease", "Leases" }
                        option { value: "session", "Sessions" }
                        option { value: "mcp_server", "MCP servers" }
                    }
                    button {
                        r#type: "button",
                        disabled: loading(),
                        onclick: move |_| {
                            cursor.set(None);
                            refresh.set(refresh() + 1);
                        },
                        "Refresh"
                    }
                }
            }
            p { "Metadata-only record of team, grant, lease, and revocation events. Secret values are never stored." }
            Notice { message: error() }
            if items.read().is_empty() && !loading() && error.read().is_empty() {
                p { class: "settings-empty", "No audit events recorded." }
            }
            ul { class: "settings-list",
                for row in items.read().iter() {
                    li { class: "settings-row", key: "{row.id}",
                        div {
                            strong { "{action_label(row.action)}" }
                            small { "{row.target_id} · actor {row.actor_user_id} · ts {row.recorded_at}" }
                            if let Some(grant_id) = &row.grant_id {
                                small { "grant {grant_id}" }
                            }
                            if let Some(session_id) = row.session_id {
                                small { "session {session_id}" }
                            }
                            if !row.detail.is_empty() {
                                small { "{row.detail}" }
                            }
                        }
                    }
                }
            }
            if let Some(cursor_id) = next() {
                div { class: "settings-actions",
                    button {
                        r#type: "button",
                        disabled: loading(),
                        onclick: move |_| cursor.set(Some(cursor_id.clone())),
                        if loading() { "Loading..." } else { "Load older events" }
                    }
                }
            }
        }
    }
}

fn kind_value(kind: Option<CredentialAuditTargetKind>) -> &'static str {
    match kind {
        None => "",
        Some(CredentialAuditTargetKind::Team) => "team",
        Some(CredentialAuditTargetKind::Credential) => "credential",
        Some(CredentialAuditTargetKind::Grant) => "grant",
        Some(CredentialAuditTargetKind::Lease) => "lease",
        Some(CredentialAuditTargetKind::Session) => "session",
        Some(CredentialAuditTargetKind::User) => "user",
        Some(CredentialAuditTargetKind::McpServer) => "mcp_server",
    }
}

fn parse_kind(value: &str) -> Option<CredentialAuditTargetKind> {
    match value {
        "team" => Some(CredentialAuditTargetKind::Team),
        "credential" => Some(CredentialAuditTargetKind::Credential),
        "grant" => Some(CredentialAuditTargetKind::Grant),
        "lease" => Some(CredentialAuditTargetKind::Lease),
        "session" => Some(CredentialAuditTargetKind::Session),
        "user" => Some(CredentialAuditTargetKind::User),
        "mcp_server" => Some(CredentialAuditTargetKind::McpServer),
        _ => None,
    }
}

fn action_label(action: CredentialAuditAction) -> &'static str {
    match action {
        CredentialAuditAction::TeamCreated => "Team created",
        CredentialAuditAction::TeamUpdated => "Team updated",
        CredentialAuditAction::TeamMembersChanged => "Team members changed",
        CredentialAuditAction::TeamDeleted => "Team deleted",
        CredentialAuditAction::CredentialCreated => "Credential created",
        CredentialAuditAction::CredentialRotated => "Credential rotated",
        CredentialAuditAction::CredentialUpdated => "Credential updated",
        CredentialAuditAction::CredentialActivated => "Credential activated",
        CredentialAuditAction::CredentialDeactivated => "Credential deactivated",
        CredentialAuditAction::CredentialDeleted => "Credential deleted",
        CredentialAuditAction::GrantCreated => "Grant created",
        CredentialAuditAction::GrantUpdated => "Grant updated",
        CredentialAuditAction::GrantDeactivated => "Grant deactivated",
        CredentialAuditAction::LeaseIssued => "Lease issued",
        CredentialAuditAction::LeaseRedeemed => "Lease redeemed",
        CredentialAuditAction::LeaseRevoked => "Lease revoked",
        CredentialAuditAction::SessionRevoked => "Session revoked",
        CredentialAuditAction::McpServerSaved => "MCP server saved",
        CredentialAuditAction::McpServerApproved => "MCP server approved",
        CredentialAuditAction::McpServerDeleted => "MCP server deleted",
        CredentialAuditAction::McpServerInjected => "MCP server injected",
    }
}
