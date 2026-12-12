use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile};
use gatehouse_wire::{NetworkAccess, RuntimeCapability};

/// Toggles `RuntimeCapability::NetworkIsolation` in `profile.runtime.required`.
pub(crate) fn set_network_isolation_required(profile: &mut Profile, is_required: bool) {
    if is_required {
        profile
            .runtime
            .required
            .insert(RuntimeCapability::NetworkIsolation);
    } else {
        profile
            .runtime
            .required
            .remove(&RuntimeCapability::NetworkIsolation);
    }
}

#[component]
pub fn NetworkBindings(client: Client, mut value: Signal<Profile>) -> Element {
    let api = client.clone();
    let mut options = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.network_policies().await?,
                api.tunnels().await?,
            ))
        }
    });
    let selected = match &value.read().runtime.network {
        NetworkAccess::Policy { id, revision } => Some((id.clone(), *revision)),
        _ => None,
    };
    let is_isolation_required = value
        .read()
        .runtime
        .required
        .contains(&RuntimeCapability::NetworkIsolation);
    rsx! {fieldset{class:"full",legend{"Named policy"}
    label{class:"check",input{r#type:"radio",name:"network-access",checked:selected.is_some(),onchange:move |_|value.write().runtime.network=NetworkAccess::Policy{id:String::new(),revision:0}},"Use a saved network policy"}
    label{class:"check",input{r#type:"checkbox",checked:is_isolation_required,onchange:move |event:FormEvent|set_network_isolation_required(&mut value.write(),event.checked())},"Require verified network isolation"}
    p{class:"field-help","Only orchestrators advertising verified host, cluster, or VM firewall isolation can launch sessions for this profile."}
    match &*options.read_unchecked(){None=>rsx!{p{role:"status","Loading policies and tunnels…"}},Some(Err(failure))=>rsx!{p{role:"alert","{failure}"}button{r#type:"button",onclick:move |_|options.restart(),"Retry networking"}},Some(Ok((policies,tunnels)))=>rsx!{
    if let Some((id,revision))=&selected{label{"Policy and revision" select{aria_label:"Profile network policy",value:format!("{id}:{revision}"),onchange:{let policies=policies.clone();move |event|if let Some(row)=policies.iter().find(|row|format!("{}:{}",row.value.id,row.revision)==event.value()){value.write().runtime.network=NetworkAccess::Policy{id:row.value.id.clone(),revision:row.revision};}},option{value:"",disabled:true,"Choose a policy"}
    for policy in policies.iter().filter(|row|row.value.enabled){option{value:format!("{}:{}",policy.value.id,policy.revision),selected:policy.value.id==*id&&policy.revision==*revision,"{policy.value.label} · {super::model::mode_label(policy.value.mode)} · revision {policy.revision}"}}
    if !id.is_empty()&&!policies.iter().any(|row|row.value.enabled&&row.value.id==*id&&row.revision==*revision){option{value:format!("{id}:{revision}"),selected:true,disabled:true,"Attached policy revision unavailable"}}
    }}p{class:"field-help","Policy changes require choosing a new revision. Orchestrators must advertise network policy capabilities (and TLS interception when enabled), or launches fail closed."}}
    fieldset{class:"full",legend{"Service tunnels"}div{class:"choice-list",
    for tunnel in tunnels.iter().filter(|row|row.value.allowed_profiles.contains(&value().id)){label{class:"check",input{r#type:"checkbox",checked:value().tunnel_ids.contains(&tunnel.value.id),disabled:(!tunnel.value.enabled||!matches!(&value().runtime.network,NetworkAccess::Policy{id,revision} if *id==tunnel.value.policy_id&&*revision==tunnel.value.policy_revision))&&!value().tunnel_ids.contains(&tunnel.value.id),onchange:{let id=tunnel.value.id.clone();move |event:FormEvent|{if event.checked(){value.write().tunnel_ids.insert(id.clone());}else{value.write().tunnel_ids.remove(&id);}}}},span{"{tunnel.value.label}"small{ {format!("{}:{}",tunnel.value.host,tunnel.value.port)} }if !matches!(&value().runtime.network,NetworkAccess::Policy{id,revision} if *id==tunnel.value.policy_id&&*revision==tunnel.value.policy_revision){small{"Choose this tunnel's policy revision first."}}}}}
    for id in value().tunnel_ids.iter().filter(|id|!tunnels.iter().any(|row|row.value.id==**id&&row.value.allowed_profiles.contains(&value().id))){label{class:"check",input{r#type:"checkbox",checked:true,onchange:{let id=id.clone();move |_|{value.write().tunnel_ids.remove(&id);}}},"Unavailable tunnel · remove attachment"}}
    }if !tunnels.iter().any(|row|row.value.allowed_profiles.contains(&value().id)){p{class:"field-help","No tunnels grant access to this profile. Save the profile, then allow it in a tunnel's settings."}}
    p{class:"field-help","Attached tunnels require orchestrators advertising service tunnel support or Gatehouse relay; launches fail closed if unavailable."}}
    }}
    mochiba_webui_settings_core::shared::SetupLink{page:"networking",label:"Manage policies and tunnels"}
    }}
}

#[cfg(test)]
mod tests {
    use super::set_network_isolation_required;
    use gatehouse_webui_api::Profile;
    use gatehouse_wire::{
        AgentToolPolicy, ExecutionTarget, ProfileId, RuntimeCapability, RuntimeConstraints,
        SessionIdentity,
    };
    use std::collections::BTreeSet;

    #[test]
    fn toggle_adds_and_removes_network_isolation_requirement() {
        let mut profile = Profile {
            id: ProfileId::new(),
            name: "Isolated".into(),
            harnesses: BTreeSet::new(),
            workspace_roots: vec![],
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            runtime: RuntimeConstraints::default(),
            enabled: true,
            max_sessions: 2,
            allowed_actions: BTreeSet::new(),
            approval_policies: BTreeSet::new(),
            skill_ids: BTreeSet::new(),
            secret_bindings: vec![],
            tunnel_ids: BTreeSet::new(),
            allowed_mcp_server_ids: BTreeSet::new(),
            acp_agent_ids: BTreeSet::new(),
            assets: vec![],
            agent_tools: AgentToolPolicy::default(),
        };
        assert!(
            !profile
                .runtime
                .required
                .contains(&RuntimeCapability::NetworkIsolation)
        );
        set_network_isolation_required(&mut profile, true);
        assert!(
            profile
                .runtime
                .required
                .contains(&RuntimeCapability::NetworkIsolation)
        );
        set_network_isolation_required(&mut profile, false);
        assert!(
            !profile
                .runtime
                .required
                .contains(&RuntimeCapability::NetworkIsolation)
        );
    }
}
