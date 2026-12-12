use super::super::model::{Browser, Result};
use base64::Engine;
use serde_json::json;
use thirtyfour::{By, Key};

async fn paste(b: &Browser) -> Result {
    b.css_click("textarea[aria-label='Message the agent']")
        .await?;
    b.driver
        .action_chain()
        .key_down(Key::Control)
        .send_keys("v")
        .key_up(Key::Control)
        .perform()
        .await?;
    Ok(())
}

async fn clipboard(b: &Browser) -> Result {
    b.driver.enter_default_frame().await?;
    b.driver
        .cdp()
        .send_raw("Page.bringToFront", json!({}))
        .await?;
    b.css_click("textarea[aria-label='Message the agent']")
        .await?;
    b.wait_js(
        "return document.hasFocus()",
        "main document focus before clipboard",
    )
    .await?;
    let origin = b.js("return location.origin").await?;
    b.driver
        .cdp()
        .send_raw(
            "Browser.grantPermissions",
            json!({"origin":origin,"permissions":["clipboardReadWrite","clipboardSanitizedWrite"]}),
        )
        .await?;
    let expected = b.text_js("return document.querySelector('.conversation > .transcript .conversation-turn .agent-message .markdown').textContent.trim()").await?;
    b.css_click(".conversation > .transcript .conversation-turn .copy-reply")
        .await?;
    b.wait_js("return document.querySelector('.conversation > .transcript .reply-copy [role=status]')?.textContent==='Reply copied.'", "copy did not confirm the reply").await?;
    assert_eq!(
        b.async_js(
            "navigator.clipboard.readText().then(arguments[0], error=>arguments[0](String(error)))"
        )
        .await?,
        expected,
        "clipboard did not contain the agent reply alone"
    );
    let bytes = std::fs::read(b.fixture.root.join("ci/webui/fixtures/reconnect.png"))?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    b.fill("[aria-label=\"Message the agent\"]", "Clipboard draft")
        .await?;
    let result=b.driver.execute_async("const [data,done]=arguments;navigator.clipboard.write([new ClipboardItem({'image/png':new Blob([Uint8Array.from(atob(data),c=>c.charCodeAt(0))],{type:'image/png'})})]).then(()=>done(null),error=>done(String(error)))",vec![json!(data)]).await?.json().clone();
    assert!(result.is_null(), "clipboard write failed: {result}");
    paste(b).await?;
    b.wait_js(
        "return !!document.querySelector('.attachment img')?.naturalWidth",
        "native clipboard image was not attached",
    )
    .await?;
    b.ensure_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Clipboard draft'","clipboard image lost draft").await?;
    b.driver
        .find(By::Css("button[aria-label^='Remove ']"))
        .await?
        .click()
        .await?;
    b.fill("[aria-label=\"Message the agent\"]", "").await?;
    let result=b.async_js("navigator.clipboard.writeText('Plain clipboard text').then(()=>arguments[0](null),error=>arguments[0](String(error)))").await?;
    assert!(result.is_null(), "clipboard write failed: {result}");
    paste(b).await?;
    b.wait_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Plain clipboard text'","normal text paste was intercepted").await?;
    Ok(())
}

pub async fn run(b: &Browser) -> Result {
    clipboard(b).await?;
    b.open_composer_controls().await?;
    b.wait_js("return !!document.querySelector('[aria-label=\"Effort\"] option[value=high]')&&!document.querySelector('[aria-label=\"Effort\"]').disabled","effort capabilities missing").await?;
    b.patched(r#"window.__receiptRace={reads:0,pending:false};const original=window.fetch.bind(window);window.__receiptFetch=original;window.fetch=async(input,init)=>{const url=new URL(typeof input==='string'?input:input.url,location.href);const method=init?.method||(typeof input==='string'?'GET':input.method);if(method==='POST'&&/\/sessions\/[^/]+\/commands$/.test(url.pathname)&&!window.__receiptRace.used){window.__receiptRace.used=true;window.__receiptRace.pending=true;await new Promise(resolve=>setTimeout(resolve,1800));window.__receiptRace.pending=false;}if(method==='GET'&&/\/sessions\/[^/]+\/commands\/[^/]+$/.test(url.pathname)&&window.__receiptRace.pending){window.__receiptRace.reads++;return new Response('{"error":"resource unavailable"}',{status:404,headers:{'content-type':'application/json'}});}return original(input,init);};"#,
        "window.fetch=window.__receiptFetch;delete window.__receiptFetch;delete window.__receiptRace",async ||{
            b.native_choose("[aria-label=\"Effort\"]","high").await?;
            b.wait_js("return document.querySelector('[aria-label=\"Effort\"]').value==='high'&&!document.querySelector('[aria-label=\"Effort\"]').disabled","effort change did not receive acknowledgment").await?;
            b.ensure_js("return window.__receiptRace.reads>0","pending command receipt race was not exercised").await?;Ok(())
        }).await?;
    for policy in ["untrusted", "full_access", "on_request"] {
        b.native_choose("[aria-label=\"Permissions\"]", policy)
            .await?;
        b.wait_args("return document.querySelector('[aria-label=\"Permissions\"]').value===arguments[0]&&!document.querySelector('[aria-label=\"Permissions\"]').disabled",vec![json!(policy)],"permission change did not receive acknowledgment").await?;
    }
    let before = b
        .js("return document.querySelector('[aria-label=\"Effort\"]').getBoundingClientRect().top")
        .await?;
    b.css_click(".control-help > button").await?;
    assert_eq!(
        b.js(
            "return document.querySelector('[aria-label=\"Effort\"]').getBoundingClientRect().top"
        )
        .await?,
        before,
        "opening help moved controls"
    );
    b.css_click(".control-help > button").await?;
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Wait for Stop control test",
    )
    .await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.transcript').textContent.includes('Waiting for cancellation.')&&!document.querySelector('.stop-control').disabled","cancellable response did not start").await?;
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Keep this draft after stopping",
    )
    .await?;
    b.click("Stop").await?;
    b.wait_js(
        "return !!document.querySelector('dialog.stop-confirm[open]')",
        "Stop confirmation missing",
    )
    .await?;
    b.click("Keep working").await?;
    b.ensure_js(
        "return !document.querySelector('.stop-control').disabled",
        "canceling Stop interrupted response",
    )
    .await?;
    b.click("Stop").await?;
    b.click("Stop response").await?;
    b.wait_js("return document.querySelector('.transcript').textContent.includes('Response stopped.')&&document.querySelector('.stop-control').disabled&&!document.querySelector('.control-status')","Stop did not finish active response").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Keep this draft after stopping'","Stop lost draft").await?;
    b.open_composer_controls().await?;
    b.native_choose("[aria-label=\"Effort\"]", "").await?;
    b.wait_js(
        "return !document.querySelector('[aria-label=\"Effort\"]').disabled",
        "effort reset not confirmed",
    )
    .await?;
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Continue after stopping",
    )
    .await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.transcript').textContent.includes('Continue after stopping')&&document.querySelector('[aria-label=\"Message the agent\"]').value==='';","session did not continue after Stop").await?;
    b.viewport(390).await?;
    b.ensure_not_js(
        "return document.documentElement.scrollWidth>innerWidth",
        "session controls overflow on phone",
    )
    .await?;
    b.viewport(1440).await?;
    Ok(())
}
