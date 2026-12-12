use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, GitOperation, GitResult, SessionId};

#[component]
pub(crate) fn Commit(
    client: Client,
    actor: ActorId,
    session: SessionId,
    changed: Vec<String>,
    oncontext: EventHandler<String>,
    revision: Signal<u32>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut message = use_signal(String::new);
    let mut notice = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let reader = client.clone();
    let head = use_resource(move || {
        let visible = open();
        let _ = revision();
        let client = reader.clone();
        async move {
            if !visible {
                return Ok(None);
            }
            match crate::operation(&client, actor, session, String::new(), GitOperation::Head)
                .await?
            {
                GitResult::Head {
                    head,
                    branch,
                    index,
                } => Ok(Some((head, branch, index))),
                _ => Err("Unexpected repository state.".to_owned()),
            }
        }
    });
    let initial = changed
        .first()
        .map(|p| {
            format!(
                "Update {p}{}",
                if changed.len() > 1 {
                    " and related files"
                } else {
                    ""
                }
            )
        })
        .unwrap_or_default();
    let staged = !changed.is_empty();
    rsx! {section{class:"git-commit",button{aria_expanded:open(),onclick:move |_|open.toggle(),"Commit staged changes"}
        if open(){if let Some(result)=&*head.read(){match result {
            Ok(Some((expected,branch,index)))=>rsx!{
                strong{"{branch.as_deref().unwrap_or(\"Detached HEAD\")}"}
                label{"Commit message" textarea{value:message,oninput:move|e|message.set(e.value())}}
                button{disabled:!staged||busy(),onclick:move |_|message.set(initial.clone()),"Use filename summary"}
                button{disabled:!staged||busy(),onclick:move |_|oncontext.call("Review my staged diff and suggest a concise commit message. Leave the index and branch unchanged.".to_owned()),"Ask agent for message"}
                button{disabled:!staged||busy()||message().trim().is_empty(),onclick:{
                    let expected=expected.clone();let index=index.clone();
                    move |_|{if busy(){return;}busy.set(true);notice.set(String::new());let client=client.clone();let operation=GitOperation::Commit{head:expected.clone(),index:index.clone(),message:message()};
                        spawn(async move{match crate::operation(&client,actor,session,String::new(),operation).await{Ok(_)=>{message.set(String::new());notice.set("Committed.".into());revision+=1;},Err(e)=>notice.set(e)}busy.set(false);});
                    }
                },"Commit"}
            },
            Err(e)=>rsx!{p{role:"alert","{e}"}},_=>rsx!{}
        }}}
        if !notice().is_empty(){p{role:"status","{notice}"}}
    }}
}
