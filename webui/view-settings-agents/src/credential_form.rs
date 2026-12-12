use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Principal, PutCredential};
use gatehouse_wire::CredentialPurpose;

#[component]
pub(crate) fn CredentialForm(
    client: Client,
    principal: Principal,
    existing: Option<CredentialRecord>,
    #[props(default = false)] general_secrets: bool,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    if general_secrets {
        return rsx! {crate::secrets::SecretForm {client,principal,existing,ondone,oncancel}};
    }
    let Some(record) = existing else {
        return rsx! {crate::ai_credential_form::AiCredentialForm {client,principal,ondone:move |_|ondone.call(()),oncancel}};
    };
    let is_auth_file = record
        .metadata
        .allowed_deliveries
        .iter()
        .any(|delivery| delivery.purpose == CredentialPurpose::HarnessAuthFile);
    let is_shared =
        principal.is_admin && record.metadata.owner == gatehouse_wire::CredentialOwner::Server;
    let original_source = record.source.clone().unwrap_or_default();
    let source = use_signal(|| original_source.clone());
    let submit_client = client.clone();
    let mut secret = use_signal(String::new);
    let mut pending = use_signal(|| false);
    let mut message = use_signal(String::new);
    rsx! {
        form {onsubmit:move |event|{event.prevent_default();if pending(){return;}
            let binding=(is_shared && !source().is_empty()).then(&*source);if binding.is_none() && secret().is_empty(){message.set("Enter a replacement value.".into());return;}let request=PutCredential{source:binding,expected_revision:Some(record.revision),metadata:record.metadata.clone(),value:std::mem::take(&mut *secret.write())};let api=submit_client.clone();pending.set(true);spawn(async move{match api.put_credential(&request).await{Ok(_)=>ondone.call(()),Err(error)=>message.set(error.to_string())}pending.set(false);});},
            fieldset {class:"management-fields full",disabled:pending(),
                if is_shared{mochiba_webui_settings_core::secret_source::SecretSourcePicker{client,source,secret}}
                if source().is_empty(){
                label {class:"full","Replacement value",input{r#type:"password",required:true,value:secret(),autocomplete:"new-password",oninput:move |event|secret.set(event.value())}}
                if is_auth_file {
                    label {class:"full","Import auth JSON",input{r#type:"file",accept:"application/json,.json",onchange:move |event|{if let Some(file)=event.files().into_iter().next(){if file.size()>65536{message.set("Choose an auth file up to 64 KiB.".into());return;}pending.set(true);spawn(async move{match file.read_bytes().await{Ok(bytes)=>match String::from_utf8(bytes.to_vec()){Ok(value)if serde_json::from_str::<serde_json::Value>(&value).is_ok()=>secret.set(value),_=>message.set("Choose a UTF-8 JSON auth file.".into())},Err(_)=>message.set("Could not read the auth file.".into())}pending.set(false);});}}}}
                }
                }
            }
            div {class:"full settings-actions",button{r#type:"submit",class:"primary",disabled:pending() || (!source().is_empty() && source()==original_source),if source().is_empty(){"Replace value"}else{"Save source"}}mochiba_webui_settings_core::shared::CancelEdit{dirty:!secret().is_empty() || source()!=original_source,disabled:pending(),oncancel}}
            mochiba_webui_settings_core::shared::Notice{message:message()}
        }
    }
}
