//! Controls for follow-ups in the current thread.
mod schedule;

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, CommandEnvelope, CommandId, FollowupRequest, HarnessCommand, SessionId, TurnId,
};

#[component]
pub fn Followups(
    client: Client,
    actor: ActorId,
    session: SessionId,
    draft: ReadSignal<String>,
    steer_turn: Option<TurnId>,
    has_attachments: bool,
    on_sent: EventHandler<String>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut revision = use_signal(|| 0_u64);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut date = use_signal(String::new);
    let mut repeat = use_signal(|| 0_u32);
    let mut retry = use_signal(|| None::<FollowupRequest>);
    let mut steering_retry = use_signal(|| None::<CommandEnvelope>);
    let reader = client.clone();
    let rows = use_resource(move || {
        let _ = revision();
        let visible = open();
        let client = reader.clone();
        async move {
            if visible {
                client.followups(session).await
            } else {
                Ok(Vec::new())
            }
        }
    });
    use_future(move || async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(5000).await;
            if *open.peek() {
                revision += 1;
            }
        }
    });
    let schedule_client = client.clone();
    let enqueue = move |_| {
        if busy() {
            return;
        }
        let text = draft();
        let due_at = match schedule::timestamp(&date()) {
            Ok(value) => value,
            Err(reason) => {
                error.set(reason.into());
                return;
            }
        };
        let mut request = FollowupRequest {
            id: CommandId::new(),
            text: text.clone(),
            due_at,
            repeat_seconds: (repeat() > 0).then_some(repeat()),
        };
        if let Some(prior) = retry() {
            request.id = prior.id;
            if request != prior {
                request.id = CommandId::new();
            }
        }
        retry.set(Some(request.clone()));
        busy.set(true);
        error.set(String::new());
        let client = schedule_client.clone();
        spawn(async move {
            match client.enqueue_followup(session, &request).await {
                Ok(_) => {
                    retry.set(None);
                    revision += 1;
                    on_sent.call(text);
                    date.set(String::new());
                    repeat.set(0);
                }
                Err(e) => error.set(e.to_string()),
            }
            busy.set(false);
        });
    };
    let steer_client = client.clone();
    let steer = move |_| {
        let Some(turn_id) = steer_turn else { return };
        if busy() {
            return;
        }
        let text = draft();
        let command = HarnessCommand::SteerMessage {
            turn_id,
            text: text.clone(),
        };
        let envelope = steering_retry()
            .filter(|previous| previous.command == command)
            .unwrap_or_else(|| CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: actor,
                session_id: session,
                command,
            });
        steering_retry.set(Some(envelope.clone()));
        busy.set(true);
        error.set(String::new());
        let client = steer_client.clone();
        spawn(async move {
            match client.command(&envelope).await {
                Ok(_) => {
                    on_sent.call(text);
                    steering_retry.set(None);
                }
                Err(e) => error.set(e.to_string()),
            }
            busy.set(false);
        });
    };
    let disabled = busy() || draft().trim().is_empty() || has_attachments;
    rsx! {
        div {class:"followups",
            button {class:"link-button",aria_expanded:open(),onclick:move |_|open.toggle(),mochiba_webui_component_icons::Icon{kind:mochiba_webui_component_icons::Glyph::Followup}"Follow-ups"}
            if open(){
                section {class:"followup-panel",aria_label:"Follow-ups",
                    div {class:"followup-time",
                        label {"Start time (local)" input {r#type:"datetime-local",value:date,oninput:move |e|date.set(e.value())}}
                        label {"Repeat" select {value:"{repeat}", onchange:move|e| repeat.set(e.value().parse().unwrap_or(0)),
                            option {value:"0","Once"} option {value:"3600","Hourly"} option {value:"86400","Daily"} option {value:"604800","Weekly"}
                        }}
                    }
                    div {class:"followup-actions",
                        button {disabled,onclick:enqueue,if date().is_empty() && repeat()==0 {"Queue after current turn"} else {"Schedule message"}}
                        if steer_turn.is_some(){button {disabled,onclick:steer,"Steer current turn"}}
                    }
                    if has_attachments {p{role:"status","Remove attachments to queue or steer this message."}}
                    if let Some(result)=&*rows.read(){match result{
                        Ok(items)=>rsx!{ul{for item in items {li {key:"{item.request.id}",
                            span {class:"followup-text","{item.request.text}"}
                            small {"{schedule::description(item)}"}
                            button {aria_label:schedule::removal_labels(item).0, onclick:{
                                let client=client.clone();
                                let item=item.clone();
                                move |_|{let client=client.clone();let item=item.clone();spawn(async move{
                                    match client.cancel_followup(session,&item).await {
                                        Ok(_)=>error.set(String::new()),
                                        Err(gatehouse_webui_api::ApiError::Conflict)=>error.set("The message changed before it could be cancelled. Check its delivery status.".into()),
                                        Err(e)=>error.set(e.to_string()),
                                    }
                                    revision+=1;
                                });}
                            },{schedule::removal_labels(item).1}}
                        }}}},
                        Err(e)=>rsx!{p{role:"alert","{e}"}}
                    }}
                    if !error().is_empty(){p{role:"alert","{error}"}}
                }
            }
        }
    }
}
