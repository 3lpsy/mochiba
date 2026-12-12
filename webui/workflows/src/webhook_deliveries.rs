use crate::time;
use dioxus::prelude::*;
use gatehouse_wire::RequestId;
use wire_workflows::{WorkflowPage, WorkflowWebhookDelivery};

pub(super) fn curl_snippets(url: &str, secret: &str) -> String {
    format!(
        "# Bearer auth\ncurl -X POST \"{url}\" \\\n  -H \"Authorization: Bearer {secret}\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"event\":\"deploy\"}}'\n\n# HMAC-SHA256 auth\nBODY='{{\"event\":\"deploy\"}}'\nSIG=$(printf '%s' \"$BODY\" | openssl dgst -sha256 -hmac \"{secret}\" -r | awk '{{print $1}}')\ncurl -X POST \"{url}\" \\\n  -H \"X-Mochiba-Signature-256: sha256=$SIG\" \\\n  -H \"Content-Type: application/json\" \\\n  -d \"$BODY\""
    )
}

#[component]
pub(super) fn DeliveriesTable(
    deliveries: Resource<
        Result<WorkflowPage<WorkflowWebhookDelivery>, gatehouse_webui_api::ApiError>,
    >,
    mut cursor: Signal<Option<RequestId>>,
) -> Element {
    rsx! {
        h5 { "Recent deliveries" }
        match &*deliveries.read() {
            None => rsx! { p { role: "status", "Loading deliveries…" } },
            Some(Err(e)) => rsx! { p { role: "alert", "{e}" } },
            Some(Ok(page)) if page.items.is_empty() => rsx! {
                p { class: "workflow-meta", "No webhook deliveries recorded yet." }
            },
            Some(Ok(page)) => rsx! {
                div { class: "webhook-table-wrap",
                    table { class: "webhook-deliveries-table",
                        thead {
                            tr {
                                th { "Received" }
                                th { "Event" }
                                th { "Delivery ID" }
                                th { "Status" }
                                th { "Run / Detail" }
                            }
                        }
                        tbody {
                            for item in &page.items {
                                tr { key: "{item.id}",
                                    td { "{time::display(item.received_at)}" }
                                    td { {item.event.as_deref().unwrap_or("-")} }
                                    td { class: "webhook-mono", {item.delivery_id.as_deref().unwrap_or("-")} }
                                    td { "{item.status}" }
                                    td {
                                        if let Some(run_id) = item.run_id {
                                            span { class: "webhook-mono", "{run_id}" }
                                        } else if let Some(detail) = &item.detail {
                                            "{detail}"
                                        } else {
                                            "-"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                nav { class: "workflow-actions", aria_label: "Webhook deliveries pages",
                    if cursor().is_some() {
                        button { r#type: "button", onclick: move |_| cursor.set(None), "Newest deliveries" }
                    }
                    if let Some(next) = page.next {
                        button { r#type: "button", onclick: move |_| cursor.set(Some(next)), "Older deliveries" }
                    }
                }
            },
        }
    }
}
