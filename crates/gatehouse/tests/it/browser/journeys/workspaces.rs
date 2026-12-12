use super::super::{
    files::wait_file,
    model::{Browser, Result},
};
use serde_json::json;

async fn choose(b: &Browser, id: &str) -> Result {
    b.wait_js(
        "return !document.querySelector('[aria-label=\"Session workspace\"]').disabled",
        "workspace picker unavailable",
    )
    .await?;
    b.css_click("[aria-label=\"Session workspace\"]").await?;
    b.wait_js(
        "return !!document.querySelector('#workspace-picker-popup[open]')",
        "workspace popup missing",
    )
    .await?;
    b.fill(
        "[aria-label=\"Find a workspace\"]",
        if id == "__new_scratch__" {
            "scratch"
        } else {
            "Browser persistent"
        },
    )
    .await?;
    let selector = format!(".workspace-popup-option[data-workspace-id={}]", json!(id));
    b.wait_args("const options=[...document.querySelectorAll('.workspace-popup-option')];const selected=document.querySelector(arguments[0]);return options.length===1&&selected&&!selected.matches(':disabled')",vec![json!(selector)],"workspace search did not settle").await?;
    b.css_click(&selector).await?;
    b.wait_js("return !document.querySelector('#workspace-picker-popup')&&document.activeElement?.id==='workspace-picker-trigger'","workspace selection did not restore focus").await?;
    Ok(())
}

pub async fn run(b: &Browser) -> Result {
    b.click("+ New").await?;
    b.js("document.querySelector('.launch-context').open=true")
        .await?;
    b.wait_js("return !!document.querySelector('[aria-label=\"Session workspace\"]')&&!document.querySelector('[aria-label=\"Session workspace\"]').disabled","workspace picker loading").await?;
    let profile = b
        .js("return document.querySelector('[aria-label=\"Profile\"]').value")
        .await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.click("Settings").await?;
    b.click("Workspaces").await?;
    b.click("New workspace").await?;
    b.wait_js("return !!document.querySelector('.workspace-form')&&!document.querySelector('.workspace-form button[type=submit]').disabled","workspace form options unavailable").await?;
    b.fill(
        ".workspace-form input[type=text]",
        "Browser persistent files",
    )
    .await?;
    b.click("Persistent files").await?;
    b.js_args("[...document.querySelectorAll('.workspace-profiles input')].find(e=>e.value===arguments[0]).click()",vec![profile]).await?;
    for width in [390, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("workspace form overflow at {width}"),
        )
        .await?;
    }
    b.click("Create workspace").await?;
    b.wait_js("return !document.querySelector('.workspace-form')&&document.body.textContent.includes('Browser persistent files')","workspace create failed").await?;
    let id = b
        .text_js("return location.pathname.split('/').at(-1)")
        .await?;
    b.click("+ New").await?;
    b.js("document.querySelector('.launch-context').open=true")
        .await?;
    choose(b, &id).await?;
    b.fill(
        "textarea[aria-label=\"Message the agent\"]",
        "Use the defined workspace",
    )
    .await?;
    b.click("Send message").await?;
    b.wait_long("return document.querySelector('.transcript')?.textContent.includes('Browser fixture reply')","managed workspace launch failed").await?;
    b.click("Workspace").await?;
    b.wait_js("return document.querySelector('.workspace-identity')?.textContent.includes('Browser persistent files')","workspace identity missing").await?;
    b.click("New file").await?;
    b.fill("[aria-label=\"New filename\"]", "retained.txt")
        .await?;
    b.click("Create file").await?;
    wait_file(
        &b.fixture
            .workspace
            .join(".gatehouse-workspaces")
            .join(&id)
            .join("retained.txt"),
        None,
    )
    .await?;
    b.fill(
        "textarea[aria-label=\"Message the agent\"]",
        "Keep this unsent draft",
    )
    .await?;
    b.click("Conversation tools").await?;
    b.click("Session options").await?;
    b.click("End session").await?;
    b.wait_js(
        "return !!document.querySelector('dialog[open][aria-label=\"End this session?\"]')",
        "end confirmation missing",
    )
    .await?;
    b.click("End agents and terminals").await?;
    b.wait_long("return document.querySelector('.end-session-action')?.textContent.match(/End requested|Session ended/)","end request failed").await?;
    b.wait_long("return document.querySelector('.end-session-action')?.textContent.includes('Session ended')","session did not end").await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.wait_js("return document.querySelector('.session-link.active small')?.textContent.endsWith(' · ended')","sidebar did not reflect confirmed session end").await?;
    b.wait_js("return document.querySelector('button[aria-label=\"Send message\"]')?.matches(':disabled')","ended conversation still accepts messages").await?;
    b.ensure_js("return document.querySelector('textarea[aria-label=\"Message the agent\"]').value==='Keep this unsent draft'","ending discarded unsent draft").await?;
    open_workspace(b).await?;
    b.ensure_js("return [...document.querySelectorAll('.workspace-tabs button')].filter(e=>e.textContent==='IDE').every(e=>e.disabled)","ended IDE tab remains enabled").await?;
    b.ensure_js("return [...document.querySelectorAll('.workspace-tabs button')].some(e=>e.textContent==='Files'&&!e.disabled)","ended Files tab should remain browseable read-only").await?;
    b.wait_js("return !!document.querySelector('.detail-sidebar .file-list')&&document.querySelector('.files')?.textContent.includes('retained.txt')&&!document.querySelector('.new-file')&&!document.querySelector('.new-folder')&&!document.querySelector('.file-entry-actions')","ended session files should be read-only").await?;
    b.click("Usage").await?;
    b.wait_js("return document.querySelector('[role=tabpanel][aria-label=Usage]')?.textContent.includes('Session usage')","ended session usage unavailable").await?;
    b.ensure_js(
        "return document.querySelector('button[aria-label=Terminal]')?.disabled",
        "ended terminal remains enabled",
    )
    .await?;
    b.click("Changes").await?;
    b.wait_js("return !!document.querySelector('.changes') && !document.querySelector('.changes .commit-form')", "saved change review unavailable after ending its worker").await?;
    b.ensure_not_js(
        "return !!document.querySelector('.detail-sidebar .file-list')",
        "ended filesystem keeps polling",
    )
    .await?;
    b.driver.refresh().await?;
    b.wait_js("return document.querySelector('button[aria-label=\"Send message\"]')?.matches(':disabled')&&[...document.querySelectorAll('.control-status')].some(e=>e.textContent.includes('Session ended.'))","persisted end status did not restore after refresh").await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.wait_js("return document.querySelector('.session-link.active small')?.textContent.endsWith(' · ended')","sidebar end status did not survive refresh").await?;
    b.click("Workspace").await?;
    b.click("Usage").await?;
    b.wait_js("return document.querySelector('[role=tabpanel][aria-label=Usage]')?.textContent.includes('Session usage')","historical usage unavailable after refresh").await?;
    b.click("+ New").await?;
    b.js("document.querySelector('.launch-context').open=true")
        .await?;
    choose(b, &id).await?;
    b.click("Open empty session").await?;
    b.wait_long(
        "return !!document.querySelector('.transcript')&&!document.querySelector('.welcome')",
        "persistent workspace reopen failed",
    )
    .await?;
    open_workspace(b).await?;
    b.wait_js(
        "return document.querySelector('.file-list')?.textContent.includes('retained.txt')",
        "retained file absent after reopening",
    )
    .await?;
    b.click("+ New").await?;
    b.js("document.querySelector('.launch-context').open=true")
        .await?;
    choose(b, "__new_scratch__").await?;
    b.click("Open empty session").await?;
    b.wait_long(
        "return !!document.querySelector('.transcript')&&!document.querySelector('.welcome')",
        "scratch launch failed",
    )
    .await?;
    open_workspace(b).await?;
    b.wait_js(
        "return document.querySelector('.workspace-identity')?.textContent.includes('Scratch')",
        "scratch identity missing",
    )
    .await?;
    b.js("document.querySelector('.workspace-identity-menu').open=true")
        .await?;
    b.click("Keep workspace").await?;
    b.fill(
        "[aria-label=\"Keep workspace name\"]",
        "Kept browser scratch",
    )
    .await?;
    b.js("document.querySelector('.workspace-keep button[type=submit]').click()")
        .await?;
    b.wait_js("return document.querySelector('.workspace-identity')?.textContent.includes('Kept browser scratch')&&document.querySelector('.workspace-identity')?.textContent.includes('Persistent')","scratch retention failed").await?;
    Ok(())
}
async fn open_workspace(b: &Browser) -> Result {
    b.js("document.querySelector('[aria-label=Workspace][aria-expanded=false]')?.click()")
        .await?;
    Ok(())
}
