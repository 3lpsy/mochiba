use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, ChildTarget, Client, DelegateTask, Machine, Profile, RestoreScope, WorkerTemplate,
};
use gatehouse_wire::{ProfileId, RequestId, SessionId};
use mochiba_webui_provider_workbench::WorkerTarget;

/// Restricts on-demand worker templates to the source session's profile.
pub(super) fn profile_templates(
    templates: Vec<WorkerTemplate>,
    profile_id: ProfileId,
) -> Vec<WorkerTemplate> {
    templates
        .into_iter()
        .filter(|template| template.profile_id == profile_id)
        .collect()
}

#[component]
pub fn DelegateForm(
    client: Client,
    session: SessionId,
    sequence: u64,
    oncancel: EventHandler<()>,
) -> Element {
    let mut prompt = use_signal(String::new);
    let mut files = use_signal(|| false);
    let mut review = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut notice = use_signal(String::new);
    let mut targets = use_signal(|| vec![(RequestId::new(), None::<ChildTarget>)]);
    let mut request_id = use_signal(RequestId::new);
    let api = client.clone();
    let data = use_resource(move || {
        let api = api.clone();
        async move {
            let record = api.session(session).await?.value;
            let conversation = api.conversation(session).await?;
            let source = conversation
                .children
                .into_iter()
                .find(|child| child.session_id == session)
                .ok_or(ApiError::NotFound)?;
            let profile = api
                .catalog_all::<Profile>("profiles")
                .await?
                .into_iter()
                .find(|row| row.value.id == record.start.request.profile_id)
                .ok_or(ApiError::NotFound)?
                .value;
            let workers = api
                .catalog_all::<Machine>("machines")
                .await?
                .into_iter()
                .map(|row| row.value)
                .filter(|row| row.profile_id == profile.id && !row.is_revoked && !row.is_draining)
                .collect::<Vec<_>>();
            let templates =
                profile_templates(api.worker_templates().await.unwrap_or_default(), profile.id);
            let initial = workers
                .iter()
                .find(|w| w.id == record.machine_id)
                .or_else(|| workers.first())
                .map(|w| WorkerTarget::Registered(w.id.clone()))
                .or_else(|| {
                    templates
                        .first()
                        .map(|t| WorkerTarget::OnDemand(t.id.clone()))
                });
            let checkpoint = api
                .checkpoints(session, sequence.saturating_sub(1))
                .await?
                .items
                .into_iter()
                .find(|row| row.sequence == sequence)
                .ok_or(ApiError::NotFound)?;
            Ok::<_, ApiError>((
                profile,
                source.target,
                workers,
                templates,
                initial,
                checkpoint,
                record.owner_id,
            ))
        }
    });
    let read = data.read();
    let Some(result) = read.as_ref() else {
        return rsx! {p{role:"status","Loading agent targets…"}};
    };
    let (profile, original, workers, templates, initial, checkpoint, owner) = match result {
        Ok(result) => result,
        Err(e) => return rsx! {p{role:"alert","Could not load agent targets. {e}"}},
    };
    let submit = client.clone();
    rsx! {form{class:"checkpoint-form",onsubmit:move |e|{
        e.prevent_default();let Some(selected)=targets().into_iter().map(|(_,v)|v).collect::<Option<Vec<_>>>() else{return;};if busy(){return;}
        busy.set(true);error.set(String::new());let api=submit.clone();
        let request=DelegateTask{id:request_id(),sequence,prompt:prompt(),is_review:review(),scope:if files(){RestoreScope::ConversationAndFiles}else{RestoreScope::Conversation},targets:selected};
        spawn(async move{match api.delegate_task(session,&request).await{Ok(_)=>{notice.set("Task queued. Follow progress in Delegated tasks.".into());request_id.set(RequestId::new());prompt.set(String::new());},Err(e)=>error.set(format!("Could not delegate the task. {e}"))}busy.set(false);});
    },
        label{"Task" textarea{required:true,maxlength:8192,value:prompt,oninput:move |e|prompt.set(e.value())}}
        for (id,_) in targets(){
            div{key:"{id}",class:"run-target",
                super::picker::TargetPicker{client:client.clone(),profile:profile.clone(),original:original.clone(),owner:*owner,workers:workers.clone(),templates:templates.clone(),initial_target:initial.clone(),onchange:move |next|{if let Some((_,v))=targets.write().iter_mut().find(|(key,_)|*key==id){*v=next;}}}
                if targets.read().len()>1{button{r#type:"button",onclick:move |_|targets.write().retain(|(key,_)|*key!=id),"Remove target"}}
            }
        }
        if targets.read().len()<4{button{r#type:"button",onclick:move |_|targets.write().push((RequestId::new(),None)),"Add another model"}}
        label{input{r#type:"checkbox",checked:review(),onchange:move |e|review.set(e.checked())}"Use reviewer approvals"}
        if checkpoint.has_workspace_changeset{label{input{r#type:"checkbox",checked:files(),onchange:move |e|files.set(e.checked())}"Include workspace files"}}
        div{class:"toolbar",button{r#type:"submit",disabled:busy()||targets.read().iter().any(|(_,v)|v.is_none())||prompt().trim().is_empty(),"Delegate task"}
        button{r#type:"button",disabled:busy(),onclick:move |_|oncancel.call(()),"Close"}}
        if !error().is_empty(){p{class:"error",role:"alert","{error}"}}
        if !notice().is_empty(){p{role:"status","{notice}"}}
    }}
}
