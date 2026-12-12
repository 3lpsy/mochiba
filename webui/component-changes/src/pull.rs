use crate::{forge::Submit, patch::PatchReview};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ForgeAction, ForgePermission as Right, PullRequest, SessionId};
use std::collections::BTreeSet;
#[component]
pub(crate) fn Pull(
    client: Client,
    session: SessionId,
    pr: PullRequest,
    rights: BTreeSet<Right>,
    oncontext: EventHandler<String>,
    onupdate: EventHandler<()>,
) -> Element {
    let mut page = use_signal(|| 1u32);
    let mut selected = use_signal(String::new);
    let mut comment = use_signal(String::new);
    let mut confirm = use_signal(|| false);
    let oid = pr.head.clone();
    let read = client.clone();
    let number = pr.number;
    let review = use_resource(move || {
        let client = read.clone();
        let oid = oid.clone();
        let p = page();
        async move { client.forge_review(session, number, &oid, p, None).await }
    });
    let head = pr.head;
    rsx! {section{aria_label:"Pull request review",h3{"#{number} {pr.title}"}
        p{"{pr.head_branch} → {pr.base} · {head:.8}"} a{href:pr.url,target:"_blank",rel:"noopener noreferrer","View on host"}
        match &*review.read(){
            None=>rsx!{p{role:"status","Reading changes…"}},
            Some(Err(e))=>rsx!{p{role:"alert","{e}"}},
            Some(Ok(files))=>rsx!{
                for file in &files.files{
                    button{class:"change-row",onclick:{let p=file.path.clone();move |_|selected.set(p.clone())},"{file.path}"}
                    if selected()==file.path{
                        if let Some(patch)=&file.patch{PatchReview{path:file.path.clone(),scope:format!("#{number} {head}"),patch:patch.clone(),oncontext}}
                        else{HostedFile{key:"{file.path}-{page}",client:client.clone(),session,number,head:head.clone(),page:page(),filename:file.path.clone(),oncontext}}
                    }
                }
                div{class:"toolbar",if page()>1{button{onclick:move |_|page-=1,"Previous files"}}if let Some(next)=files.next{button{onclick:move |_|page.set(next),"Next files"}}}
            }
        }
        if rights.contains(&Right::Review){
            label{"Review comment" textarea{value:comment,oninput:move|e|comment.set(e.value())}}
            Submit{client:client.clone(),session,label:"Post comment".to_owned(),action:ForgeAction::Comment{number,head:head.clone(),body:comment()},onupdate}
            Submit{client:client.clone(),session,label:if pr.is_branch_review{"Approve current PR head".to_owned()}else{"Approve commit".to_owned()},action:ForgeAction::Approve{number,head:head.clone()},onupdate}
        }
        if rights.contains(&Right::Merge){
            if confirm(){
                if pr.is_branch_merge{
                    p{"Merge the current PR head into {pr.base}? The host checks its current branch at merge time. Last reviewed {head:.8}."}
                }else{p{"Merge {head:.8} into {pr.base}?"}}
                Submit{client:client.clone(),session,label:"Confirm merge".to_owned(),action:ForgeAction::Merge{number,head:head.clone()},onupdate}
                button{onclick:move |_|confirm.set(false),"Cancel"}
            }else{button{onclick:move |_|confirm.set(true),"Merge…"}}
        }
    }}
}

#[component]
fn HostedFile(
    client: Client,
    session: SessionId,
    number: u64,
    head: String,
    page: u32,
    filename: String,
    oncontext: EventHandler<String>,
) -> Element {
    let name = filename.clone();
    let oid = head.clone();
    let detail = use_resource(move || {
        let client = client.clone();
        let name = name.clone();
        let oid = oid.clone();
        async move {
            client
                .forge_review(session, number, &oid, page, Some(&name))
                .await
        }
    });
    rsx! {match &*detail.read(){
        None=>rsx!{p{role:"status","Loading file changes…"}},Some(Err(e))=>rsx!{p{role:"alert","{e}"}},
        Some(Ok(row))=>if let Some(text)=row.files.first().and_then(|f|f.patch.clone()){rsx!{PatchReview{path:filename,scope:format!("#{number} {head}"),patch:text,oncontext}}}else{rsx!{p{"Patch unavailable from the host."}}}
    }}
}
