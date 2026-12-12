use dioxus::prelude::*;
use gatehouse_webui_api::{Client, RestoreCheckpoint, RestoreScope, SessionSummary};
use gatehouse_wire::{SessionId, TurnId};

#[component]
pub fn RestoreTurn(client: Client, session: SessionId, turn: TurnId, sequence: u64) -> Element {
    let mut action = use_signal(|| None::<TurnAction>);
    rsx! {details{class:"turn-actions",summary{"Turn actions"}
        div{class:"toolbar",for (choice,label) in [(TurnAction::Revert,"Revert this thread"),(TurnAction::Restore,"Restore into a session"),(TurnAction::Fork,"Fork from this turn"),(TurnAction::Delegate,"Delegate a task")]{
            button{r#type:"button",class:"composer-option",aria_expanded:action()==Some(choice),onclick:move |_|action.set((action()!=Some(choice)).then_some(choice)),"{label}"}
        }}
        match action(){
            Some(TurnAction::Revert)=>rsx!{ForkTurn{client,session,sequence,is_revert:true,oncancel:move |()|action.set(None)}},
            Some(TurnAction::Fork)=>rsx!{ForkTurn{client,session,sequence,is_revert:false,oncancel:move |()|action.set(None)}},
            Some(TurnAction::Restore)=>rsx!{RestoreForm{client,session,turn,sequence,oncancel:move |()|action.set(None)}},
            Some(TurnAction::Delegate)=>rsx!{crate::delegation::DelegateForm{client,session,sequence,oncancel:move |()|action.set(None)}},
            None=>rsx!{},
        }
    }}
}

#[component]
fn ForkTurn(
    client: Client,
    is_revert: bool,
    session: SessionId,
    sequence: u64,
    oncancel: EventHandler<()>,
) -> Element {
    let setup = client.clone();
    let data = use_resource(move || {
        let api = setup.clone();
        async move { api.checkpoints(session, sequence.saturating_sub(1)).await }
    });
    let read = data.read();
    match read.as_ref() {
        Some(Ok(page)) => match page.items.iter().find(|row| row.sequence == sequence) {
            Some(checkpoint) => {
                rsx! {crate::fork::ForkForm{client,checkpoint:*checkpoint,is_revert,oncancel}}
            }
            None => rsx! {p{role:"alert","Checkpoint unavailable."}},
        },
        Some(Err(e)) => rsx! {p{role:"alert","Could not load this checkpoint. {e}"}},
        None => rsx! {p{role:"status","Loading checkpoint…"}},
    }
}

#[component]
fn RestoreForm(
    client: Client,
    session: SessionId,
    turn: TurnId,
    sequence: u64,
    oncancel: EventHandler<()>,
) -> Element {
    let mut destination = use_signal(|| None::<SessionId>);
    let mut files = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let setup = client.clone();
    let data = use_resource(move || {
        let api = setup.clone();
        async move {
            let page = api.checkpoints(session, sequence.saturating_sub(1)).await?;
            let checkpoint = page
                .items
                .into_iter()
                .find(|row| row.sequence == sequence && row.turn_id == turn)
                .ok_or(gatehouse_webui_api::ApiError::NotFound)?;
            let sessions = api
                .catalog_all::<SessionSummary>("sessions")
                .await?
                .into_iter()
                .map(|row| row.value)
                .filter(|row| row.id != session && row.status == "ready" && !row.archived)
                .collect::<Vec<_>>();
            Ok::<_, gatehouse_webui_api::ApiError>((checkpoint, sessions))
        }
    });
    let snapshot = data.read();
    let Some(result) = snapshot.as_ref() else {
        return rsx! {p{role:"status","Loading checkpoints…"}};
    };
    let (checkpoint, sessions) = match result {
        Ok(data) => data,
        Err(e) => return rsx! {p{class:"error",role:"alert","Checkpoint unavailable: {e}"}},
    };
    let checkpoint = *checkpoint;
    rsx! {
        form{class:"checkpoint-form",onsubmit:move |e|{
            e.prevent_default();let Some(destination)=destination() else{return};if busy(){return}
            busy.set(true);error.set(String::new());let client=client.clone();spawn(async move{
                let request=RestoreCheckpoint{destination,scope:if files(){RestoreScope::ConversationAndFiles}else{RestoreScope::Conversation}};
                match client.restore_checkpoint(checkpoint,&request).await{
                    Ok(_)=>{if let Some(window)=web_sys::window(){let _=window.location().assign(&format!("/sessions/{destination}"));}},
                    Err(failure)=>error.set(format!("Could not restore this checkpoint. {failure}")),
                }
                busy.set(false);
            });
        },
            if sessions.is_empty(){p{"Start a fresh session on the orchestrator you want to use, then restore this turn into it."}}
            else{label{"Fresh session" select{required:true,disabled:busy(),onchange:move|e|destination.set(e.value().parse().ok()),
                option{value:"","Choose a session"}
                for row in sessions{option{value:"{row.id}","{mochiba_webui_provider_workbench::session_label(row)} · {row.machine_id}"}}
            }}}
            if checkpoint.has_workspace_changeset{label{input{r#type:"checkbox",checked:files(),onchange:move|e|files.set(e.checked())}"Restore workspace changes"}}
            small{"Continue through this turn. The original session remains available."}
            div{class:"toolbar",button{r#type:"submit",disabled:busy()||destination().is_none(),"Restore checkpoint"}button{r#type:"button",disabled:busy(),onclick:move |_|oncancel.call(()),"Cancel"}}
            if !error().is_empty(){p{class:"error",role:"alert","{error}"}}
        }
    }
}

#[component]
pub fn History(client: Client, session: SessionId) -> Element {
    let mut after = use_signal(|| 0_u64);
    let record = use_resource(move || {
        let api = client.clone();
        let cursor = after();
        async move { api.restored_history(session, cursor).await }
    });
    let read = record.read();
    let Some(Ok(Some(page))) = read.as_ref() else {
        return rsx! {};
    };
    let next = page.next;
    rsx! {details{class:"checkpoint-history",summary{"History from checkpoint"}
        for item in &page.items{article{key:"{item.cursor}",strong{"{item.role}"}pre{class:"prose","{item.text}"}}}
        if let Some(next)=next{button{onclick:move |_|after.set(next),"Next page"}}
        if after()>0{button{onclick:move |_|after.set(0),"First page"}}
    }}
}

#[derive(Clone, Copy, PartialEq)]
enum TurnAction {
    Revert,
    Restore,
    Fork,
    Delegate,
}
