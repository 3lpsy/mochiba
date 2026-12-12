use super::{
    super::model::{Browser, Result},
    open_record, settings_forms,
};
use serde_json::json;

async fn edit(b: &Browser, name: &str) -> Result {
    open_record(b, name, true, true).await?;
    b.wait_js(
        "return !!document.querySelector('.profile-form')",
        "profile edit page did not open",
    )
    .await?;
    b.ensure_js(
        "return !document.querySelector('.settings-list')",
        "profile list remained beneath editor",
    )
    .await?;
    b.ensure_js(
        "return location.pathname.startsWith('/settings/profiles/')",
        "profile edit URL missing",
    )
    .await?;
    Ok(())
}
pub async fn run(b: &Browser, name: &str) -> Result {
    edit(b, name).await?;
    settings_forms::profile_tabs(b).await?;
    let path = b.text_js("return location.pathname").await?;
    let draft = format!("{name} unsaved");
    b.fill("[aria-label=\"Profile name\"]", &draft).await?;
    b.click("Back to profiles").await?;
    b.wait_js("return location.pathname==='/settings/profiles'&&!!document.querySelector('.settings-list')","back did not return to profiles").await?;
    edit(b, name).await?;
    assert_eq!(
        b.text_js("return document.querySelector('[aria-label=\"Profile name\"]').value")
            .await?,
        draft,
        "profile draft lost during navigation"
    );
    b.js("history.back()").await?;
    b.wait_js("return !!document.querySelector('.record-details')&&!document.querySelector('.profile-form')","browser back did not show profile details").await?;
    b.js("history.forward()").await?;
    b.wait_js(
        "return !!document.querySelector('.profile-form')",
        "browser forward did not restore edit page",
    )
    .await?;
    assert_eq!(
        b.text_js("return document.querySelector('[aria-label=\"Profile name\"]').value")
            .await?,
        draft
    );
    b.click("Cancel").await?;
    b.wait_js(
        "return !!document.querySelector('.discard-confirm')",
        "dirty profile cancel lacked confirmation",
    )
    .await?;
    b.click("Keep editing").await?;
    assert_eq!(
        b.text_js("return document.querySelector('[aria-label=\"Profile name\"]').value")
            .await?,
        draft
    );
    b.click("Cancel").await?;
    b.click("Discard changes").await?;
    b.wait_js(
        "return !!document.querySelector('.settings-list')",
        "discard did not return to profile list",
    )
    .await?;
    edit(b, name).await?;
    assert_eq!(
        b.text_js("return document.querySelector('[aria-label=\"Profile name\"]').value")
            .await?,
        name,
        "discarded profile draft reappeared"
    );
    b.js("location.reload()").await?;
    b.wait_js("return !!document.querySelector('.profile-form')&&!document.querySelector('.settings-list')","profile edit deep link did not survive reload").await?;
    assert_eq!(b.text_js("return location.pathname").await?, path);
    assert_eq!(
        b.text_js("return document.querySelector('[aria-label=\"Profile name\"]').value")
            .await?,
        name
    );
    save_with_delay(b).await?;
    duplicate(b, name).await
}
async fn save_with_delay(b: &Browser) -> Result {
    b.patched(r"window.__profileSave={original:window.fetch,release:null};window.fetch=function(input,init){const probe=window.__profileSave;const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;const method=init?.method||input.method||'GET';if(method==='PUT'&&path.startsWith('/api/v1/profiles/'))return new Promise((resolve,reject)=>{probe.release=()=>probe.original.call(window,input,init).then(resolve,reject);});return probe.original.call(this,input,init);};",
        "if(window.__profileSave){window.fetch=window.__profileSave.original;window.__profileSave.release?.();delete window.__profileSave;}",async || {
            b.click("Save profile").await?;b.wait_js("return typeof window.__profileSave.release==='function'","profile PUT was not intercepted").await?;
            b.wait_js("const fields=[...document.querySelectorAll('.profile-form input,.profile-form select,.profile-form textarea')];return fields.length>10&&fields.every(field=>field.matches(':disabled'))","profile fields remained editable during save").await?;
            b.ensure_js("return [...document.querySelectorAll('.profile-form button')].filter(button=>['Save profile','Cancel'].includes(button.textContent.trim())).every(button=>button.disabled)","profile save actions remained enabled").await?;
            b.js("window.__profileSave.release();window.__profileSave.release=null").await?;
            b.wait_js("return location.pathname==='/settings/profiles'&&!!document.querySelector('.settings-list')","profile save did not return to list").await?;Ok(())
        }).await
}
async fn duplicate(b: &Browser, name: &str) -> Result {
    open_record(b, name, false, false).await?;
    let source = b.text_js("return location.pathname").await?;
    let fields = b
        .text_js("return document.querySelector('.record-details').innerText")
        .await?;
    b.click("Duplicate profile").await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Duplicate profile name\"]')",
        "duplicate name prompt missing",
    )
    .await?;
    b.fill(
        "[aria-label=\"Duplicate profile name\"]",
        &format!("{name} copy"),
    )
    .await?;
    b.click("Create copy").await?;
    b.wait_args("return !document.querySelector('.profile-duplicate-dialog')&&document.querySelector('.record-page h2')?.textContent===arguments[0]",vec![json!(format!("{name} copy"))],"copied profile detail missing").await?;
    assert_ne!(
        b.text_js("return location.pathname").await?,
        source,
        "duplicate overwrote the original profile"
    );
    assert_eq!(
        b.text_js("return document.querySelector('.record-details').innerText")
            .await?,
        fields,
        "duplicate lost profile configuration"
    );
    b.click("← Back to profiles").await?;
    b.wait_args("return [...document.querySelectorAll('.record-link strong')].some(e=>e.textContent===arguments[0])",vec![json!(name)],"original profile disappeared").await?;
    Ok(())
}
