use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Revision};
use gatehouse_wire::{
    NotificationAuthMode, NotificationDestinationKind, NotificationDestinationRecord,
};
use mochiba_webui_settings_core::shared::{UserSummary, catalog};

use super::destination_access::{DestinationAccessFields, DraftInput, build_destination_input};
use super::model::is_notification_credential;

#[component]
pub(super) fn DestinationForm(
    client: Client,
    principal: Principal,
    existing: Option<NotificationDestinationRecord>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let is_existing = existing.is_some();
    let expected_revision = existing.as_ref().and_then(|r| r.revision);
    let mut id = use_signal(|| existing.as_ref().map_or_else(String::new, |r| r.id.clone()));
    let mut label = use_signal(|| {
        existing
            .as_ref()
            .map_or_else(String::new, |r| r.label.clone())
    });
    let mut kind = use_signal(|| {
        existing
            .as_ref()
            .map_or(NotificationDestinationKind::Webhook, |r| r.kind)
    });
    let mut url = use_signal(|| {
        existing
            .as_ref()
            .map_or_else(String::new, |r| r.url.clone())
    });
    let mut auth_kind = use_signal(|| match existing.as_ref().map(|r| &r.auth_mode) {
        Some(NotificationAuthMode::Bearer) => "bearer".to_owned(),
        Some(NotificationAuthMode::CustomHeader { .. }) => "custom_header".to_owned(),
        Some(NotificationAuthMode::HmacSha256 { .. }) => "hmac_sha256".to_owned(),
        _ => "none".to_owned(),
    });
    let mut auth_header = use_signal(|| match existing.as_ref().map(|r| &r.auth_mode) {
        Some(
            NotificationAuthMode::CustomHeader { header }
            | NotificationAuthMode::HmacSha256 { header },
        ) => header.clone(),
        _ => "X-Mochiba-Signature-256".to_owned(),
    });
    let mut credential_id = use_signal(|| {
        existing
            .as_ref()
            .and_then(|r| r.credential_id.clone())
            .unwrap_or_default()
    });
    let mut default_headers = use_signal(|| {
        existing
            .as_ref()
            .map(|r| {
                r.default_headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    });
    let mut enabled = use_signal(|| existing.as_ref().is_none_or(|r| r.enabled));
    let shared = use_signal(|| existing.as_ref().is_some_and(|r| r.shared));
    let users = use_signal(|| {
        existing
            .as_ref()
            .map(|r| r.users.clone())
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let api_creds = client.clone();
    let credentials = use_resource(move || {
        let api = api_creds.clone();
        async move { api.credentials().await }
    });
    let api_users = client.clone();
    let is_admin = principal.is_admin;
    let all_users = use_resource(move || {
        let api = api_users.clone();
        async move {
            if is_admin {
                catalog::<UserSummary>(&api, "users").await
            } else {
                Ok(vec![])
            }
        }
    });

    let notif_creds: Vec<_> = credentials
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|items| {
            items
                .iter()
                .filter(|c| is_notification_credential(c))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let user_rows = all_users
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();

    let submit_client = client.clone();
    let submit_principal = principal.clone();
    let on_submit = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        error.set(String::new());
        let input = match build_destination_input(
            DraftInput {
                id: id(),
                label: label(),
                kind: kind(),
                url: url(),
                auth_kind: auth_kind(),
                auth_header: auth_header(),
                credential_id: credential_id(),
                default_headers: default_headers(),
                enabled: enabled(),
                shared: shared(),
                users: users(),
            },
            &submit_principal,
        ) {
            Ok(v) => v,
            Err(msg) => {
                error.set(msg);
                return;
            }
        };
        let api = submit_client.clone();
        busy.set(true);
        spawn(async move {
            match api
                .put_notification_destination(&Revision {
                    expected_revision,
                    value: input,
                })
                .await
            {
                Ok(_) => ondone.call(()),
                Err(failure) => error.set(failure.to_string()),
            }
            busy.set(false);
        });
    };

    rsx! {
        form { class: "settings-form", onsubmit: on_submit,
            h4 { if is_existing { "Edit destination" } else { "New destination" } }
            fieldset { class: "management-fields full", disabled: busy(),
                label { "Destination ID" input { required: true, disabled: is_existing, maxlength: 128, placeholder: "ops-alerts", value: id(), oninput: move |e| id.set(e.value()) } }
                label { "Label" input { required: true, maxlength: 128, placeholder: "Ops Alerts", value: label(), oninput: move |e| label.set(e.value()) } }
                label { "Kind"
                    select {
                        value: if kind() == NotificationDestinationKind::Ntfy { "ntfy" } else { "webhook" },
                        onchange: move |e| kind.set(if e.value() == "ntfy" { NotificationDestinationKind::Ntfy } else { NotificationDestinationKind::Webhook }),
                        option { value: "ntfy", "ntfy" }
                        option { value: "webhook", "Webhook" }
                    }
                }
                label { "Auth mode"
                    select {
                        value: auth_kind(),
                        onchange: move |e| {
                            let next = e.value();
                            if next == "none" {
                                credential_id.set(String::new());
                            } else if next == "custom_header" && auth_header() == "X-Mochiba-Signature-256" {
                                auth_header.set("X-Webhook-Token".into());
                            } else if next == "hmac_sha256" && auth_header() == "X-Webhook-Token" {
                                auth_header.set("X-Mochiba-Signature-256".into());
                            }
                            auth_kind.set(next);
                        },
                        option { value: "none", "None" }
                        option { value: "bearer", "Bearer token" }
                        option { value: "custom_header", "Custom X-Header" }
                        option { value: "hmac_sha256", "HMAC-SHA256" }
                    }
                }
                label { class: "full", "HTTPS URL" input { required: true, placeholder: "https://ntfy.example.com/alerts", value: url(), oninput: move |e| url.set(e.value()) } }
                if matches!(auth_kind().as_str(), "custom_header" | "hmac_sha256") {
                    label { class: "full", "Auth header name" input { required: true, placeholder: "X-Mochiba-Signature-256", value: auth_header(), oninput: move |e| auth_header.set(e.value()) } }
                }
                if auth_kind() != "none" {
                    label { class: "full", "Vault Notification credential"
                        select { required: true, value: credential_id(), onchange: move |e| credential_id.set(e.value()),
                            option { value: "", "Choose a Notification secret" }
                            for cred in &notif_creds {
                                option { key: "{cred.metadata.id}", value: "{cred.metadata.id}", "{cred.metadata.label} ({cred.metadata.id})" }
                            }
                        }
                    }
                    p { class: "full muted",
                        "Create Notification secrets in "
                        a { href: "/settings/secrets/new", onclick: move |event| { if event.modifiers().is_empty() && mochiba_webui_settings_core::open_settings_page("secrets/new").is_ok() { event.prevent_default(); } }, "Settings -> Secrets" }
                        " with recipient matching this Destination ID."
                    }
                }
                label { class: "full", "Default headers (optional, one X-Header: value per line)" textarea { rows: 2, placeholder: "X-Environment: prod", value: default_headers(), oninput: move |e| default_headers.set(e.value()) } }
                label { class: "check choice-row full", input { r#type: "checkbox", checked: enabled(), onchange: move |e| enabled.set(e.checked()) } "Enabled" }
                if principal.is_admin {
                    DestinationAccessFields { shared, users, all_users: user_rows }
                }
            }
            if !error().is_empty() { p { class: "full", role: "alert", "{error}" } }
            div { class: "full settings-actions",
                button { r#type: "submit", class: "primary", disabled: busy(), "Save destination" }
                button { r#type: "button", disabled: busy(), onclick: move |_| oncancel.call(()), "Cancel" }
            }
        }
    }
}
