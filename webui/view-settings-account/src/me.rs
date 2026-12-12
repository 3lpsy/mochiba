use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile, Revision};
use gatehouse_wire::{ProfileId, UserPreferences};

#[component]
pub fn Me(
    client: Client,
    principal: Principal,
    tab: String,
    ontab: EventHandler<String>,
) -> Element {
    let api = client.clone();
    let mut account = use_resource(move || {
        let api = api.clone();
        async move { api.my_account().await }
    });
    let keyboard_tab = tab.clone();
    rsx! {
        h2 { "My account" }
        div { class:"settings-top-tabs", role:"tablist", aria_label:"My account",onkeydown:move |event:KeyboardEvent|{
                let next=match event.key(){Key::ArrowLeft|Key::ArrowRight=>Some(if keyboard_tab=="info"{"security"}else{"info"}),Key::Home=>Some("info"),Key::End=>Some("security"),_=>None};
                if let Some(next)=next{event.prevent_default();ontab.call(next.into());document::eval(&format!("setTimeout(()=>document.getElementById('me-tab-{next}')?.focus(),0)"));}
            },
            for (key,label) in [("info","Info"),("security","Security")] {
                button { r#type:"button", role:"tab", tabindex:if tab==key{0}else{-1}, id:"me-tab-{key}", aria_selected:tab==key, aria_controls:"me-panel", onclick:move |_|ontab.call(key.into()), "{label}" }
            }
        }
        div { id:"me-panel", role:"tabpanel", aria_labelledby:"me-tab-{tab}",
            if tab=="security" {
                match &*account.read_unchecked() {
                    Some(Ok(value)) if value.has_password && value.is_local_login_enabled => rsx!{crate::password::Password{client:client.clone(),principal:principal.clone()}},
                    Some(Ok(_)) => rsx!{h3{"Password"}p{"Local password sign-in is unavailable for this account. Your identity provider or administrator manages sign-in."}},
                    Some(Err(error)) => rsx!{p{role:"alert","{error}"}button{onclick:move |_|account.restart(),"Retry account"}},
                    None => rsx!{p{"Loading sign-in settings…"}},
                }
                crate::tokens::Tokens { client, principal }
            } else {
                match &*account.read_unchecked() {
                    Some(Ok(value)) => rsx!{
                        dl { class: "account-info",
                            div { dt { "Username" } dd { "{value.username}" } }
                            div { dt { "Role" } dd { if value.is_admin { "Administrator" } else { "Member" } } }
                        }
                        DefaultProfile { client:client.clone() }
                        a {
                            class: "account-appearance", href: "/settings/appearance",
                            onclick: move |event| {
                                if event.modifiers().is_empty() && mochiba_webui_settings_core::open_settings_page("appearance").is_ok() {
                                    event.prevent_default();
                                }
                            },
                            span { strong { "Appearance" } small { "Color scheme and theme colors" } }
                            span { aria_hidden: "true", "›" }
                        }
                        a {
                            class: "account-appearance", href: "/settings/keybindings",
                            onclick: move |event| {
                                if event.modifiers().is_empty() && mochiba_webui_settings_core::open_settings_page("keybindings").is_ok() {
                                    event.prevent_default();
                                }
                            },
                            span { strong { "Keybindings" } small { "Command palette and keyboard shortcuts" } }
                            span { aria_hidden: "true", "›" }
                        }
                        crate::notifications::Notifications { client: client.clone(), principal: principal.clone() }
                        crate::voice::VoiceSettings { client }
                    },
                    Some(Err(error)) => rsx!{p{role:"alert","{error}"}button{onclick:move |_|account.restart(),"Retry account"}},
                    None => rsx!{p{"Loading account…"}},
                }
            }
        }
    }
}

#[component]
fn DefaultProfile(client: Client) -> Element {
    let mut refreshing = use_signal(|| true);
    let api = client.clone();
    let mut setup = use_resource(move || {
        let api = api.clone();
        async move {
            let result = async {
                Ok::<_, gatehouse_webui_api::ApiError>((
                    api.my_preferences().await?,
                    api.catalog_all::<Profile>("profiles").await?,
                ))
            }
            .await;
            refreshing.set(false);
            result
        }
    });
    let mut selected = use_signal(String::new);
    let mut initialized = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut saved = use_signal(|| false);
    let mut busy = use_signal(|| false);
    use_effect(move || {
        if !initialized()
            && let Some(Ok((preferences, _))) = setup.read().as_ref()
        {
            selected.set(
                preferences
                    .value
                    .default_profile_id
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
            );
            initialized.set(true);
        }
    });
    match &*setup.read_unchecked() {
        None => rsx! {p{"Loading preferences…"}},
        Some(Err(failure)) => {
            rsx! {p{role:"alert","{failure}"}button{onclick:move |_|{refreshing.set(true);setup.restart();},"Retry preferences"}}
        }
        Some(Ok((preferences, profiles))) => {
            let revision = preferences.revision;
            let missing = !selected().is_empty()
                && !profiles
                    .iter()
                    .any(|row| row.value.enabled && row.id == selected());
            rsx! {form{class:"me-preferences",onsubmit:move |event|{
                event.prevent_default();if busy()||refreshing(){return;}saved.set(false);error.set(String::new());
                let profile=if selected().is_empty(){None}else if let Ok(id)=selected().parse::<ProfileId>(){Some(id)}else{error.set("Choose an available profile.".into());return;};
                let api=client.clone();busy.set(true);spawn(async move{match api.save_my_preferences(&Revision{expected_revision:revision,value:UserPreferences{default_profile_id:profile}}).await{Ok(_)=>{saved.set(true);refreshing.set(true);setup.restart();},Err(failure)=>error.set(failure.to_string())}busy.set(false);});
            },
                label{"Default profile" select{aria_label:"Default profile",disabled:busy()||refreshing(),value:selected(),onchange:move|event|{selected.set(event.value());saved.set(false);},
                    option{value:"",selected:selected().is_empty(),"First available profile"}
                    if missing{option{value:selected(),selected:true,disabled:true,"Saved profile unavailable"}}
                    for row in profiles.iter().filter(|row|row.value.enabled){option{value:row.id.clone(),selected:selected()==row.id,"{row.value.name}"}}
                }}
                div{class:"settings-actions",button{r#type:"submit",class:"primary",disabled:busy()||refreshing()||missing,"Save preferences"}if saved(){span{role:"status","Preferences saved"}}}
                p{class:"full muted","Used when you start a new session."}
                if preferences.is_default_unavailable{p{class:"full",role:"status","Your saved default is unavailable. New sessions use an available profile until you choose another."}}
                mochiba_webui_settings_core::shared::Notice{message:error()}
                if !error().is_empty(){div{class:"full",button{r#type:"button",disabled:busy(),onclick:move |_|{error.set(String::new());saved.set(false);refreshing.set(true);setup.restart();},"Reload preferences"}p{class:"muted","Your selection is kept. Reload before saving again if another tab changed your preferences."}}}
            }}
        }
    }
}
