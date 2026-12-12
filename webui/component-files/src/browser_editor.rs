use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::SessionId;
use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct EditorLaunch {
    url: String,
}

#[component]
pub(crate) fn BrowserEditor(
    client: Client,
    session: SessionId,
    onclose: EventHandler<()>,
) -> Element {
    let mut retry = use_signal(|| 0_u32);
    let editor = use_resource(move || {
        let client = client.clone();
        let _ = retry();
        async move {
            client
                .post::<EditorLaunch>(
                    &format!("/api/v1/sessions/{session}/editor"),
                    &serde_json::json!({}),
                )
                .await
        }
    });
    rsx! {
        section { class: "browser-ide", style: "display:flex;flex-direction:column;min-height:480px;height:100%;",
            div { class: "editor-header",
                strong { "VS Code" }
                if let Some(Ok(launch)) = editor.read().as_ref() {
                    a { href: launch.url.clone(), target: "_blank", rel: "noopener noreferrer", "Open in tab" }
                }
                button { onclick: move |_| onclose.call(()), "Close IDE" }
            }
            match editor.read().as_ref() {
                None => rsx! { p { role: "status", "Starting workspace editor…" } },
                Some(Err(error)) => rsx! { div { role: "alert", p { "The workspace editor could not start. {error}" } button { onclick: move |_| {retry += 1;}, "Retry editor" } } },
                Some(Ok(launch)) => rsx! { iframe {
                    title: "Session workspace IDE", src: launch.url.clone(),
                    style: "border:0;flex:1;width:100%;min-height:420px;background:#000;",
                    referrerpolicy: "no-referrer",
                    allow: "clipboard-read; clipboard-write",
                } },
            }
        }
    }
}
