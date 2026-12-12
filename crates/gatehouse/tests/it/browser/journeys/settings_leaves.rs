use super::{
    super::model::{Browser, Result},
    open_record, settings_forms,
};
use serde_json::json;

pub async fn preferences(b: &Browser, profile: &str) -> Result {
    b.click("Appearance").await?;
    b.wait_js(
        "return location.pathname==='/settings/appearance' && !!document.querySelector('.scheme-options input:checked')",
        "appearance page did not open with the current color scheme",
    )
    .await?;
    b.css_click("input[name=color-scheme][value=light]").await?;
    b.wait_js(
        "return document.documentElement.dataset.mode==='light'",
        "choosing Light did not apply the color scheme",
    )
    .await?;
    b.click("Profiles").await?;
    b.click("Appearance").await?;
    b.wait_js(
        "return document.querySelector('input[name=color-scheme]:checked')?.value==='light'",
        "appearance settings lost the selected scheme on return",
    )
    .await?;
    b.css_click("input[name=color-scheme][value=dark]").await?;
    b.click("My account").await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Default profile\"]')",
        "personal preferences missing",
    )
    .await?;
    b.ensure_js(
        "return document.querySelector('.account-info').textContent.includes('browser-test')",
        "Me did not show current account",
    )
    .await?;
    b.select("[aria-label=\"Default profile\"]", profile)
        .await?;
    b.click("Save preferences").await?;
    b.wait_js("return document.querySelector('.me-preferences')?.textContent.includes('Preferences saved')","personal default was not saved").await?;
    settings_forms::preferences_conflict(b).await?;
    b.click("Profiles").await?;
    b.click("My account").await?;
    b.wait_args(
        "return document.querySelector('[aria-label=\"Default profile\"]')?.value===arguments[0]",
        vec![json!(profile)],
        "default profile did not persist",
    )
    .await?;
    b.click("+ New").await?;
    b.wait_args(
        "return document.querySelector('.session-config select')?.value===arguments[0]",
        vec![json!(profile)],
        "new draft ignored personal default",
    )
    .await?;
    b.click("Settings").await?;
    Ok(())
}

pub async fn skills(b: &Browser, name: &str) -> Result {
    for label in ["Skills", "Add skill", "Remote URL"] {
        b.click(label).await?;
    }
    b.wait_js(
        "return !!document.querySelector('.settings form input[type=url]')",
        "remote URL source missing",
    )
    .await?;
    b.click("Git repository").await?;
    b.ensure_js("return document.querySelector('.settings form').textContent.includes('Skill directory or SKILL.md path')","Git source fields missing").await?;
    b.click("Static").await?;
    b.fill(
        ".settings form input[maxlength=\"128\"]",
        "Browser review skill",
    )
    .await?;
    b.fill(
        ".settings form textarea",
        "---\nname: browser-review\ndescription: Review changes\n---\nCheck the tests.\n",
    )
    .await?;
    b.click("Save skill").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser review skill')","skill catalog save failed").await?;
    open_record(b, "Browser review skill", true, false).await?;
    b.wait_js("return document.querySelector('.settings [role=tab][aria-selected=true]')?.textContent==='Static'","saved skill source not selected").await?;
    b.click("Cancel").await?;
    b.click("Profiles").await?;
    b.wait_js(
        "return !!document.querySelector('.settings-list')",
        "profiles missing",
    )
    .await?;
    open_record(b, name, true, true).await?;
    b.wait_js(
        "return !!document.querySelector('.profile-form')",
        "profile editor missing",
    )
    .await?;
    b.js("document.querySelector('#profile-tab-skills').click()")
        .await?;
    b.wait_js("return [...document.querySelectorAll('#profile-panel-skills label')].some(e=>e.textContent.includes('Browser review skill'))","catalog skill unavailable in profile").await?;
    b.js("[...document.querySelectorAll('#profile-panel-skills label')].find(e=>e.textContent.includes('Browser review skill')).querySelector('input').click()").await?;
    b.patched("window.__skillProfileFetch=window.fetch;const original=window.fetch;window.fetch=async function(input,init){const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;if(path==='/api/v1/catalog/profiles')await new Promise(resolve=>setTimeout(resolve,750));return original.call(this,input,init);};",
        "window.fetch=window.__skillProfileFetch;delete window.__skillProfileFetch",async || {
            b.click("Save profile").await?;b.wait_js("return !!document.querySelector('.settings-list')","profile skill selection not saved").await?;
            open_record(b,name,true,true).await?;b.wait_js("return !!document.querySelector('.profile-form')","profile editor missing").await?;
            b.js("document.querySelector('#profile-tab-skills').click()").await?;
            b.wait_js("return [...document.querySelectorAll('#profile-panel-skills label')].find(e=>e.textContent.includes('Browser review skill'))?.querySelector('input').checked","profile skill selection did not persist").await?;Ok(())
        }).await?;
    b.click("Cancel").await?;
    Ok(())
}

pub async fn secrets(b: &Browser, profile: &str) -> Result {
    b.click("Secrets").await?;
    b.click("Add secret").await?;
    b.click("Environment").await?;
    b.fill(
        ".settings form input:not([type=\"password\"])",
        "Browser runtime secret",
    )
    .await?;
    b.fill(
        ".settings form input[type=\"password\"]",
        "mock-runtime-secret",
    )
    .await?;
    b.wait_args(
        "return !!document.querySelector('[aria-label=\"Secret profile '+arguments[0]+'\"]')",
        vec![json!(profile)],
        "secret profile scope missing",
    )
    .await?;
    b.js_args(
        "document.querySelector('[aria-label=\"Secret profile '+arguments[0]+'\"]').click()",
        vec![json!(profile)],
    )
    .await?;
    b.fill(
        "[aria-label=\"Secret environment variable\"]",
        "BUILD_TOKEN",
    )
    .await?;
    b.click("Save secret").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser runtime secret')","runtime secret save failed").await?;
    b.click("AI Credentials").await?;
    b.wait_js(
        "return !!document.querySelector('.settings-list')",
        "AI credential list missing",
    )
    .await?;
    b.ensure_not_js("return document.querySelector('.settings-list').textContent.includes('Browser runtime secret')","general secret appeared as an AI credential").await?;
    b.click("Secrets").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser runtime secret')","runtime secret not retained on its own page").await?;
    Ok(())
}
