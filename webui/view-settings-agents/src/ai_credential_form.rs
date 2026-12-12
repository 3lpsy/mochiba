use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile, PutCredential};
use gatehouse_wire::{AiCredentialKind, CredentialOwner, ProfileId};
use mochiba_webui_settings_core::ai_credential_scope as scope;

#[component]
pub(crate) fn AiCredentialForm(
    client: Client,
    principal: Principal,
    #[props(default)] initial_provider: String,
    #[props(default)] initial_profiles: Vec<ProfileId>,
    #[props(default = false)] initial_server_owned: bool,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut name = use_signal(String::new);
    let mut provider = use_signal(|| initial_provider);
    let mut source = use_signal(String::new);
    let mut secret = use_signal(String::new);
    let mut profiles = use_signal(|| {
        initial_profiles
            .into_iter()
            .collect::<std::collections::BTreeSet<ProfileId>>()
    });
    let mut server_owned = use_signal(|| initial_server_owned && principal.is_admin);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let api = client.clone();
    let mut catalogs = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.providers().await?,
                api.catalog_all::<Profile>("profiles").await?,
            ))
        }
    });
    let selected = catalogs
        .read_unchecked()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|(items, _)| {
            items
                .iter()
                .find(|row| row.value.id == provider())
                .map(|row| row.value.clone())
        });
    let kind = selected.as_ref().and_then(scope::kind);
    let native = matches!(
        kind,
        Some(AiCredentialKind::ClaudeSubscription | AiCredentialKind::CodexSubscription)
    );
    let is_bedrock = kind == Some(AiCredentialKind::Bedrock);
    let compatible_harnesses = selected.as_ref().map(scope::harnesses).unwrap_or_default();
    let selected_submit = selected.clone();
    let submit_client = client.clone();
    rsx! {
        form{class:"ai-credential-form",onsubmit:move|event|{
            event.prevent_default();if busy(){return;}
            let Some(selected)=selected_submit.as_ref().filter(|provider|provider.enabled)else{error.set("Choose an enabled provider.".into());return;};
            let binding = (server_owned() && !source().is_empty()).then(&*source);
            if name().trim().is_empty() || profiles.read().is_empty() {error.set("Enter a name and choose at least one allowed profile.".into());return;}
            if binding.is_none() && secret().is_empty() {error.set("Enter a credential value.".into());return;}
            let Some(metadata)=scope::metadata(selected,name(),if server_owned(){CredentialOwner::Server}else{CredentialOwner::User(principal.actor_id)},profiles().into_iter().collect())else{error.set("This provider does not support credential setup yet.".into());return;};
            let id=metadata.id.clone();let api=submit_client.clone();busy.set(true);error.set(String::new());
            let request=PutCredential{source:binding,expected_revision:None,metadata,value:std::mem::take(&mut *secret.write())};
            spawn(async move{match api.put_credential(&request).await{Ok(_)=>ondone.call(id),Err(failure)=>error.set(failure.to_string())}busy.set(false);});
        },
            fieldset{class:"management-fields full",disabled:busy(),
                label{"Name" input{aria_label:"AI credential name",required:true,maxlength:128,value:name(),oninput:move|e|name.set(e.value())}}
                label{"Provider" select{aria_label:"AI credential provider",required:true,value:provider(),onchange:move|e|{if provider()!=e.value(){profiles.write().clear();}provider.set(e.value());secret.set(String::new());},
                    option{value:"",selected:provider().is_empty(),"Choose provider"}
                    if let Some(Ok((items,_)))=catalogs.read_unchecked().as_ref(){for row in items.iter().filter(|row|scope::kind(&row.value).is_some()){
                        option{value:row.value.id.clone(),selected:provider()==row.value.id,disabled:!row.value.enabled,"{row.value.label}"}
                    }}
                }}
                label{"Authentication type" input{aria_label:"AI authentication type",readonly:true,value:kind.map_or("Choose a provider first",scope::label)}}
                if server_owned(){mochiba_webui_settings_core::secret_source::SecretSourcePicker{client:client.clone(),source,secret}}
                if source().is_empty(){
                label{if native{"Login JSON"}else if is_bedrock{"Bedrock bearer token or AWS credentials JSON"}else{"Secret value"}input{aria_label:"AI credential value",r#type:"password",required:true,autocomplete:"new-password",value:secret(),oninput:move|e|secret.set(e.value())}}
                if is_bedrock{
                    p{class:"full muted","Enter a Bedrock bearer token or JSON with access_key_id, secret_access_key, and optional session_token. Only the Claude harness receives these AWS variables."}
                }
                if native{
                    label{class:"full","Import login file" input{r#type:"file",accept:"application/json,.json",onchange:move|e|{
                        if let Some(file)=e.files().into_iter().next(){if file.size()>65536{error.set("Choose an auth file up to 64 KiB.".into());return;}busy.set(true);spawn(async move{match file.read_bytes().await{Ok(bytes)=>match String::from_utf8(bytes.to_vec()){Ok(value)if serde_json::from_str::<serde_json::Value>(&value).is_ok()=>secret.set(value),_=>error.set("Choose a UTF-8 JSON login file.".into())},Err(_)=>error.set("Could not read the login file.".into())}busy.set(false);});}
                    }}}
                    p{class:"full muted",if kind==Some(AiCredentialKind::ClaudeSubscription){"Use Claude .credentials.json. Only the Claude harness receives this login."}else{"Use Codex auth.json. Only the Codex harness receives this login."}}
                }
                }
                if let Some(selected)=selected{p{class:"full muted","Compatible harnesses: " for harness in scope::harnesses(&selected){span{"{harness:?} "}}}}
                fieldset{class:"full",legend{"Allowed profiles"}
                    if let Some(Ok((_,items)))=catalogs.read_unchecked().as_ref(){for row in items.iter().filter(|row|row.value.enabled&&compatible_harnesses.iter().any(|harness|row.value.harnesses.contains(harness))){label{class:"check choice-row",input{r#type:"checkbox",value:row.id.clone(),checked:profiles.read().contains(&row.value.id),onchange:{let id=row.value.id;move|e|{if e.checked(){profiles.write().insert(id);}else{profiles.write().remove(&id);}}}}"{row.value.name}"}}}
                }
                if principal.is_admin{label{class:"check full",input{r#type:"checkbox",checked:server_owned(),onchange:move|e|{server_owned.set(e.checked());source.set(String::new());}}"Shareable, access through grants"}}
            }
            match &*catalogs.read_unchecked(){Some(Err(failure))=>rsx!{p{role:"alert","{failure}"}button{r#type:"button",onclick:move |_|catalogs.restart(),"Retry configuration"}},None=>rsx!{p{"Loading configuration…"}},_=>rsx!{}}
            div{class:"full settings-actions",button{r#type:"submit",class:"primary",disabled:busy()||kind.is_none(),"Save AI credential"}mochiba_webui_settings_core::shared::CancelEdit{dirty:!source().is_empty()||!name().is_empty()||!secret().is_empty()||!profiles.read().is_empty(),disabled:busy(),oncancel}}
            mochiba_webui_settings_core::shared::Notice{message:error()}
        }
    }
}
