use dioxus::prelude::*;
use gatehouse_webui_api::{Client, workspace::CreateWorktree};
use gatehouse_wire::{ProfileId, SessionId};

#[component]
pub fn NewWorktree(
    client: Client,
    parent: String,
    profiles: Vec<ProfileId>,
    oncreated: EventHandler<String>,
) -> Element {
    let mut branch = use_signal(String::new);
    let mut base = use_signal(String::new);
    let mut profile = use_signal(|| {
        profiles
            .first()
            .map(ToString::to_string)
            .unwrap_or_default()
    });
    let mut id = use_signal(SessionId::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {details{class:"thread-worktree",summary{"New thread worktree"}
        label{"Branch" input{value:branch,placeholder:"feature/report",oninput:move|e|{id.set(SessionId::new());branch.set(e.value());}}}
        label{"Base" input{value:base,placeholder:"Workspace ref",oninput:move|e|{id.set(SessionId::new());base.set(e.value());}}}
        if profiles.len()>1{label{"Profile" select{value:profile,onchange:move|e|{id.set(SessionId::new());profile.set(e.value());},for p in profiles{option{value:"{p}","{p}"}}}}}
        button{r#type:"button",disabled:busy() || branch().trim().is_empty(),onclick:move |_|{
            if busy(){return;}
            let Ok(profile_id)=profile().parse() else {error.set("Choose an available profile.".into());return;};
            let client=client.clone();let parent=parent.clone();
            let request=CreateWorktree{id:id(),profile_id,branch:branch(),base:Some(base()).filter(|s| !s.is_empty())};
            busy.set(true);error.set(String::new());
            spawn(async move{match client.create_worktree(&parent,&request).await{Ok(workspace)=>{oncreated.call(workspace.id);id.set(SessionId::new());branch.set(String::new());},Err(e)=>error.set(e.to_string())}busy.set(false);});
        },"Create worktree"}
        if !error().is_empty(){p{role:"alert","{error}"}}
    }}
}
