use dioxus::prelude::*;
use gatehouse_webui_api::Provider;
use gatehouse_wire::{ProviderConnection, ProviderProtocol};

#[component]
pub(crate) fn ProviderConnections(mut value: Signal<Provider>) -> Element {
    let custom = value.read().endpoint.is_some() || !value.read().endpoints.is_empty();
    rsx! {
      fieldset{class:"full fields-grid",disabled:value.read().is_destination_locked,
        fieldset{class:"full choice-list",legend{"API endpoints"}
            label{class:"check",input{r#type:"radio",name:"provider-endpoints",checked:!custom,onchange:move |_|{let mut provider=value.write();provider.endpoint=None;provider.endpoints.clear();}}"Use service defaults"}
            label{class:"check",input{r#type:"radio",name:"provider-endpoints",checked:custom,onchange:move |_|{let mut provider=value.write();if provider.endpoints.is_empty(){let protocol=if provider.kind=="anthropic_api"{ProviderProtocol::AnthropicMessages}else{ProviderProtocol::OpenAiChatCompletions};let url=provider.endpoint.take().unwrap_or_default();provider.endpoints.push(ProviderConnection{protocol,url});}}}"Custom gateway"}
        }
        if custom{
            p{class:"full muted","Enable the API formats your gateway exposes. One provider credential can serve all compatible harnesses."}
            for (protocol,label,hint) in [
                (ProviderProtocol::OpenAiChatCompletions,"OpenAI Chat Completions","OpenCode"),
                (ProviderProtocol::OpenAiResponses,"OpenAI Responses","Codex and OpenCode"),
                (ProviderProtocol::AnthropicMessages,"Anthropic Messages","Claude and OpenCode")
            ]{
                div{class:"full",label{class:"check",input{r#type:"checkbox",checked:is_enabled(&value.read(),protocol),disabled:is_enabled(&value.read(),protocol)&&enabled_count(&value.read())==1,onchange:move|e|{
                    let mut provider=value.write();expand_legacy(&mut provider);
                    provider.endpoints.retain(|endpoint|endpoint.protocol!=protocol);
                    if e.checked(){provider.endpoints.push(ProviderConnection{protocol,url:String::new()});}
                }}"{label}"}
                if is_enabled(&value.read(),protocol){label{class:"full","{label} base URL" input{aria_label:"{label} base URL",r#type:"url",required:true,placeholder:if protocol==ProviderProtocol::AnthropicMessages{"https://models.example.com"}else{"https://models.example.com/v1"},value:connection_url(&value.read(),protocol),oninput:move |e|{let mut provider=value.write();expand_legacy(&mut provider);if let Some(endpoint)=provider.endpoints.iter_mut().find(|endpoint|endpoint.protocol==protocol){endpoint.url=e.value();}}}}small{"{hint}"}}
                }
            }
            p{class:"full muted","Once credentials use a provider, its endpoint configuration is fixed. Create a new provider to change where keys are sent."}
        }
      }
      if value.read().is_destination_locked{p{class:"full",role:"status","This provider is in use. Create another provider to change its destination or API formats."}}
    }
}
fn is_enabled(provider: &Provider, protocol: ProviderProtocol) -> bool {
    provider
        .endpoints
        .iter()
        .any(|endpoint| endpoint.protocol == protocol)
        || (provider.endpoints.is_empty()
            && provider.endpoint.is_some()
            && mochiba_webui_settings_core::ai_credential_scope::protocols(provider)
                .contains(&protocol))
}
fn connection_url(provider: &Provider, protocol: ProviderProtocol) -> String {
    provider
        .endpoints
        .iter()
        .find(|endpoint| endpoint.protocol == protocol)
        .map(|endpoint| endpoint.url.clone())
        .or_else(|| provider.endpoint.clone())
        .unwrap_or_default()
}
fn expand_legacy(provider: &mut Provider) {
    if provider.endpoints.is_empty()
        && let Some(url) = provider.endpoint.clone()
    {
        provider.endpoints = mochiba_webui_settings_core::ai_credential_scope::protocols(provider)
            .into_iter()
            .map(|protocol| ProviderConnection {
                protocol,
                url: url.clone(),
            })
            .collect();
    }
    provider.endpoint = None;
}

fn enabled_count(provider: &Provider) -> usize {
    if provider.endpoints.is_empty() && provider.endpoint.is_some() {
        mochiba_webui_settings_core::ai_credential_scope::protocols(provider).len()
    } else {
        provider.endpoints.len()
    }
}
