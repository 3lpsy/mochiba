use super::super::model::{Browser, Result};
use serde_json::{Value, json};
use std::time::Duration;

async fn count(b: &Browser, missing: Option<&str>) -> Result<Value> {
    b.js_args("return window.__reauthProbe.requests.filter(p=>arguments[0]?p.startsWith('/api/v1/sessions/'+arguments[0]):p==='/api/v1/catalog/sessions'||p.startsWith('/api/v1/sessions/')).length",vec![json!(missing)]).await
}
async fn navigate(b: &Browser, path: &str) -> Result {
    b.js_args(
        "history.pushState(null,'',arguments[0]);dispatchEvent(new PopStateEvent('popstate'));",
        vec![json!(path)],
    )
    .await?;
    Ok(())
}

pub async fn run(b: &Browser) -> Result {
    let original = b.text_js("return location.pathname").await?;
    assert!(
        original.starts_with("/sessions/"),
        "reauth requires an existing session"
    );
    let prior = b
        .text_js("return document.querySelector('[aria-label=\"Message the agent\"]').value")
        .await?;
    let draft = "Keep this draft while signing in again.";
    b.fill("[aria-label=\"Message the agent\"]", draft).await?;
    b.patched(r"window.__reauthProbe={original:window.fetch,requests:[],missing:null};window.fetch=function(input,init){const probe=window.__reauthProbe;const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;probe.requests.push(path);if(probe.missing&&path.startsWith('/api/v1/sessions/'+probe.missing)){return Promise.resolve(new Response(JSON.stringify({error:'resource unavailable'}),{status:404,headers:{'Content-Type':'application/json'}}));}return probe.original.call(this,input,init);};window.__reauthLogout=null;(async()=>{try{const me=await window.__reauthProbe.original.call(window,'/api/v1/browser/me',{credentials:'same-origin'});if(!me.ok)throw new Error('identity lookup failed');const identity=await me.json();const logout=await window.__reauthProbe.original.call(window,'/api/v1/browser/logout',{method:'POST',credentials:'same-origin',body:'null',headers:{'X-CSRF-Token':identity.csrf_token,'Content-Type':'application/json'}});window.__reauthLogout=logout.ok?'ok':'failed: HTTP '+logout.status;}catch(error){window.__reauthLogout='failed: '+error.name+': '+error.message;}})();",
    "if(window.__reauthProbe){window.fetch=window.__reauthProbe.original;delete window.__reauthProbe;}delete window.__reauthLogout",async ||{
        b.wait_js("return window.__reauthLogout!==null","logout request did not finish").await?;
        b.ensure_js("return window.__reauthLogout==='ok'","logout request failed").await?;
        b.wait_js("return !!document.querySelector('[aria-label=\"Sign in again\"]')","expired cookie did not show reauth overlay").await?;
        tokio::time::sleep(Duration::from_millis(500)).await;let paused=count(b,None).await?;
        tokio::time::sleep(Duration::from_millis(3300)).await;assert_eq!(count(b,None).await?,paused,"polling continued under reauthentication overlay");
        b.ensure_args("return document.querySelector('[aria-label=\"Message the agent\"]').value===arguments[0]",vec![json!(draft)],"reauth unmounted the draft").await?;
        b.fill("[aria-label=\"Sign in again\"] #username","browser-test").await?;
        b.fill("[aria-label=\"Sign in again\"] #password","browser-fixture-password-123").await?;b.click("Sign in").await?;
        b.wait_js("return !document.querySelector('[aria-label=\"Sign in again\"]')","reauth did not finish").await?;
        b.wait_args("return window.__reauthProbe.requests.filter(p=>p==='/api/v1/catalog/sessions'||p.startsWith('/api/v1/sessions/')).length>arguments[0]",vec![paused],"polling did not resume after login").await?;
        b.ensure_args("return document.querySelector('[aria-label=\"Message the agent\"]').value===arguments[0]",vec![json!(draft)],"login lost the draft").await?;
        let missing="01900000-0000-7000-8000-000000000001";
        b.js_args("window.__reauthProbe.missing=arguments[0]",vec![json!(missing)]).await?;
        navigate(b,&format!("/sessions/{missing}")).await?;
        b.wait_args("return window.__reauthProbe.requests.some(p=>p.startsWith('/api/v1/sessions/'+arguments[0]))",vec![json!(missing)],"missing session was never requested").await?;
        tokio::time::sleep(Duration::from_millis(500)).await;let stopped=count(b,Some(missing)).await?;
        tokio::time::sleep(Duration::from_millis(3300)).await;assert_eq!(count(b,Some(missing)).await?,stopped,"missing session kept polling after 404");
        navigate(b,&original).await?;b.wait_args("return document.querySelector('[aria-label=\"Message the agent\"]')?.value===arguments[0]",vec![json!(draft)],"returning from missing session lost draft").await?;
        b.fill("[aria-label=\"Message the agent\"]",&prior).await?;
        b.wait_js("return !!document.querySelector('.file-list')","files did not resume after returning to session").await?;Ok(())
    }).await
}
