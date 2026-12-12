use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, ForgeAction, ForgePermission as Right, ForgeSubmission, GitOperation, GitResult,
    PullRequest, RequestId, SessionId,
};

#[component]
pub(crate) fn ForgePanel(
    client: Client,
    actor: ActorId,
    session: SessionId,
    oncontext: EventHandler<String>,
    is_runtime_available: bool,
) -> Element {
    let mut open = use_signal(|| false);
    let mut publish_open = use_signal(|| false);
    let mut last_published = use_signal(|| None::<String>);
    let mut revision = use_signal(|| 0u32);
    let mut page = use_signal(|| 1u32);
    let mut selected = use_signal(|| None::<PullRequest>);
    let mut branch = use_signal(String::new);
    let mut base = use_signal(String::new);
    let mut title = use_signal(String::new);
    let mut body = use_signal(String::new);
    let read = client.clone();
    let list = use_resource(move || {
        let client = read.clone();
        let p = page();
        let _ = revision();
        async move { client.forge_pulls(session, p).await }
    });
    let read = client.clone();
    let head = use_resource(move || {
        let client = read.clone();
        let _ = open();
        let _ = revision();
        async move {
            if !is_runtime_available {
                return None;
            }
            match crate::operation(&client, actor, session, String::new(), GitOperation::Head).await
            {
                Ok(GitResult::Head { head, branch, .. }) => Some((head, branch)),
                _ => None,
            }
        }
    });
    let mut refresh = move |()| {
        selected.set(None);
        revision += 1;
    };
    let snapshot = list.read();
    let Some(result) = snapshot.as_ref() else {
        return rsx! {};
    };
    let list = match result {
        Ok(list) => list,
        Err(gatehouse_webui_api::ApiError::Forbidden | gatehouse_webui_api::ApiError::NotFound) => {
            return rsx! {};
        }
        Err(e) => return rsx! {p{role:"status","Pull requests: {e}"}},
    };
    let state = head.read();
    let checkout = state.as_ref().and_then(Option::as_ref);
    if list.permissions.is_empty() {
        if !is_runtime_available {
            return rsx! {};
        }
        let Some((head_oid, local_branch)) = checkout else {
            return rsx! {};
        };
        return rsx! {
            section { class: "git-forge",
                button {
                    aria_expanded: publish_open(),
                    onclick: move |_| publish_open.toggle(),
                    "Publish local repository"
                }
                if let Some(url) = last_published() {
                    p { role: "status", "Published: {url}" }
                }
                if publish_open() {
                    crate::publish::PublishForm {
                        client: client.clone(),
                        session,
                        head: head_oid.clone(),
                        initial_branch: local_branch.clone().unwrap_or_default(),
                        onpublished: move |resp: gatehouse_wire::PublishRepositoryResponse| {
                            last_published.set(Some(resp.web_url.unwrap_or(resp.repository)));
                            publish_open.set(false);
                            open.set(true);
                            revision += 1;
                        },
                    }
                }
            }
        };
    }
    let rights = list.permissions.clone();
    let local = checkout.and_then(|(_, b)| b.as_deref()).unwrap_or_default();
    let destination = if branch().is_empty() {
        local.to_owned()
    } else {
        branch()
    };
    rsx! {section{class:"git-forge",button{aria_expanded:open(),onclick:move |_|open.toggle(),"Repository actions"}
        if let Some(url) = last_published() {
            p { role: "status", "Published: ",
                if crate::publish_model::is_safe_http_url(&url) {
                    a { href: "{url}", target: "_blank", rel: "noopener noreferrer", "{url}" }
                } else {
                    "{url}"
                }
            }
        }
        if open(){
            if is_runtime_available && rights.contains(&Right::Push) || rights.contains(&Right::Open){
                label{"Source branch" input {value:"{destination}",oninput:move|e|branch.set(e.value())}}
            }
            if is_runtime_available && rights.contains(&Right::Push) {
                if let Some((oid,_))=checkout {
                    Submit{client:client.clone(),session,label:"Push commit".to_owned(),action:ForgeAction::Push{head:oid.clone(),branch:destination.clone()},onupdate:refresh}
                    small{" {oid:.8} → {destination}"}
                }
            }
            if rights.contains(&Right::Open) {
                details{summary{"Open pull request"}
                    label{"Target branch" input{value:base,oninput:move|e|base.set(e.value())}}
                    label{"Title" input{value:title,oninput:move|e|title.set(e.value())}}
                    label{"Description" textarea{value:body,oninput:move|e|body.set(e.value())}}
                    Submit{client:client.clone(),session,label:"Create pull request".to_owned(),action:ForgeAction::Open{head:destination,base:base(),title:title(),body:body()},onupdate:refresh}
                }
            }
            if rights.contains(&Right::Read) {
                h3{"Open pull requests"}
                if list.items.is_empty(){p{"No open pull requests."}}
                for pr in &list.items {
                    button{class:"change-row",onclick:{let pr=pr.clone();move |_|selected.set(Some(pr.clone()))},"#{pr.number} {pr.title}"}
                }
                div {class:"toolbar",
                    if page()>1 {button{onclick:move |_|{selected.set(None);page-=1;},"Previous"}}
                    if let Some(next)=list.next {button{onclick:move |_|{selected.set(None);page.set(next);},"Next"}}
                    button{onclick:move |_|refresh(()),"Refresh"}
                }
            }
            if let Some(pr)=selected(){crate::pull::Pull{key:"{pr.number}-{pr.head}",client:client.clone(),session,pr,rights,oncontext,onupdate:refresh}}
        }
    }}
}

#[component]
pub(crate) fn Submit(
    client: Client,
    session: SessionId,
    label: String,
    action: ForgeAction,
    onupdate: EventHandler<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut receipt = use_signal(|| None::<(ForgeAction, RequestId)>);
    let mut error = use_signal(String::new);
    rsx! {button{disabled:busy()||!action.is_valid(),onclick:move |_|{
        if busy(){return;}busy.set(true);error.set(String::new());
        let id=receipt().filter(|(a,_)|a==&action).map_or_else(RequestId::new,|(_,id)|id);
        receipt.set(Some((action.clone(),id)));
        let client=client.clone();let req=ForgeSubmission{request_id:id,action:action.clone()};
        spawn(async move{match client.forge_action(session,&req).await{Ok(())=>{error.set("Saved.".into());onupdate.call(());},Err(e)=>error.set(e.to_string())}busy.set(false);});
    },"{label}"} if !error().is_empty(){p{role:"status","{error}"}}}
}
