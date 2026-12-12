use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile, ProviderAccount, Revision, Versioned};
use gatehouse_wire::CredentialOwner;
#[component]
pub(crate) fn AccountForm(
    client: Client,
    principal: Principal,
    record: Versioned<ProviderAccount>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let key = if record.revision == 0 {
        "new".into()
    } else {
        record.value.id.clone()
    };
    let cached = drafts.peek().accounts.get(&key).cloned();
    let initial = use_hook(move || {
        cached.unwrap_or_else(
            || mochiba_webui_settings_core::management_drafts::AccountDraft {
                baseline: record.value.clone(),
                record,
            },
        )
    });
    let record = initial.record;
    let baseline = initial.baseline;
    let original = record.value.clone();
    let mut value = use_signal(move || original);
    let cache_key = key.clone();
    let source = record.clone();
    let comparison = baseline.clone();
    use_effect(move || {
        let mut record = source.clone();
        record.value = value();
        drafts.write().accounts.insert(
            cache_key.clone(),
            mochiba_webui_settings_core::management_drafts::AccountDraft {
                record,
                baseline: comparison.clone(),
            },
        );
    });
    let cancel_key = key.clone();
    let is_dirty = value() != baseline;
    let source_credential = record.value.credential_id.clone();
    let source_provider = record.value.provider_id.clone();
    let api = client.clone();
    let mut catalogs = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.providers().await?,
                api.credentials().await?,
                api.catalog_all::<Profile>("profiles").await?,
            ))
        }
    });
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let provider_key = key.clone();
    let credential_key = key.clone();
    rsx! {form{onsubmit:move |e|{e.prevent_default();if busy(){return;}
        if value.read().allowed_profiles.is_empty(){error.set("Select at least one profile.".into());return;}let api=client.clone();let request=value();let save_key=key.clone();busy.set(true);spawn(async move{match api.put_provider_account(&Revision{expected_revision:(record.revision>0).then_some(record.revision),value:request}).await{Ok(_)=>{drafts.write().accounts.remove(&save_key);ondone.call(());},Err(e)=>error.set(e.to_string())}busy.set(false);});},
        fieldset{class:"management-fields full",disabled:busy(),
        label{"Account name" input{aria_label:"Account name",required:true,value:value.read().label.clone(),oninput:move |e|value.write().label=e.value()}}

        match &*catalogs.read_unchecked(){None=>rsx!{p{"Loading configuration…"}},Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{r#type:"button",onclick:move |_|catalogs.restart(),"Retry configuration"}},Some(Ok((providers,credentials,profiles)))=>rsx!{
            if providers.is_empty(){p{class:"full settings-empty","No providers are available. An administrator can add one in Providers."}}
            label{"Provider" select{aria_label:"Account provider",required:true,value:value.read().provider_id.clone(),onchange:move |e|{value.write().provider_id=e.value();value.write().credential_id.clear();},option{value:"",selected:value.read().provider_id.is_empty(),"Choose provider"}if !value.read().provider_id.is_empty()&&!providers.iter().any(|row|row.value.id==value.read().provider_id){option{value:value.read().provider_id.clone(),selected:true,disabled:true,"Saved provider unavailable"}}for row in providers{option{key:"{row.value.id}",value:row.value.id.clone(),selected:row.value.id==value.read().provider_id,disabled:!row.value.enabled,"{row.value.label}" if !row.value.enabled{" (disabled)"}}}}}
            label{"AI credential" select{aria_label:"Account credential",required:true,value:value.read().credential_id.clone(),onchange:move |e|value.write().credential_id=e.value(),option{value:"",selected:value.read().credential_id.is_empty(),"Choose AI credential"}if !value.read().credential_id.is_empty()&&!credentials.iter().any(|row|row.metadata.id==value.read().credential_id&&providers.iter().find(|p|p.value.id==value.read().provider_id).is_some_and(|p|super::account_scope::is_compatible(&row.metadata,&value.read().owner,&p.value,&source_credential,&source_provider))){option{value:value.read().credential_id.clone(),selected:true,disabled:true,"Saved AI credential unavailable or incompatible"}}for row in credentials.iter().filter(|r|providers.iter().find(|p|p.value.id==value.read().provider_id).is_some_and(|p|super::account_scope::is_compatible(&r.metadata,&value.read().owner,&p.value,&source_credential,&source_provider))){option{key:"{row.metadata.id}",value:row.metadata.id.clone(),selected:row.metadata.id==value.read().credential_id,disabled:!row.metadata.is_active,"{row.metadata.label}"}}}}
            fieldset{class:"full",legend{"Allowed profiles"}for row in profiles{label{class:"check",input{r#type:"checkbox",value:row.value.id.to_string(),checked:value.read().allowed_profiles.contains(&row.value.id),onchange:{let id=row.value.id;move |e|{value.write().allowed_profiles.retain(|v|*v!=id);if e.checked(){value.write().allowed_profiles.push(id);}}}}"{row.value.name}"}}}
        }}
        if principal.is_admin&&record.revision==0{label{class:"full","Ownership" select{value:if matches!(value.read().owner,CredentialOwner::Server){"server"}else{"user"},onchange:move |e|{value.write().owner=if e.value()=="server"{CredentialOwner::Server}else{CredentialOwner::User(principal.actor_id)};value.write().credential_id.clear();},option{value:"user",selected:!matches!(value.read().owner,CredentialOwner::Server),"Personal"}option{value:"server",selected:matches!(value.read().owner,CredentialOwner::Server),"Shared, credential grants apply"}}}}
        div{class:"full settings-actions",
            if principal.is_admin {button{r#type:"button",onclick:move |_|{drafts.write().connection_return=Some(mochiba_webui_settings_core::management_drafts::ConnectionReturn{key:provider_key.clone(),kind:mochiba_webui_settings_core::management_drafts::ConnectionKind::Provider});if let Err(failure)=mochiba_webui_settings_core::navigation::navigate(&mochiba_webui_settings_core::navigation::Route::Record{page:"providers".into(),id:"new".into()}){error.set(failure);}},"Add provider"}}
            button{r#type:"button",disabled:value.read().provider_id.is_empty()||(!principal.is_admin&&matches!(value.read().owner,CredentialOwner::Server)),onclick:move |_|{drafts.write().connection_return=Some(mochiba_webui_settings_core::management_drafts::ConnectionReturn{key:credential_key.clone(),kind:mochiba_webui_settings_core::management_drafts::ConnectionKind::Credential});if let Err(failure)=mochiba_webui_settings_core::navigation::navigate(&mochiba_webui_settings_core::navigation::Route::Record{page:"credentials".into(),id:"new".into()}){error.set(failure);}},"Add AI credential"}
            button{r#type:"button",onclick:move |_|catalogs.restart(),"Refresh configuration"}
        }
        label{class:"check",input{r#type:"checkbox",checked:value.read().enabled,onchange:move |e|value.write().enabled=e.checked()}"Enabled"}
        }
        p{class:"full muted","Enabled means configured for use. The harness verifies authentication when a session starts."}
        div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save account"}mochiba_webui_settings_core::shared::CancelEdit{dirty:is_dirty,disabled:busy(),oncancel:move |()|{drafts.write().accounts.remove(&cancel_key);oncancel.call(());}}}
        if !error().is_empty(){p{role:"alert",class:"full error","{error}"}}
    }}
}
