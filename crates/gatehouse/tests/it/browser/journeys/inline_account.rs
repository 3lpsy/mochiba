use super::{
    super::model::{Browser, Result},
    settings_forms,
};
use serde_json::json;

async fn label(b: &Browser, text: &str) -> Result {
    b.js_args("const label=[...document.querySelectorAll('.settings form label')].find(label=>label.textContent.trim()===arguments[0]);if(!label)throw new Error('Missing option');label.querySelector('input').click();",vec![json!(text)]).await?;
    Ok(())
}
pub async fn run(b: &Browser, profile: &str) -> Result {
    b.click("Accounts").await?;
    b.click("New account").await?;
    b.fill("[aria-label=\"Account name\"]", "Inline account")
        .await?;
    b.wait_args(
        "return !!document.querySelector('.settings form input[value=\"'+arguments[0]+'\"]')",
        vec![json!(profile)],
        "inline account profiles not loaded",
    )
    .await?;
    b.js_args(
        "document.querySelector('.settings form input[value=\"'+arguments[0]+'\"]').click()",
        vec![json!(profile)],
    )
    .await?;
    b.click("Add provider").await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Provider name\"]')",
        "inline provider form not opened",
    )
    .await?;
    b.ensure_js(
        "return location.pathname==='/settings/providers/new'",
        "provider setup lacks dedicated route",
    )
    .await?;
    b.fill("[aria-label=\"Provider name\"]", "Inline Anthropic")
        .await?;
    label(b, "Custom gateway").await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Anthropic Messages base URL\"]')",
        "custom provider format not selected",
    )
    .await?;
    b.ensure_js("const label=[...document.querySelectorAll('.settings form label')].find(label=>label.textContent.trim()==='Anthropic Messages');return label.querySelector('input').disabled","last custom format can be cleared into public defaults").await?;
    label(b, "OpenAI Responses").await?;
    label(b, "OpenAI Chat Completions").await?;
    for name in [
        "Anthropic Messages",
        "OpenAI Responses",
        "OpenAI Chat Completions",
    ] {
        b.wait_args(
            "return !!document.querySelector('[aria-label=\"'+arguments[0]+'\"]')",
            vec![json!(format!("{name} base URL"))],
            &format!("missing gateway endpoint for {name}"),
        )
        .await?;
    }
    label(b, "Use service defaults").await?;
    b.click("Save provider").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Account provider\"]')?.selectedOptions[0]?.textContent==='Inline Anthropic'","inline provider returned incorrect saved ID").await?;
    let provider = b
        .text_js("return document.querySelector('[aria-label=\"Account provider\"]').value")
        .await?;
    b.ensure_js(
        "return document.querySelector('[aria-label=\"Account name\"]').value==='Inline account'",
        "inline provider discarded account name",
    )
    .await?;
    b.click("Add AI credential").await?;
    b.ensure_js(
        "return location.pathname==='/settings/credentials/new'",
        "credential setup lacks dedicated route",
    )
    .await?;
    b.wait_args("return document.querySelector('[aria-label=\"AI credential provider\"]')?.value===arguments[0]",vec![json!(provider)],"inline credential did not inherit provider").await?;
    b.wait_args("return document.querySelector('.ai-credential-form input[value=\"'+arguments[0]+'\"]')?.checked",vec![json!(profile)],"inline credential did not inherit allowed profile").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"AI authentication type\"]').value==='API key'","provider authentication type was not derived").await?;
    b.fill("[aria-label=\"AI credential name\"]", "Inline provider key")
        .await?;
    b.fill(
        "[aria-label=\"AI credential value\"]",
        "mock-inline-provider-key",
    )
    .await?;
    b.click("Save AI credential").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Account credential\"]')?.selectedOptions[0]?.textContent==='Inline provider key'","inline credential not selected after return").await?;
    let credential = b
        .text_js("return document.querySelector('[aria-label=\"Account credential\"]').value")
        .await?;
    b.ensure_args(
        "return document.querySelector('.settings form input[value=\"'+arguments[0]+'\"]').checked",
        vec![json!(profile)],
        "account scope lost during credential setup",
    )
    .await?;
    b.click("Save account").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('Inline account')",
        "inline account save failed",
    )
    .await?;
    settings_forms::account(b, "Inline account", &provider, &credential).await
}
