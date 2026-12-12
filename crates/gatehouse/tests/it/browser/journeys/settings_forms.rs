use super::{
    super::model::{Browser, Result},
    open_record,
};
use serde_json::json;

pub async fn account(b: &Browser, name: &str, provider: &str, credential: &str) -> Result {
    open_record(b, name, true, false).await?;
    b.wait_args("return !!document.querySelector('[aria-label=\"Account provider\"] option[value=\"'+arguments[0]+'\"]')",vec![json!(provider)],"saved account provider not loaded").await?;
    b.wait_args(
        "return document.querySelector('[aria-label=\"Account provider\"]').value===arguments[0]",
        vec![json!(provider)],
        "account edit did not select its saved provider",
    )
    .await?;
    b.ensure_args(
        "return document.querySelector('[aria-label=\"Account credential\"]').value===arguments[0]",
        vec![json!(credential)],
        "account edit did not select its saved AI credential",
    )
    .await?;
    b.ensure_js("const a=document.querySelector('[aria-label=\"Account name\"]').getBoundingClientRect();const b=document.querySelector('[aria-label=\"Account provider\"]').getBoundingClientRect();return Math.abs(a.top-b.top)<1&&Math.abs(a.height-b.height)<1","account name and provider inputs are misaligned").await?;
    b.click("Refresh configuration").await?;
    for (field, value) in [
        ("Account provider", provider),
        ("Account credential", credential),
    ] {
        b.wait_args("return document.querySelector('[aria-label=\"'+arguments[0]+'\"]')?.value===arguments[1]",vec![json!(field),json!(value)],"refresh lost saved account binding").await?;
    }
    b.click("Cancel").await?;
    b.wait_js(
        "return !!document.querySelector('.settings-list')",
        "account cancel did not return to list",
    )
    .await?;
    Ok(())
}

pub async fn profile_tabs(b: &Browser) -> Result {
    assert_eq!(b.js("return [...document.querySelectorAll('.profile-tabs [role=tab]')].map(e=>e.textContent)").await?,json!(["Harnesses","Approval Policies","Session Permissions","Execution Target","Network Access","Skills","Secrets","MCP Servers","Agent tools"]));
    b.click("Execution Target").await?;
    b.wait_js(
        "return !document.querySelector('#profile-panel-execution').hidden",
        "execution target tab did not open",
    )
    .await?;
    b.ensure_js("return document.querySelector('input[name=\"execution-target\"]:checked')?.value==='local'","current execution target was not selected").await?;
    b.click("Network Access").await?;
    b.ensure_js("return document.querySelector('input[name=\"network-access\"]:checked')?.value==='unrestricted'","current network setting was not selected").await?;
    b.ensure_js(
        "return document.querySelector('input[name=\"network-access\"][value=disabled]').disabled",
        "local process offered unenforceable network isolation",
    )
    .await?;
    b.click("Harnesses").await?;
    b.ensure_js(
        "return [...document.querySelectorAll('.profile-panel')].filter(e=>!e.hidden).length===1",
        "profile tabs left multiple panels visible",
    )
    .await?;
    Ok(())
}

pub async fn preferences_conflict(b: &Browser) -> Result {
    let selected = b
        .text_js("return document.querySelector('[aria-label=\"Default profile\"]').value")
        .await?;
    b.patched(r"window.__preferenceRace={original:window.fetch,advanced:false};window.fetch=function(input,init){
        const probe=window.__preferenceRace;const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;
        const method=init?.method||input.method||'GET';if(method==='PUT'&&path==='/api/v1/me/preferences'&&!probe.advanced){
            probe.advanced=true;const replay=typeof input==='string'?input:input.clone();return probe.original.call(window,input,init).then(response=>{
            if(!response.ok)throw new Error('Could not advance preferences revision');return probe.original.call(window,replay,init);});}
        return probe.original.call(this,input,init);};",
        "if(window.__preferenceRace){window.fetch=window.__preferenceRace.original;delete window.__preferenceRace;}",async || {
            b.click("Save preferences").await?;
            b.wait_js("return [...document.querySelectorAll('.me-preferences button')].some(b=>b.textContent==='Reload preferences')","preference conflict lacked recovery").await?;
            b.click("Reload preferences").await?;
            b.wait_args("return document.querySelector('[aria-label=\"Default profile\"]')?.value===arguments[0]",vec![json!(selected)],"preference reload lost selected profile").await?;
            b.click("Save preferences").await?;
            b.wait_js("return document.querySelector('.me-preferences')?.textContent.includes('Preferences saved')","preference conflict did not recover with refreshed revision").await?;Ok(())
        }).await
}
