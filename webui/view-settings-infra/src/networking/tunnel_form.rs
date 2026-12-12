use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Revision, Versioned};
use gatehouse_wire::{RequestId, ServiceProtocol, TunnelDefinition, TunnelRoute};
#[component]
pub fn TunnelForm(
    client: Client,
    existing: Option<Versioned<TunnelDefinition>>,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let initial = existing.as_ref().map_or_else(
        || TunnelDefinition {
            id: RequestId::new().to_string(),
            label: String::new(),
            enabled: true,
            host: String::new(),
            port: 22,
            protocol: ServiceProtocol::Tcp,
            route: TunnelRoute::Orchestrator,
            policy_id: String::new(),
            policy_revision: 0,
            allowed_profiles: std::collections::BTreeSet::default(),
        },
        |row| row.value.clone(),
    );
    let original = initial.clone();
    let mut value = use_signal(|| initial);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let revision = existing.map(|row| row.revision);
    let api = client.clone();
    let mut choices = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.network_policies().await?,
                mochiba_webui_settings_core::shared::catalog::<gatehouse_webui_api::Profile>(
                    &api, "profiles",
                )
                .await?,
            ))
        }
    });
    rsx! {h2{if revision.is_some(){"Edit tunnel"}else{"New tunnel"}}p{"A fixed service destination and acquisition route. Runtime clients cannot change its host or port."}
    form{class:"settings-form network-form",onsubmit:move |event|{event.prevent_default();if busy(){return;}let mut next=value();next.label=next.label.trim().into();next.host=next.host.trim().to_lowercase();if next.label.is_empty()||next.host.is_empty()||next.port==0||next.policy_id.is_empty()||next.allowed_profiles.is_empty(){error.set("Enter a name, host and port, then choose a policy and allowed profiles.".into());return;}let api=client.clone();busy.set(true);spawn(async move{match api.put_tunnel(&Revision{expected_revision:revision,value:next}).await{Ok(row)=>ondone.call(row.value.id),Err(failure)=>error.set(failure.to_string())}busy.set(false);});},
    fieldset{class:"full network-fields",disabled:busy(),label{class:"full","Name" input{aria_label:"Tunnel name",value:value().label,maxlength:128,required:true,oninput:move |event|value.write().label=event.value()}}
    div{class:"fields-grid",label{"Host" input{aria_label:"Tunnel host",value:value().host,placeholder:"git.internal.example",oninput:move |event|value.write().host=event.value()}}label{"Port" input{aria_label:"Tunnel port",r#type:"number",min:1,max:65535,value:value().port,oninput:move |event|value.write().port=event.value().parse().unwrap_or(0)}}}
    label{"Protocol" select{aria_label:"Tunnel protocol",value:super::model::protocol_name(value().protocol),onchange:move |event|value.write().protocol=super::model::protocol(&event.value()),for id in ["tcp","https","http"]{option{value:id,selected:super::model::protocol_name(value().protocol)==id,"{id}"}}}}
    label{"Connect through" select{value:if value().route==TunnelRoute::Orchestrator{"orchestrator"}else{"gatehouse"},onchange:move |event|value.write().route=if event.value()=="gatehouse"{TunnelRoute::Gatehouse}else{TunnelRoute::Orchestrator},option{value:"orchestrator",selected:value().route==TunnelRoute::Orchestrator,"Orchestrator"}option{value:"gatehouse",selected:value().route==TunnelRoute::Gatehouse,"Gatehouse relay"}}}
    match &*choices.read_unchecked(){None=>rsx!{p{role:"status","Loading policies and profiles…"}},Some(Err(failure))=>rsx!{p{role:"alert","{failure}"}button{r#type:"button",onclick:move |_|choices.restart(),"Retry"}},Some(Ok((policies,profiles)))=>rsx!{
    label{"Network policy" select{aria_label:"Tunnel policy",value:format!("{}:{}",value().policy_id,value().policy_revision),onchange:{let policies=policies.clone();move |event|{if let Some(row)=policies.iter().find(|row|format!("{}:{}",row.value.id,row.revision)==event.value()){value.write().policy_id.clone_from(&row.value.id);value.write().policy_revision=row.revision;}}},option{value:"",disabled:true,"Choose a policy"}
    for policy in policies.iter().filter(|row|row.value.enabled){option{value:format!("{}:{}",policy.value.id,policy.revision),selected:value().policy_id==policy.value.id&&value().policy_revision==policy.revision,"{policy.value.label} · {super::model::mode_label(policy.value.mode)} · revision {policy.revision}"}}
    if !value().policy_id.is_empty()&&!policies.iter().any(|row|row.value.enabled&&row.value.id==value().policy_id&&row.revision==value().policy_revision){option{value:format!("{}:{}",value().policy_id,value().policy_revision),selected:true,disabled:true,"Current policy revision unavailable"}}
    }}
    fieldset{legend{"Allowed profiles"}div{class:"choice-list",for profile in profiles{label{class:"check",input{r#type:"checkbox",value:profile.value.id.to_string(),checked:value().allowed_profiles.contains(&profile.value.id),onchange:{let id=profile.value.id;move |event:FormEvent|{if event.checked(){value.write().allowed_profiles.insert(id);}else{value.write().allowed_profiles.remove(&id);}}}},"{profile.value.name}"}}
    for id in value().allowed_profiles.iter().filter(|id|!profiles.iter().any(|row|row.value.id==**id)){label{class:"check",input{r#type:"checkbox",checked:true,onchange:{let id=*id;move |_|{value.write().allowed_profiles.remove(&id);}}},"Unavailable profile · remove access"}}
    }}
    }}
    label{class:"check",input{r#type:"checkbox",checked:value().enabled,onchange:move |event|value.write().enabled=event.checked()},"Enabled"}}
    p{class:"full settings-notice","Enforced on orchestrators advertising service tunnel support or relayed through Gatehouse. Sessions fail closed if no compatible runtime is available."}
    mochiba_webui_settings_core::shared::Notice{message:error()}
    div{class:"settings-actions full",mochiba_webui_settings_core::shared::CancelEdit{dirty:value()!=original,disabled:busy(),oncancel}button{r#type:"submit",class:"primary",disabled:busy()||!matches!(&*choices.read_unchecked(),Some(Ok(_))),if busy(){"Saving…"}else{"Save tunnel"}}}
    }}
}
