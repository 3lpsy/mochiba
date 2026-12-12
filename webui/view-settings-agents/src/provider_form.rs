use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Provider, ProviderModel, Revision, Versioned};

#[component]
pub(crate) fn ProviderForm(
    client: Client,
    record: Versioned<Provider>,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let key = if record.revision == 0 {
        "new".into()
    } else {
        record.value.id.clone()
    };
    let cached = drafts.peek().providers.get(&key).cloned();
    let initial = use_hook(move || {
        cached.unwrap_or_else(
            || mochiba_webui_settings_core::management_drafts::ProviderDraft {
                models: mochiba_webui_settings_core::management_drafts::model_text(&record.value),
                baseline: record.value.clone(),
                record,
            },
        )
    });
    let record = initial.record;
    let baseline = initial.baseline;
    let original = record.value.clone();
    let mut value = use_signal(move || original);
    let mut models = use_signal(move || initial.models);
    let cache_key = key.clone();
    let source = record.clone();
    let comparison = baseline.clone();
    use_effect(move || {
        let mut record = source.clone();
        record.value = value();
        drafts.write().providers.insert(
            cache_key.clone(),
            mochiba_webui_settings_core::management_drafts::ProviderDraft {
                record,
                baseline: comparison.clone(),
                models: models(),
            },
        );
    });
    let cancel_key = key.clone();
    let is_dirty = value() != baseline
        || models() != mochiba_webui_settings_core::management_drafts::model_text(&baseline);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    rsx! {form{onsubmit:move |e|{e.prevent_default();if busy(){return;}let mut request=value();request.models=models().lines().map(str::trim).filter(|s|!s.is_empty()).map(|id|request.models.iter().find(|model|model.id==id).cloned().unwrap_or_else(||ProviderModel{id:id.into(),label:id.into()})).collect();let api=client.clone();let save_key=key.clone();busy.set(true);spawn(async move{match api.put_provider(&Revision{expected_revision:(record.revision>0).then_some(record.revision),value:request}).await{Ok(saved)=>{drafts.write().providers.remove(&save_key);ondone.call(saved.value.id);},Err(e)=>error.set(e.to_string())}busy.set(false);});},
        fieldset{class:"management-fields full",disabled:busy(),
        label{"Provider name" input{aria_label:"Provider name",required:true,value:value.read().label.clone(),oninput:move |e|value.write().label=e.value()}}
        label{"Provider type" select{disabled:value.read().is_destination_locked,value:value.read().kind.clone(),onchange:move |e|{let next=e.value();let is_bedrock=next=="bedrock";let mut draft=value.write();draft.kind=next;draft.endpoint=None;draft.endpoints.clear();draft.bedrock=is_bedrock.then(||gatehouse_wire::BedrockConfig{region:String::new(),endpoint:None});},option{value:"anthropic_api",selected:value.read().kind=="anthropic_api","Anthropic API"}option{value:"open_ai_api",selected:value.read().kind=="open_ai_api","OpenAI-compatible API"}option{value:"gemini_api",selected:value.read().kind=="gemini_api","Gemini API"}option{value:"open_code_zen",selected:value.read().kind=="open_code_zen","OpenCode Zen"}option{value:"claude_subscription",selected:value.read().kind=="claude_subscription","Claude subscription"}option{value:"codex_subscription",selected:value.read().kind=="codex_subscription","Codex subscription"}option{value:"bedrock",selected:value.read().kind=="bedrock","Amazon Bedrock"}}}
        if matches!(value.read().kind.as_str(),"open_ai_api"|"anthropic_api"){crate::provider_connections::ProviderConnections{value}}
        if value.read().kind=="bedrock"{
            label{"AWS region" input{aria_label:"AWS region",required:true,disabled:value.read().is_destination_locked,placeholder:"us-east-1",value:value.read().bedrock.as_ref().map(|b|b.region.clone()).unwrap_or_default(),oninput:move |e|{let mut draft=value.write();let region=e.value().trim().to_ascii_lowercase();match &mut draft.bedrock{Some(bedrock)=>bedrock.region=region,None=>draft.bedrock=Some(gatehouse_wire::BedrockConfig{region,endpoint:None})}}}}
            label{class:"full","Custom HTTPS endpoint (optional)" input{aria_label:"Bedrock endpoint URL",disabled:value.read().is_destination_locked,placeholder:"https://bedrock-runtime.us-east-1.amazonaws.com",value:value.read().bedrock.as_ref().and_then(|b|b.endpoint.clone()).unwrap_or_default(),oninput:move |e|{let mut draft=value.write();let raw=e.value();let endpoint=(!raw.trim().is_empty()).then(||raw.trim().to_owned());match &mut draft.bedrock{Some(bedrock)=>bedrock.endpoint=endpoint,None=>draft.bedrock=Some(gatehouse_wire::BedrockConfig{region:String::new(),endpoint})}}}}
            p{class:"full muted","Claude launches with CLAUDE_CODE_USE_BEDROCK=1 and AWS_REGION. Region and endpoint lock once referenced by a credential or account."}
        }
        label{class:"full","Fallback model IDs, one per line" textarea{value:models(),oninput:move |e|models.set(e.value())}}p{class:"full muted","Leave empty to use runtime discovery after launch. Use the model ID without a provider prefix."}
        label{class:"check",input{r#type:"checkbox",checked:value.read().enabled,onchange:move |e|value.write().enabled=e.checked()}"Enabled"}
        }
        div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save provider"}mochiba_webui_settings_core::shared::CancelEdit{dirty:is_dirty,disabled:busy(),oncancel:move |()|{drafts.write().providers.remove(&cancel_key);oncancel.call(());}}}
        if !error().is_empty(){p{class:"full error",role:"alert","{error}"}}
    }}
}
