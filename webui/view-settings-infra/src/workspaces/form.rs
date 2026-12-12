use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Revision, Versioned};
use gatehouse_workspace::Workspace;
#[component]
pub(super) fn WorkspaceForm(
    client: Client,
    principal: Principal,
    existing: Option<Versioned<Workspace>>,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let draft_key = existing
        .as_ref()
        .map_or_else(|| "new".to_owned(), |row| row.value.id.clone());
    let restored = drafts.peek().workspaces.get(&draft_key).cloned();
    let initial = restored.as_ref().map_or_else(
        || {
            existing.as_ref().map_or_else(
                || super::model::draft(principal.actor_id),
                |row| row.value.clone(),
            )
        },
        |draft| draft.value.clone(),
    );
    let mut original = use_signal(|| {
        restored
            .as_ref()
            .map_or_else(|| initial.clone(), |draft| draft.baseline.clone())
    });
    let mut value = use_signal(|| initial);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut conflict = use_signal(|| false);
    let mut revision = use_signal(|| {
        restored.as_ref().map_or_else(
            || existing.as_ref().map(|row| row.revision),
            |draft| draft.revision,
        )
    });
    let source_key = draft_key.clone();
    let save_key = draft_key.clone();
    let clear_key = draft_key.clone();
    use_effect(move || {
        drafts.write().workspaces.insert(
            draft_key.clone(),
            mochiba_webui_settings_core::management_drafts::WorkspaceDraft {
                value: value(),
                baseline: original(),
                revision: revision(),
            },
        );
    });
    let cancel = use_callback(move |()| {
        drafts.write().workspaces.remove(&clear_key);
        oncancel.call(());
    });
    let locked = existing.is_some();
    let api = client.clone();
    let admin = principal.is_admin;
    let mut options = use_resource(move || {
        let api = api.clone();
        async move { super::options::load(&api, admin).await }
    });
    let submit = client.clone();
    let reload = client.clone();
    rsx! {
    div{class:"settings-heading",h2{if locked{"Edit workspace"}else{"New workspace"}}}
    form{class:"settings-form workspace-form",onsubmit:move |event|{event.prevent_default();if busy(){return;}let mut next=value();next.label=next.label.trim().into();if let Err(message)=super::model::ensure_form(&next){error.set(message);return;}let api=submit.clone();let key=save_key.clone();busy.set(true);error.set(String::new());spawn(async move{match api.put_workspace(&Revision{expected_revision:revision(),value:next}).await{Ok(saved)=>{drafts.write().workspaces.remove(&key);ondone.call(saved.value.id);},Err(failure)=>{conflict.set(failure==gatehouse_webui_api::ApiError::Conflict);error.set(super::model::message(failure));}}busy.set(false);});},
    fieldset{class:"full workspace-fields",disabled:busy(),
    label{class:"full","Name" input{r#type:"text",maxlength:128,required:true,value:value().label,oninput:move |event|value.write().label=event.value()}}
    mochiba_webui_component_ui::FormTabs{id:"workspace-source",label:"Workspace source",tabs:vec![("git".into(),"Git repository".into()),("persistent".into(),"Persistent files".into()),("folder".into(),"Orchestrator folder".into()),("scratch".into(),"Scratch".into())],selected:super::model::kind(&value()),disabled:locked||busy(),onchange:move |kind:String|super::model::set_kind(&mut value.write(),&kind)}
    if locked{p{class:"full field-help","Source, placement, and file lifetime are fixed for this workspace. Create another workspace to change them."}}
    match &*options.read_unchecked(){
    None=>rsx!{p{role:"status",class:"full","Loading available profiles and orchestrators…"}},
    Some(Err(failure))=>rsx!{p{role:"alert",class:"full","Could not load workspace options: {failure}"}button{r#type:"button",onclick:move |_|options.restart(),"Retry options"}},
    Some(Ok(choices))=>rsx!{for warning in &choices.warnings{p{class:"full settings-notice","{warning}"}}super::source::SourceFields{value,options:choices.clone(),locked,draft_key:source_key.clone(),client:client.clone()}super::scope::ScopeFields{value,options:choices.clone(),principal:principal.clone()}super::transfer::TransferFields{value}},
    }
    label{class:"check full",input{r#type:"checkbox",checked:value().enabled,onchange:move |event|value.write().enabled=event.checked()}"Enabled"}
    }
    mochiba_webui_settings_core::shared::Notice{message:error()}
    if conflict(){button{r#type:"button",disabled:busy(),onclick:move |_|{let api=reload.clone();let id=value().id;busy.set(true);spawn(async move{match api.workspace(&id).await{Ok(saved)=>{revision.set(Some(saved.revision));original.set(saved.value.clone());value.set(saved.value);conflict.set(false);error.set("Loaded the current workspace. Review it before saving.".into());},Err(failure)=>error.set(super::model::message(failure))}busy.set(false);});},"Reload current workspace"}}
    div{class:"settings-actions full",mochiba_webui_settings_core::shared::CancelEdit{dirty:value()!=original(),disabled:busy(),oncancel:cancel}button{r#type:"submit",class:"primary",disabled:busy()||!matches!(&*options.read_unchecked(),Some(Ok(_)))||conflict(),if busy(){"Saving…"}else if locked{"Save workspace"}else{"Create workspace"}}}
    }
    }
}
