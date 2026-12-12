use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionEndStatus as EndStatus};
use gatehouse_wire::{SessionAction, SessionId};
use wasm_bindgen::JsCast;

#[component]
pub fn EndSession(client: Client, session: SessionId, initial: Option<EndStatus>) -> Element {
    let read_client = client.clone();
    let mut details = use_resource(move || {
        let client = read_client.clone();
        async move { client.session(session).await }
    });
    let mut confirming = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut message =
        use_signal(|| initial.map_or_else(String::new, |status| status_message(status).into()));
    let mut error = use_signal(String::new);
    let mut ending = use_signal(|| initial);
    let mut endings = use_context::<Signal<std::collections::BTreeMap<SessionId, EndStatus>>>();
    use_effect(move || {
        if let Some(status) = ending() {
            endings.write().insert(session, status);
        }
    });
    let mut canonical = use_signal(|| session);
    let mut polling = use_signal(|| initial == Some(EndStatus::Ending));
    use_effect(use_reactive((&initial,), move |(initial,)| {
        if initial == Some(EndStatus::Ended) || ending.peek().is_none() && initial.is_some() {
            ending.set(initial);
            polling.set(initial == Some(EndStatus::Ending));
            message.set(initial.map_or_else(String::new, |status| status_message(status).into()));
        }
    }));
    let poll_client = client.clone();
    use_future(move || poll(poll_client.clone(), canonical, ending, polling, message));
    let is_allowed = details
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .is_some_and(|record| {
            record
                .value
                .start
                .request
                .allowed_actions
                .contains(&SessionAction::Terminate)
        });
    let dialog_id = format!("end-session-{session}");
    rsx! {
        section { class: "end-session-action", style: "padding:16px 20px;border-bottom:1px solid #382a32;background:#191216",
            button { class: "danger", disabled: !is_allowed || busy() || ending()==Some(EndStatus::Ended) || polling(), onclick: move |_| { confirming.set(true); error.set(String::new()); }, "End session" }
            if let Some(Err(failure))=details.read().as_ref(){p{role:"alert",class:"error","Could not check session permissions: {failure}"}button{onclick:move |_|details.restart(),"Retry session permissions"}}
            if !message().is_empty() { p { role: "status", "{message}" } }
            if ending()==Some(EndStatus::Ending) && !polling(){button{onclick:move |_|polling.set(true),"Check end status"}}
        }
        if confirming() {
            dialog { id: dialog_id.clone(), class: "stop-confirm", aria_label: "End this session?",
                onmounted: move |_| {
                    if let Some(dialog) = web_sys::window().and_then(|window| window.document())
                        .and_then(|document| document.get_element_by_id(&dialog_id))
                        .and_then(|element| element.dyn_into::<web_sys::HtmlDialogElement>().ok()) { let _ = dialog.show_modal(); }
                },
                oncancel: move |event| { if busy() { event.prevent_default(); } else { confirming.set(false); } },
                h3 { "End this session?" }
                p { "Stop this conversation's agents and terminals. Keep its files and conversation history." }
                if !error().is_empty() { p { class: "error", role: "alert", "{error}" } }
                div { class: "dialog-actions",
                    button { autofocus: true, disabled: busy(), onclick: move |_| confirming.set(false), "Keep session" }
                    button { class: "danger", disabled: busy(), onclick: move |_| {
                        if busy() { return; }
                        busy.set(true);
                        let client = client.clone();
                        spawn(async move {
                            match client.post::<EndResponse>(&format!("/api/v1/sessions/{session}/end"), &()).await {
                                Ok(response) => { canonical.set(response.session_id); confirming.set(false); ending.set(Some(response.status)); message.set(status_message(response.status).into()); polling.set(response.status==EndStatus::Ending); }
                                Err(failure) => error.set(format!("Could not end the session: {failure} You can retry safely.")),
                            }
                            busy.set(false);
                        });
                    }, if busy() { "Ending…" } else { "End agents and terminals" } }
                }
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct EndResponse {
    session_id: SessionId,
    status: EndStatus,
}
fn status_message(status: EndStatus) -> &'static str {
    match status {
        EndStatus::Ending => "End requested. Waiting for all agents and terminals to stop.",
        EndStatus::Ended => "Session ended. Its workspace is available for another session.",
        EndStatus::RetryRequired => {
            "Some agents could not be stopped. End the session again to retry cleanup."
        }
    }
}
async fn poll(
    client: Client,
    canonical: Signal<SessionId>,
    mut ending: Signal<Option<EndStatus>>,
    mut polling: Signal<bool>,
    mut message: Signal<String>,
) {
    let mut attempts = 0;
    loop {
        if polling() {
            attempts += 1;
            let session = *canonical.peek();
            match client
                .get::<EndResponse>(&format!("/api/v1/sessions/{session}/end"))
                .await
            {
                Ok(response) if response.session_id == session => {
                    ending.set(Some(response.status));
                    message.set(status_message(response.status).into());
                    if response.status != EndStatus::Ending {
                        polling.set(false);
                    }
                }
                Ok(_) => {
                    message.set(
                        "The returned session did not match. Check end status before retrying."
                            .into(),
                    );
                    polling.set(false);
                }
                Err(failure) => {
                    message.set(format!(
                        "Could not confirm shutdown: {failure}. Check end status to retry."
                    ));
                    polling.set(false);
                }
            }
            if attempts >= 60 && polling() {
                message.set(
                    "Still waiting for shutdown confirmation. Check end status again shortly."
                        .into(),
                );
                polling.set(false);
            }
        } else {
            attempts = 0;
        }
        gloo_timers::future::TimeoutFuture::new(1000).await;
    }
}
