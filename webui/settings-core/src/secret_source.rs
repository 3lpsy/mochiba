use dioxus::prelude::*;
use gatehouse_webui_api::Client;

#[component]
pub fn SecretSourcePicker(
    client: Client,
    mut source: Signal<String>,
    mut secret: Signal<String>,
) -> Element {
    let mut sources = use_resource(move || {
        let api = client.clone();
        async move { api.secret_sources().await }
    });
    match &*sources.read_unchecked() {
        Some(Ok(entries)) if !entries.is_empty() || !source().is_empty() => rsx! {
            label { class:"full", "Secret source"
                select { aria_label:"Secret source",value:source(),onchange:move |event|{
                    source.set(event.value());
                    secret.set(String::new());
                },
                    option { value:"", "Encrypted value" }
                    if !source().is_empty() && !entries.contains_key(&source()) {
                        option { value:source(), "{source} (unavailable)" }
                    }
                    for (alias,kind) in entries {
                        option { value:alias.clone(), "{alias} ({kind})" }
                    }
                }
            }
        },
        Some(Err(_)) => {
            rsx! {button {r#type:"button",onclick:move |_| sources.restart(),"Retry secret sources"}}
        }
        _ => rsx! {},
    }
}
