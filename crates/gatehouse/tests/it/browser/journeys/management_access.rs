use super::{
    super::model::{Browser, Result},
    choose_provider, open_record,
};

pub async fn run(b: &Browser, profile: &str) -> Result {
    b.click("Teams").await?;
    b.click("New team").await?;
    b.fill("[aria-label=\"Team name\"]", "Browser team").await?;
    b.wait_js(
        "return !!document.querySelector('.settings fieldset fieldset input[type=checkbox]')",
        "team members missing",
    )
    .await?;
    b.js("document.querySelector('.settings fieldset fieldset input[type=checkbox]').click()")
        .await?;
    b.click("Accounts").await?;
    b.click("Teams").await?;
    b.click("New team").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Team name\"]')?.value==='Browser team'",
        "new team draft lost on settings navigation",
    )
    .await?;
    b.wait_js("return document.querySelector('.settings fieldset fieldset input[type=checkbox]')?.checked","team member draft lost on settings navigation").await?;
    b.click("Save team").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('1 members')",
        "team membership creation failed",
    )
    .await?;
    open_record(b, "Browser team", true, false).await?;
    b.fill("[aria-label=\"Team name\"]", "Browser team renamed")
        .await?;
    b.click("Providers").await?;
    b.click("Teams").await?;
    b.wait_js("return [...document.querySelectorAll('.settings button')].some(button=>button.classList.contains('record-link'))","team list did not return").await?;
    open_record(b, "Browser team", true, false).await?;
    b.wait_js("return document.querySelector('[aria-label=\"Team name\"]')?.value==='Browser team renamed'","team edit draft lost on settings navigation").await?;
    let active = "[...document.querySelectorAll('.settings label')].find(e=>e.textContent==='Active').querySelector('input').click()";
    b.js(active).await?;
    b.click("Save team").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('Inactive')",
        "team deactivation failed",
    )
    .await?;
    open_record(b, "Browser team renamed", true, false).await?;
    b.js(active).await?;
    b.click("Save team").await?;
    b.wait_js(
        "return !document.querySelector('[aria-label=\"Team name\"]')",
        "team reactivation failed",
    )
    .await?;
    b.click("AI Credentials").await?;
    b.click("Add AI credential").await?;
    b.fill(
        ".settings form input:not([type=password])",
        "Browser shared key",
    )
    .await?;
    choose_provider(b, "Browser Anthropic", profile).await?;
    b.fill(
        ".settings form input[type=password]",
        "mock-shared-key-for-tests",
    )
    .await?;
    b.js("[...document.querySelectorAll('.settings form label')].find(e=>e.textContent.includes('Shareable')).querySelector('input').click()").await?;
    b.click("Save AI credential").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser shared key')","shared credential save failed").await?;
    open_record(b, "Browser shared key", false, false).await?;
    b.click("Manage use grants").await?;
    b.wait_js("return [...document.querySelectorAll('[aria-label=\"Grant recipient\"] option')].some(e=>e.textContent==='Browser team renamed')","named grant subjects missing").await?;
    b.js("const e=document.querySelector('[aria-label=\"Grant recipient\"]');e.value=[...e.options].find(o=>o.textContent==='Browser team renamed').value;e.dispatchEvent(new Event('change',{bubbles:true}));").await?;
    b.click("Apply grant").await?;
    b.wait_js("return [...document.querySelectorAll('.settings button')].some(e=>e.textContent==='Edit grant')","grant not listed after save").await?;
    b.click("Edit grant").await?;
    b.js("[...document.querySelectorAll('.settings label')].find(e=>e.textContent==='Allow use').querySelector('input').click()").await?;
    b.click("Apply grant").await?;
    b.wait_js("return [...document.querySelectorAll('.settings-list .settings-row')].some(e=>e.querySelector('strong')?.textContent==='Browser team renamed'&&e.textContent.includes('Revoked'))","grant revocation not shown").await?;
    Ok(())
}
