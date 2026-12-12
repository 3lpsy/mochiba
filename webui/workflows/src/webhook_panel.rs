use crate::time;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::RequestId;
use wire_workflows::WorkflowWebhookSecretResponse;

fn trigger_url(id: RequestId) -> String {
    let path = format!("/api/v1/webhooks/workflows/{id}");
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(origin) = web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .filter(|o| !o.is_empty() && o != "null")
        {
            return format!("{origin}{path}");
        }
    }
    path
}

fn copy_text(text: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let owned = text.to_owned();
        spawn(async move {
            if let Some(window) = web_sys::window() {
                let clipboard = window.navigator().clipboard();
                let _ = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(&owned)).await;
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = text;
    }
}

#[component]
pub(crate) fn WebhookPanel(
    client: Client,
    id: RequestId,
    writable: bool,
    onchange: EventHandler<()>,
) -> Element {
    let cursor = use_signal(|| None::<RequestId>);
    let mut generation = use_signal(|| 0u64);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut copied = use_signal(|| None::<&'static str>);
    let mut revealed = use_signal(|| None::<WorkflowWebhookSecretResponse>);

    let api_cfg = client.clone();
    let config = use_resource(move || {
        let _ = generation();
        let api = api_cfg.clone();
        async move { api.workflow_webhook(id).await }
    });
    let api_deliv = client.clone();
    let deliveries = use_resource(move || {
        let _ = generation();
        let after = cursor();
        let api = api_deliv.clone();
        async move { api.workflow_webhook_deliveries(id, after).await }
    });

    let url = trigger_url(id);
    let enable_client = client.clone();
    let rotate_client = client.clone();
    let disable_client = client.clone();

    rsx! {
        section { class: "webhook-panel", aria_label: "Webhook trigger",
            div { class: "webhook-panel-header",
                h4 { "Webhook trigger" }
                button { r#type: "button", disabled: busy(), onclick: move |_| generation += 1, "Refresh" }
            }
            div { class: "webhook-url-row",
                code { class: "webhook-url", "{url}" }
                button {
                    r#type: "button",
                    onclick: {
                        let url = url.clone();
                        move |_| {
                            copy_text(&url);
                            copied.set(Some("URL copied"));
                        }
                    },
                    "Copy URL"
                }
            }
            if let Some(msg) = copied() {
                small { role: "status", "{msg}" }
            }
            if !error().is_empty() {
                p { role: "alert", "{error}" }
            }
            if let Some(secret) = revealed() {
                div { class: "webhook-secret-banner", role: "status",
                    strong { "Webhook secret (shown once only)" }
                    p { "Copy and store this secret now. Gatehouse will not display it again." }
                    div { class: "webhook-url-row",
                        code { class: "webhook-url", "{secret.secret}" }
                        button {
                            r#type: "button",
                            onclick: {
                                let value = secret.secret.clone();
                                move |_| {
                                    copy_text(&value);
                                    copied.set(Some("Secret copied"));
                                }
                            },
                            "Copy secret"
                        }
                        button { r#type: "button", onclick: move |_| revealed.set(None), "Dismiss" }
                    }
                    pre { {crate::webhook_deliveries::curl_snippets(&url, &secret.secret)} }
                }
            }
            match &*config.read() {
                None => rsx! { p { role: "status", "Loading webhook configuration…" } },
                Some(Err(e)) => rsx! { p { role: "alert", "{e}" } },
                Some(Ok(cfg)) => rsx! {
                    div { class: "workflow-actions",
                        if cfg.enabled {
                            small { class: "workflow-meta",
                                "Active"
                                if let Some(prefix) = &cfg.secret_prefix { " · Secret {prefix}…" }
                                if let Some(rotated) = cfg.rotated_at { " · Rotated {time::display(rotated)}" }
                            }
                            button {
                                r#type: "button",
                                disabled: !writable || busy(),
                                onclick: move |_| {
                                    if busy() {
                                        return;
                                    }
                                    busy.set(true);
                                    error.set(String::new());
                                    let api = rotate_client.clone();
                                    spawn(async move {
                                        match api.rotate_workflow_webhook(id).await {
                                            Ok(resp) => {
                                                revealed.set(Some(resp));
                                                generation += 1;
                                                onchange.call(());
                                            }
                                            Err(e) => error.set(e.to_string()),
                                        }
                                        busy.set(false);
                                    });
                                },
                                "Rotate secret"
                            }
                            button {
                                r#type: "button",
                                disabled: busy(),
                                onclick: move |_| {
                                    if busy() {
                                        return;
                                    }
                                    busy.set(true);
                                    error.set(String::new());
                                    let api = disable_client.clone();
                                    spawn(async move {
                                        match api.disable_workflow_webhook(id).await {
                                            Ok(()) => {
                                                revealed.set(None);
                                                generation += 1;
                                                onchange.call(());
                                            }
                                            Err(e) => error.set(e.to_string()),
                                        }
                                        busy.set(false);
                                    });
                                },
                                "Disable webhook"
                            }
                        } else {
                            button {
                                r#type: "button",
                                class: "primary",
                                disabled: !writable || busy(),
                                onclick: move |_| {
                                    if busy() {
                                        return;
                                    }
                                    busy.set(true);
                                    error.set(String::new());
                                    let api = enable_client.clone();
                                    spawn(async move {
                                        match api.enable_workflow_webhook(id).await {
                                            Ok(resp) => {
                                                revealed.set(Some(resp));
                                                generation += 1;
                                                onchange.call(());
                                            }
                                            Err(e) => error.set(e.to_string()),
                                        }
                                        busy.set(false);
                                    });
                                },
                                "Enable webhook"
                            }
                        }
                    }
                },
            }
            crate::webhook_deliveries::DeliveriesTable { deliveries, cursor }
        }
    }
}
