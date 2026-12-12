use dioxus::prelude::*;
use gatehouse_webui_api::{Client, DuplicateProfile as DuplicateProfileRequest, Profile};
use gatehouse_wire::ProfileId;

#[component]
pub(crate) fn DuplicateProfile(
    client: Client,
    profile: Profile,
    revision: u64,
    oncreated: EventHandler<ProfileId>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let source_name = profile.name.clone();
    rsx! {
        button{onclick:move |_|{name.set(format!("{source_name} copy"));error.set(String::new());open.set(true);},"Duplicate profile"}
        if open(){div{class:"profile-duplicate-backdrop",div{class:"profile-duplicate-dialog",role:"dialog",aria_modal:"true",aria_labelledby:"duplicate-profile-title",onkeydown:move |event:KeyboardEvent|{
                if event.key()==Key::Escape&&!busy(){event.prevent_default();open.set(false);}
                if event.key()==Key::Tab{event.prevent_default();let step=if event.modifiers().contains(Modifiers::SHIFT){-1}else{1};document::eval(&format!("const root=document.querySelector('.profile-duplicate-dialog');const fields=[...root.querySelectorAll('input:not(:disabled),button:not(:disabled)')];fields[(fields.indexOf(document.activeElement)+{step}+fields.length)%fields.length]?.focus()"));}
            },
            h2{id:"duplicate-profile-title","Duplicate profile"}
            form{onsubmit:move |event|{event.prevent_default();if busy(){return;}let label=name().trim().to_owned();if label.is_empty()||label.len()>256{error.set("Enter a profile name up to 256 characters.".into());return;}
                let id=profile.id;let request=DuplicateProfileRequest{name:label,expected_revision:revision};let api=client.clone();busy.set(true);error.set(String::new());
                spawn(async move{match api.duplicate_profile(&id,&request).await{Ok(id)=>{open.set(false);oncreated.call(id);},Err(failure)=>error.set(match failure{gatehouse_webui_api::ApiError::Forbidden=>"You need permission to manage every credential linked to this profile before duplicating it.".to_owned(),gatehouse_webui_api::ApiError::Conflict=>"The source profile changed. Close this dialog and refresh the profile before retrying.".to_owned(),_=>format!("Could not duplicate this profile. {failure}")})}busy.set(false);});
            },label{class:"full","New profile name" input{aria_label:"Duplicate profile name",autofocus:true,required:true,maxlength:256,value:name(),disabled:busy(),oninput:move |event|name.set(event.value())}}
                if !error().is_empty(){p{class:"full",role:"alert","{error}"}}
                div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),if busy(){"Duplicating…"}else{"Create copy"}}button{r#type:"button",disabled:busy(),onclick:move |_|open.set(false),"Cancel"}}
            }
        }}}
    }
}
