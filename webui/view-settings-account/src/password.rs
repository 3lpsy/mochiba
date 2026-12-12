use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use gatehouse_wire::ActorId;
use mochiba_webui_settings_core::shared::Notice;
#[component]
pub(crate) fn Password(client: Client, principal: Principal) -> Element {
    rsx! {h2{"Password"}PasswordForm{client,actor_id:principal.actor_id,is_personal:true}}
}
#[component]
pub(crate) fn ResetPassword(client: Client, actor_id: ActorId, is_personal: bool) -> Element {
    rsx! {PasswordForm{client,actor_id,is_personal}}
}
#[component]
fn PasswordForm(client: Client, actor_id: ActorId, is_personal: bool) -> Element {
    let mut current = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut confirmation = use_signal(String::new);
    let mut pending = use_signal(|| false);
    let mut changed = use_signal(|| false);
    let mut message = use_signal(String::new);
    rsx! {p{"Changing a password signs out existing browser sessions and revokes existing API tokens."}
            if !changed(){form{onsubmit:move|event|{event.prevent_default();if pending(){return;}
    if new_password()!=confirmation(){message.set("New passwords do not match.".into());return;}
    if !(12..=1024).contains(&new_password().len()){message.set("Use a password of 12 to 1024 bytes.".into());return;}let old=std::mem::take(&mut *current.write());let password=std::mem::take(&mut *new_password.write());confirmation.set(String::new());let client=client.clone();pending.set(true);spawn(async move{let request=serde_json::json!({"current_password":if old.is_empty(){None}else{Some(old)},"new_password":password});let result=client.post::<serde_json::Value>(&format!("/api/v1/users/{actor_id}/password"),&request).await;pending.set(false);match result{Ok(value)=>{changed.set(true);message.set(if value["requires_login"]==true{"Password changed. Sign in again with your new password."}else{"Password reset. The user's existing tokens and browser sessions have been revoked."}.into());},Err(gatehouse_webui_api::ApiError::Forbidden)=>message.set("Check the current password and your access, then wait a moment before retrying. Accounts without a local password require an administrator reset.".into()),Err(error)=>message.set(error.to_string())}});},
                if is_personal{label{"Current password" input{r#type:"password",autocomplete:"current-password",maxlength:1024,required:true,value:current(),oninput:move|e|current.set(e.value())}}}
                label{"New password" input{r#type:"password",autocomplete:"new-password",required:true,minlength:12,maxlength:1024,value:new_password(),oninput:move|e|new_password.set(e.value())}}
                label{"Confirm new password" input{r#type:"password",autocomplete:"new-password",maxlength:1024,required:true,value:confirmation(),oninput:move|e|confirmation.set(e.value())}}
                button{r#type:"submit",disabled:pending(),if is_personal{"Change password"}else{"Reset password"}}
            }}
            Notice{message:message()}
            if changed()&&is_personal{a{href:"/","Sign in again"}}
        }
}
