use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, CommandEnvelope, CommandId, HarnessCommand, HarnessEvent, SessionId,
};

#[component]
pub fn ModelControl(
    client: Client,
    actor: ActorId,
    session: Option<SessionId>,
    model: Signal<String>,
    mut catalog_models: Signal<Vec<String>>,
    mut is_pending: Signal<bool>,
) -> Element {
    let mut active = use_signal(String::new);
    let mut provider_namespace = use_signal(|| None::<String>);
    let mut models = use_signal(Vec::<String>::new);
    use_effect(move || {
        if session.is_none() {
            models.set(catalog_models());
        }
    });
    let mut requested = use_signal(|| None::<String>);
    let mut requested_command = use_signal(|| None::<CommandId>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut custom = use_signal(|| false);
    let gate = use_context::<mochiba_webui_provider_workbench::polling::PollGate>();
    let poll = client.clone();
    use_future(move || {
        let client = poll.clone();
        async move {
            let Some(id) = session else {
                return;
            };
            let mut initialized = false;
            let mut has_poll_error = false;
            let mut after = 0;
            loop {
                gate.wait(Some(id)).await;
                if !initialized {
                    match client.session(id).await {
                        Ok(record) => {
                            provider_namespace
                                .set(record.value.start.request.options.provider_id.clone());
                            let value =
                                record.value.start.request.options.model.unwrap_or_default();
                            active.set(value.clone());
                            model.set(value);
                            initialized = true;
                        }
                        Err(failure) => {
                            has_poll_error = true;
                            error.set(failure.to_string());
                            gate.failed(Some(id), failure);
                            gloo_timers::future::TimeoutFuture::new(1000).await;
                            continue;
                        }
                    }
                }
                gate.wait(Some(id)).await;
                match client.events(id, after).await {
                    Ok(events) => {
                        if has_poll_error {
                            error.set(String::new());
                            has_poll_error = false;
                        }
                        for envelope in events {
                            after = after.max(envelope.sequence);
                            match envelope.event {
                                HarnessEvent::Ready { capabilities, .. } => {
                                    if model().is_empty() && capabilities.models.len() == 1 {
                                        active.set(capabilities.models[0].clone());
                                        model.set(capabilities.models[0].clone());
                                    }
                                    if models.read().is_empty() {
                                        catalog_models.set(capabilities.models.clone());
                                        models.set(capabilities.models);
                                    }
                                }
                                HarnessEvent::ModelsAvailable { models: available } => {
                                    catalog_models.set(available.clone());
                                    models.set(available);
                                }
                                HarnessEvent::ModelChanged { model: value } => {
                                    let is_showing_active =
                                        model().is_empty() || model() == active();
                                    active.set(value.clone());
                                    if is_showing_active {
                                        model.set(value.clone());
                                    }
                                    let is_confirmed = requested.read().as_ref() == Some(&value);
                                    if is_confirmed {
                                        requested.set(None);
                                        requested_command.set(None);
                                    }
                                }
                                HarnessEvent::Error { code, message, .. }
                                    if code == "model_rejected" =>
                                {
                                    requested.set(None);
                                    requested_command.set(None);
                                    error.set(message);
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(failure) => {
                        has_poll_error = true;
                        error.set(failure.to_string());
                        gate.failed(Some(id), failure);
                    }
                }
                if let Some(command) = requested_command() {
                    match client
                        .get::<gatehouse_wire::CommandDelivery>(&format!(
                            "/api/v1/sessions/{id}/commands/{command}"
                        ))
                        .await
                    {
                        Ok(gatehouse_wire::CommandDelivery::Rejected { message }) => {
                            if requested_command() == Some(command) {
                                requested.set(None);
                                requested_command.set(None);
                                error.set(message);
                            }
                        }
                        Err(failure) => gate.command_failed(id, failure),
                        _ => {}
                    }
                }
                gloo_timers::future::TimeoutFuture::new(1000).await;
            }
        }
    });
    use_effect(move || {
        is_pending
            .set(session.is_some() && (model() != active() || requested().is_some() || busy()));
    });
    rsx! { div { class: "model-picker",
        crate::model_menu::ModelMenu {
            id:session.map_or_else(||"new".into(),|id|id.to_string()),
            value:if custom(){"__custom__".into()}else{model()}, models:models(),is_default_allowed:session.is_none(),
            onselect:move |value:String|{if value=="__custom__"{custom.set(true);}else{custom.set(false);model.set(value);}}
        }
        if custom(){input{aria_label:"Custom model",placeholder:"Provider model ID",maxlength:256,value:model,oninput:move |e|model.set(e.value())}}
        if let Some(id) = session {
            if !model().trim().is_empty() && model() != active() { button { class: "model-apply", disabled: busy() || requested().as_ref()==Some(&model()), onclick: move |_| {
                let value = qualified_model(provider_namespace.read().as_deref(), &model()); model.set(value.clone()); let client = client.clone(); busy.set(true); requested.set(Some(value.clone()));let command_id=CommandId::new();requested_command.set(Some(command_id));
                spawn(async move {
                    let envelope = CommandEnvelope { command_id, actor_id: actor, session_id: id, command: HarnessCommand::SelectModel { model: value.clone() } };
                    match client.command(&envelope).await {
                        Ok(_) => { error.set(String::new()); }, Err(e) => { if requested().as_ref()==Some(&value){requested.set(None);requested_command.set(None);} error.set(e.to_string()); },
                    }
                    busy.set(false);
                });
            }, "Apply" } }
        }
        if session.is_some() && model()!=active(){small{class:"model-pending",role:"status","Apply the model change before sending."}}
        if let Some(value) = requested() { small { role: "status", "{value}: awaiting agent confirmation" } }
        if !error().is_empty() { small { class: "error", role: "alert", "{error}" } }
    } }
}

fn qualified_model(provider: Option<&str>, model: &str) -> String {
    let model = model.trim();
    match provider {
        Some(provider) if !model.starts_with(&format!("{provider}/")) => {
            format!("{provider}/{model}")
        }
        _ => model.to_owned(),
    }
}

#[cfg(test)]
#[path = "model_control/tests.rs"]
mod tests;
