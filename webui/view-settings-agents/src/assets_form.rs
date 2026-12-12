use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Profile, Revision};
use gatehouse_wire::{AssetKind, AssetPlacement, EnsureValid, ResolvedAsset};

#[derive(Clone, PartialEq)]
struct AssetDraft {
    target: String,
    content: String,
    kind: AssetKind,
    placement: AssetPlacement,
    approved: bool,
}

#[component]
pub(crate) fn AssetForm(
    client: Client,
    row: Document<Profile>,
    existing: Option<usize>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let initial = existing
        .and_then(|index| row.value.assets.get(index))
        .map_or(
            AssetDraft {
                target: String::new(),
                content: String::new(),
                kind: AssetKind::Configuration,
                placement: AssetPlacement::Home,
                approved: false,
            },
            |asset| AssetDraft {
                target: asset.target.clone(),
                content: String::from_utf8_lossy(&asset.content).into_owned(),
                kind: asset.kind,
                placement: asset.placement,
                approved: asset.is_approved,
            },
        );
    let original = use_signal(|| initial.clone());
    let mut value = use_signal(|| initial);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let kinds = [
        (AssetKind::Configuration, "Configuration"),
        (AssetKind::Instruction, "Instructions"),
        (AssetKind::Command, "Command"),
        (AssetKind::Agent, "Agent"),
        (AssetKind::Plugin, "Plugin"),
    ];
    rsx! {
        form {onsubmit:move |event| {event.prevent_default();if busy(){return;}let draft=value();let mut asset=ResolvedAsset::new(draft.kind,draft.placement,draft.target,draft.content.into_bytes());asset.is_approved=draft.approved;if let Err(e)=asset.ensure_valid(){error.set(e.to_string());return;}
            let mut profile=row.value.clone();if profile.assets.iter().enumerate().any(|(index,item)|Some(index)!=existing&&item.target==asset.target&&item.placement==asset.placement){error.set("An asset already uses this destination.".into());return;}
            if let Some(index)=existing {let Some(slot)=profile.assets.get_mut(index)else{error.set("This asset changed. Reload the profile.".into());return;};*slot=asset;}else{profile.assets.push(asset);}
            let api=client.clone();busy.set(true);spawn(async move{match api.put_profile(&Revision{expected_revision:Some(row.revision),value:profile}).await{Ok(_)=>ondone.call(()),Err(e)=>error.set(e.to_string())}busy.set(false);});},
            mochiba_webui_component_ui::FormTabs{id:"asset-kind",label:"Asset kind",tabs:kinds.into_iter().map(|(kind,label)|(serde_json::to_value(kind).unwrap().as_str().unwrap().into(),label.into())).collect(),selected:serde_json::to_value(value.read().kind).unwrap().as_str().unwrap().to_owned(),disabled:busy(),onchange:move |kind|{if let Ok(kind)=serde_json::from_value(serde_json::Value::String(kind)){value.write().kind=kind;}}}
            fieldset {class:"management-fields full",disabled:busy(),
                label {"Destination root",select{value:if value.read().placement==AssetPlacement::Home{"home"}else{"workspace"},onchange:move |e|value.write().placement=if e.value()=="home"{AssetPlacement::Home}else{AssetPlacement::Workspace},option{value:"home",selected:value.read().placement==AssetPlacement::Home,"Harness home"}option{value:"workspace",selected:value.read().placement==AssetPlacement::Workspace,"Workspace"}}}
                label {class:"full","Relative destination path",input{aria_label:"Asset path",required:true,value:value.read().target.clone(),placeholder:match value.read().kind{AssetKind::Instruction=>"AGENTS.md",AssetKind::Command=>"commands/review.md",AssetKind::Agent=>"agents/reviewer.md",AssetKind::Plugin=>"plugins/review.js",_=>"config/settings.json"},oninput:move |e|value.write().target=e.value()}}
                label {class:"full",match value.read().kind{AssetKind::Instruction=>"Instructions",AssetKind::Command=>"Command content",AssetKind::Agent=>"Agent definition",AssetKind::Plugin=>"Plugin source",_=>"Configuration content"},textarea{aria_label:"Asset content",rows:12,value:value.read().content.clone(),oninput:move |e|value.write().content=e.value()}}
                if value.read().kind==AssetKind::Plugin {label{class:"check choice-row full",input{r#type:"checkbox",checked:value.read().approved,onchange:move |e|value.write().approved=e.checked()}"Approve executable plugin content"}}
            }
            div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save asset"}mochiba_webui_settings_core::shared::CancelEdit{dirty:value()!=original(),disabled:busy(),oncancel}}
            mochiba_webui_settings_core::shared::Notice{message:error()}
        }
    }
}
