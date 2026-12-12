use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Catalog, Client, Document};
pub use mochiba_webui_component_ui::{CancelEdit, Notice};
use serde::de::DeserializeOwned;

pub async fn catalog<T: DeserializeOwned>(
    client: &Client,
    kind: &str,
) -> Result<Vec<Document<T>>, ApiError> {
    let mut output = Vec::new();
    let mut after = None;
    for _ in 0..100 {
        let page: Catalog<T> = client.catalog(kind, after.as_deref()).await?;
        output.extend(page.items);
        if output.len() > 1000 {
            return Err(ApiError::InvalidResponse);
        }
        if page.next.is_none() {
            return Ok(output);
        }
        if page.next <= after {
            return Err(ApiError::InvalidResponse);
        }
        after = page.next;
    }
    Err(ApiError::InvalidResponse)
}

#[component]
pub fn SetupLink(page: String, label: String) -> Element {
    rsx! {a {class:"settings-link",href:"/settings/{page}",target:"_blank",rel:"noopener","{label}"}}
}
pub fn provider_kind(kind: &str) -> &'static str {
    match kind {
        "anthropic_api" => "Anthropic API",
        "open_ai_api" => "OpenAI-compatible API",
        "gemini_api" => "Gemini API",
        "open_code_zen" => "OpenCode Zen",
        "claude_subscription" => "Claude subscription",
        "codex_subscription" => "Codex subscription",
        "bedrock" => "Amazon Bedrock",
        _ => "Unknown provider type",
    }
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct UserSummary {
    pub principal: gatehouse_webui_api::Principal,
    pub username: String,
    pub enabled: bool,
    pub has_password: bool,
}
