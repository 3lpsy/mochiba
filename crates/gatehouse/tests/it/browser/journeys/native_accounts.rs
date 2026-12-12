use super::{
    super::model::{Browser, Result},
    choose_provider,
};
use serde_json::json;

pub async fn run(b: &Browser, profile: &str) -> Result {
    b.click("Providers").await?;
    b.click("New provider").await?;
    b.fill("[aria-label=\"Provider name\"]", "Browser native Claude")
        .await?;
    b.select(".settings form select", "claude_subscription")
        .await?;
    b.click("Save provider").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser native Claude')","native provider save failed").await?;
    b.click("AI Credentials").await?;
    b.click("Add AI credential").await?;
    b.fill(
        ".settings form input:not([type=\"password\"])",
        "Browser native snapshot",
    )
    .await?;
    choose_provider(b, "Browser native Claude", profile).await?;
    b.wait_js(
        "return !!document.querySelector('.settings input[type=file]')",
        "native import unavailable",
    )
    .await?;
    let snapshot=json!({"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"mock-native-browser-only","refreshToken":"mock-refresh-only","expiresAt":4_102_444_800_000_u64}}).to_string();
    b.js_args("const data=new DataTransfer();data.items.add(new File([arguments[0]],'.credentials.json',{type:'application/json'}));const e=document.querySelector('.settings input[type=file]');e.files=data.files;e.dispatchEvent(new Event('change',{bubbles:true}));",vec![json!(snapshot)]).await?;
    b.wait_js("return document.querySelector('.settings input[type=password]')?.value.includes('mock-native-browser-only')","native snapshot import did not populate secret").await?;
    b.click("Save AI credential").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser native snapshot')","native credential save failed").await?;
    b.ensure_not_js(
        "return document.body.textContent.includes('mock-native-browser-only')",
        "credential exposed in rendered text",
    )
    .await?;
    external_login(b, profile).await?;
    b.click("Accounts").await?;
    b.click("New account").await?;
    b.fill("[aria-label=\"Account name\"]", "Browser native account")
        .await?;
    b.wait_js("return [...document.querySelector('[aria-label=\"Account provider\"]').options].some(o=>o.text==='Browser native Claude')","native provider unavailable").await?;
    let provider=b.text_js("return [...document.querySelector('[aria-label=\"Account provider\"]').options].find(o=>o.text==='Browser native Claude').value").await?;
    b.select("[aria-label=\"Account provider\"]", &provider)
        .await?;
    b.wait_js("return [...document.querySelector('[aria-label=\"Account credential\"]').options].some(o=>o.text==='Browser native snapshot')","native credential incompatible").await?;
    let credential=b.text_js("return [...document.querySelector('[aria-label=\"Account credential\"]').options].find(o=>o.text==='Browser native snapshot').value").await?;
    b.select("[aria-label=\"Account credential\"]", &credential)
        .await?;
    b.js_args(
        "document.querySelector('.settings fieldset input[value=\"'+arguments[0]+'\"]').click()",
        vec![json!(profile)],
    )
    .await?;
    b.click("Save account").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser native account')","native account save failed").await?;
    b.click("+ New").await?;
    b.wait_js("return [...document.querySelectorAll('[aria-label=\"Provider account\"] option')].some(o=>o.textContent.includes('Browser native account'))","native account unavailable in composer").await?;
    let account=b.text_js("return [...document.querySelector('[aria-label=\"Provider account\"]').options].find(o=>o.textContent.includes('Browser native account')).value").await?;
    b.select("[aria-label=\"Provider account\"]", &account)
        .await?;
    b.fill(
        "textarea[aria-label=\"Message the agent\"]",
        "Verify native auth snapshot",
    )
    .await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.transcript')?.textContent.includes('Native snapshot verified: private file, no API key environment.')","native snapshot not delivered privately to runtime").await?;
    b.click("Settings").await?;
    Ok(())
}

async fn external_login(b: &Browser, profile: &str) -> Result {
    b.click("Add AI credential").await?;
    b.fill("[aria-label='AI credential name']", "Shared external login")
        .await?;
    choose_provider(b, "Browser native Claude", profile).await?;
    b.css_click(".ai-credential-form label.check.full input")
        .await?;
    b.wait_js("return !!document.querySelector('[aria-label=\"Secret source\"] option[value=subscription]')", "external source was not offered").await?;
    b.select("[aria-label='Secret source']", "subscription")
        .await?;
    b.ensure_not_js("return !!document.querySelector('.ai-credential-form input[type=password], .ai-credential-form input[type=file]')", "external login asked for a second credential").await?;
    b.click("Save AI credential").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Shared external login')", "external credential was not saved").await?;
    Ok(())
}
