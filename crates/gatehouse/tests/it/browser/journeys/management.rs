use super::{
    super::{
        files,
        model::{Browser, Result},
    },
    admin, choose_provider, inline_account, management_access, native_accounts, profile_pages,
    settings_forms, settings_leaves,
};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    files::editor(b).await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.click("Settings").await?;
    b.click("Profiles").await?;
    b.wait_js(
        "return !!document.querySelector('.settings-list .settings-row')",
        "profile list missing",
    )
    .await?;
    b.click("New profile").await?;
    b.wait_js("return location.pathname==='/settings/profiles/new'&&!document.querySelector('.settings-list')","profile creation did not get its own page").await?;
    b.fill("[aria-label=\"Profile name\"]", "Browser review profile")
        .await?;
    b.click("Execution Target").await?;
    b.fill(
        "[aria-label=\"Workspace roots\"]",
        b.fixture
            .workspace
            .to_str()
            .ok_or("workspace path encoding")?,
    )
    .await?;
    b.click("Save profile").await?;
    b.wait_js("return !document.querySelector('.profile-form')&&document.querySelector('.settings-list')?.textContent.includes('Browser review profile')","profile creation failed").await?;
    profile_pages::run(b, "Browser review profile").await?;
    settings_leaves::skills(b, "Browser review profile").await?;
    b.click("Assets").await?;
    b.click("New asset").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Asset profile\"]').options.length>=3",
        "asset profiles missing",
    )
    .await?;
    let profile=b.text_js("return [...document.querySelector('[aria-label=\"Asset profile\"]').options].find(o=>o.text==='Browser review profile').value").await?;
    let runtime=b.js_args("return [...document.querySelector('[aria-label=\"Asset profile\"]').options].find(o=>o.value&&o.value!==arguments[0]).value",vec![json!(profile)]).await?.as_str().ok_or("missing runtime profile")?.to_owned();
    b.select("[aria-label=\"Asset profile\"]", &profile).await?;
    b.fill("[aria-label=\"Asset path\"]", "config/review.txt")
        .await?;
    b.fill("[aria-label=\"Asset content\"]", "Check the tests.\n")
        .await?;
    b.click("Save asset").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('review.txt')",
        "asset attachment failed",
    )
    .await?;
    settings_leaves::preferences(b, &runtime).await?;
    inline_account::run(b, &runtime).await?;
    b.click("+ New").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Provider account\"]')?.selectedOptions[0]?.textContent==='Inline account'","sole compatible account was not selected automatically").await?;
    b.select("[aria-label=\"Provider account\"]", "").await?;
    b.click("Refresh setup").await?;
    b.wait_js("return !document.querySelector('.account-picker')?.textContent.includes('Loading accounts')","account refresh did not complete").await?;
    b.ensure_js(
        "return document.querySelector('[aria-label=\"Provider account\"]').value===''",
        "explicit runtime default was overwritten",
    )
    .await?;
    b.click("Settings").await?;
    b.click("+ New").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Provider account\"]')?.value===''",
        "explicit runtime default was lost when composer remounted",
    )
    .await?;
    b.click("Settings").await?;
    settings_leaves::secrets(b, &runtime).await?;
    account(b, &runtime).await?;
    native_accounts::run(b, &runtime).await?;
    management_access::run(b, &runtime).await?;
    admin::run(b).await?;
    b.click("My account").await?;
    b.click("Security").await?;
    b.wait_js(
        "return !!document.querySelector('.settings fieldset input')",
        "token scopes unavailable",
    )
    .await?;
    b.js("[...document.querySelectorAll('.settings fieldset')].find(e=>e.textContent.includes('Runtime targets')).querySelector('input').click()").await?;
    b.click("Create API token").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"API token value\"]')?.value.length>20",
        "API token issuance missing",
    )
    .await?;
    b.click("I saved the token").await?;
    b.click("Revoke token").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('Revoked')",
        "token revocation missing",
    )
    .await?;
    for width in [320, 390, 1024, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("settings overflow at {width}"),
        )
        .await?;
    }
    Ok(())
}

async fn account(b: &Browser, runtime: &str) -> Result {
    b.click("Providers").await?;
    b.click("New provider").await?;
    b.fill("[aria-label=\"Provider name\"]", "Browser Anthropic")
        .await?;
    b.click("Save provider").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser Anthropic')","provider save failed").await?;
    b.click("AI Credentials").await?;
    b.click("Add AI credential").await?;
    b.fill(
        ".settings form input:not([type=\"password\"])",
        "Browser private key",
    )
    .await?;
    choose_provider(b, "Browser Anthropic", runtime).await?;
    b.fill(
        ".settings form input[type=\"password\"]",
        "mock-api-key-only-for-tests",
    )
    .await?;
    b.click("Save AI credential").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser private key')","credential save failed").await?;
    b.click("Accounts").await?;
    b.click("New account").await?;
    b.fill("[aria-label=\"Account name\"]", "Browser account")
        .await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Account provider\"]')?.options.length>1",
        "provider account catalog unavailable",
    )
    .await?;
    let provider=b.text_js("return [...document.querySelector('[aria-label=\"Account provider\"]').options].find(o=>o.text==='Browser Anthropic').value").await?;
    b.select("[aria-label=\"Account provider\"]", &provider)
        .await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Account credential\"]').options.length>1",
        "compatible credentials missing",
    )
    .await?;
    let credential=b.text_js("return [...document.querySelector('[aria-label=\"Account credential\"]').options].find(o=>o.text==='Browser private key').value").await?;
    b.select("[aria-label=\"Account credential\"]", &credential)
        .await?;
    b.js_args(
        "document.querySelector('.settings fieldset input[value=\"'+arguments[0]+'\"]').click()",
        vec![json!(runtime)],
    )
    .await?;
    b.click("Save account").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('Browser account')",
        "account creation failed",
    )
    .await?;
    settings_forms::account(b, "Browser account", &provider, &credential).await?;
    b.click("+ New").await?;
    b.wait_js("return [...document.querySelectorAll('[aria-label=\"Provider account\"] option')].some(o=>o.textContent.includes('Browser account'))","selected account unavailable in composer").await?;
    b.driver.refresh().await?;
    b.wait_js("return [...document.querySelectorAll('[aria-label=\"Provider account\"] option')].some(o=>o.textContent.includes('Browser account'))","account options missing after reload").await?;
    let account=b.text_js("return [...document.querySelector('[aria-label=\"Provider account\"]').options].find(o=>o.textContent.includes('Browser account')).value").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Provider account\"]')?.value==='__choose_account__'","multiple accounts silently chose a billing account or runtime default").await?;
    b.fill(
        "textarea[aria-label=\"Message the agent\"]",
        "Use the selected account",
    )
    .await?;
    b.ensure_js(
        "return document.querySelector('[aria-label=\"Send message\"]').disabled",
        "ambiguous account selection allowed a turn",
    )
    .await?;
    b.select("[aria-label=\"Provider account\"]", &account)
        .await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.transcript')?.textContent.includes('Browser fixture reply')","account-selected session launch failed").await?;
    b.click("Settings").await?;
    Ok(())
}
