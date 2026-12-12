use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Principal, Profile, PutCredential, Revision};
use gatehouse_wire::HarnessKind;

use super::scope::{SecretDraft, SecretKind};

#[component]
pub(crate) fn SecretForm(
    client: Client,
    principal: Principal,
    existing: Option<CredentialRecord>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let mut draft = SecretDraft::new(existing.as_ref());
    if existing.is_none()
        && let Some(pending) = &drafts.peek().workspace_secret
    {
        draft.kind = SecretKind::Git;
        draft.repository.clone_from(&pending.repository);
        draft.profiles.clone_from(&pending.profiles);
        draft.git_kind = if pending.repository.starts_with("ssh://") {
            gatehouse_wire::GitCredentialKind::SshKey
        } else {
            gatehouse_wire::GitCredentialKind::HttpsToken
        };
    }
    let original = use_signal(|| draft.clone());
    let mut value = use_signal(|| draft);
    let original_source = use_signal(|| {
        existing
            .as_ref()
            .and_then(|r| r.source.clone())
            .unwrap_or_default()
    });
    let source = use_signal(|| original_source.peek().clone());
    let mut secret = use_signal(String::new);
    let username = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let api = client.clone();
    let mut profiles = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let is_existing = existing.is_some();
    let submit_client = client.clone();
    rsx! {
        form {onsubmit:move |event|{event.prevent_default();if busy(){return;}let metadata=match value().metadata(&principal,existing.as_ref()){Ok(metadata)=>metadata,Err(error)=>{message.set(error);return;}};let binding = if value.read().server_owned && !source().is_empty() {Some(source())} else {None};let source_changed = binding.as_deref().unwrap_or_default()!=original_source();if binding.is_none()&&(!is_existing||source_changed)&&secret().is_empty(){message.set("Enter the secret value.".into());return;}
            let saved_id=metadata.id.clone();let expected_revision=existing.as_ref().map(|record|record.revision);let mut plaintext=std::mem::take(&mut *secret.write());if value.read().kind==SecretKind::Git&&binding.is_none()&&!plaintext.is_empty(){plaintext=match super::git_fields::encode(value.read().git_kind,username(),plaintext){Ok(encoded)=>encoded,Err(error)=>{message.set(error);return;}};}let api=submit_client.clone();busy.set(true);spawn(async move{let result=if plaintext.is_empty()&&!source_changed&&is_existing{api.update_credential_metadata(&Revision{expected_revision,value:metadata}).await}else{api.put_credential(&PutCredential{source:binding,expected_revision,metadata,value:plaintext}).await};busy.set(false);match result{Ok(_)=>{if let Some(pending)=&mut drafts.write().workspace_secret{pending.credential_id=Some(saved_id);}ondone.call(())},Err(error)=>message.set(error.to_string())}});},
            mochiba_webui_component_ui::FormTabs{id:"secret-kind",label:"Secret type",tabs:SecretKind::ALL.into_iter().map(|(kind,label)|(kind.id().into(),label.into())).collect(),selected:value.read().kind.id(),disabled:busy()||is_existing,onchange:move |id|{if let Some((kind,_))=SecretKind::ALL.iter().find(|(kind,_)|kind.id()==id){value.write().kind = *kind;}}}
            fieldset {class:"management-fields full",disabled:busy(),
                label {class:"full","Name",input{aria_label:"Secret name",required:true,maxlength:256,value:value.read().label.clone(),oninput:move |e|value.write().label=e.value()}}
                if principal.is_admin && value.read().server_owned {
                    mochiba_webui_settings_core::secret_source::SecretSourcePicker {client:client.clone(),source,secret}
                }
                if value.read().kind == SecretKind::Git { super::git_fields::GitFields{value,secret,username,existing:is_existing,external:value.read().server_owned && !source().is_empty()} }else{
                if !value.read().server_owned || source().is_empty() {label {class:"full",if is_existing{"Replace value (optional)"}else{match value.read().kind{SecretKind::EgressProxy=>"Egress proxy secret value",SecretKind::McpServer=>"MCP credential token or secret",SecretKind::GitHosting=>"Git hosting API or push token",SecretKind::Notification=>"Notification token or signing secret",SecretKind::Registry=>"Registry password or token",SecretKind::Asset=>"Asset access token",SecretKind::Tunnel=>"Tunnel credential",SecretKind::Observer=>"Observer access token",SecretKind::Environment|SecretKind::Git=>"Secret value"}},input{r#type:"password",required:!is_existing,autocomplete:"new-password",value:secret(),oninput:move |e|secret.set(e.value())}}}
                if value.read().kind==SecretKind::Environment {
                    label {class:"full","Environment variable",input{aria_label:"Secret environment variable",required:true,value:value.read().environment.clone(),placeholder:"DEPLOY_TOKEN",oninput:move |e|value.write().environment=e.value()}}
                } else if value.read().kind==SecretKind::EgressProxy {
                    super::egress_fields::EgressSecretFields { value }
                } else if value.read().kind==SecretKind::McpServer {
                    super::mcp_fields::McpSecretFields { client: client.clone(), value }
                } else {
                    label {class:"full",match value.read().kind{SecretKind::GitHosting=>"Host or repository scope",SecretKind::Notification=>"Notification destination ID",SecretKind::Registry=>"Registry host",SecretKind::Asset=>"Asset source ID",SecretKind::Tunnel=>"Tunnel service ID",_=>"Usage observer ID"},input{required:true,value:value.read().recipient.clone(),placeholder:match value.read().kind{SecretKind::GitHosting=>"forge:api.github.com or https://github.com/org/repo.git",SecretKind::Notification=>"ops-ntfy",SecretKind::Registry=>"registry.example.com",_=>"service-name"},oninput:move |e|value.write().recipient=e.value()}}
                    if value.read().kind == SecretKind::GitHosting {
                        p { class: "full muted", "Use forge:<host> for host-wide API/push access, or paste an exact HTTPS repository URL (hashed automatically)." }
                    } else if value.read().kind == SecretKind::Notification {
                        p { class: "full muted", "Must match the exact destination ID configured in My account -> Notifications." }
                    }
                    div {class:"full",mochiba_webui_settings_core::explain::InfoLink{concept:"secrets"}}
                }
                }
                if value.read().kind.is_harness_scoped() {div {class:"full",h3{"Allowed harnesses"},div{class:"choice-list",for harness in HarnessKind::ALL {label{class:"check choice-row",input{r#type:"checkbox",checked:value.read().harnesses.contains(&harness),onchange:move |e|{if e.checked(){value.write().harnesses.insert(harness);}else{value.write().harnesses.remove(&harness);}}},"{harness}"}}}}}
                if value.read().kind.is_profile_scoped() {div {class:"full",h3{"Allowed profiles"},match &*profiles.read_unchecked(){None=>rsx!{p{"Loading profiles…"}},Some(Err(error))=>rsx!{p{role:"alert","{error}"}button{r#type:"button",onclick:move |_|profiles.restart(),"Retry"}},Some(Ok(rows))=>rsx!{div{class:"choice-list",for row in rows {label{class:"check choice-row",input{r#type:"checkbox",value:"{row.value.id}",aria_label:"Secret profile {row.value.id}",checked:value.read().profiles.contains(&row.value.id),disabled:!row.value.enabled&&!value.read().profiles.contains(&row.value.id),onchange:{let id=row.value.id;move |e|{if e.checked(){value.write().profiles.insert(id);}else{value.write().profiles.remove(&id);}}}},"{row.value.name}"}}for id in value.read().profiles.iter().filter(|id|!rows.iter().any(|row|row.value.id==**id)).copied().collect::<Vec<_>>(){label{class:"check choice-row",input{r#type:"checkbox",checked:true,onchange:move |_|{value.write().profiles.remove(&id);}},"Unavailable profile · remove access"}}}}}}}
                if principal.is_admin&&!is_existing {label{class:"check choice-row full",input{r#type:"checkbox",checked:value.read().server_owned,onchange:move |e|value.write().server_owned=e.checked()},"Shareable"}p{class:"full muted","Owned by the server; user and team grants control access."}}
            }
            div{class:"full settings-actions",button{r#type:"submit",class:"primary",disabled:busy(),"Save secret"}mochiba_webui_settings_core::shared::CancelEdit{dirty:value()!=original()||!secret().is_empty()||source()!=original_source(),disabled:busy(),oncancel}}
            mochiba_webui_settings_core::shared::Notice{message:message()}
        }
    }
}
