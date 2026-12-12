use super::{
    super::model::{Browser, Result},
    terminal_tabs,
};
use serde_json::json;
use thirtyfour::Key;

pub async fn run(b: &Browser) -> Result {
    let path = b.js("return location.pathname").await?;
    let terminal=b.js("return document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]')?.id??null").await?;
    if !terminal.is_null() {
        terminal_recovery(b).await?;
        terminal_tabs::run(b).await?;
        b.click("Terminal").await?;
        b.ensure_js(
            "return document.querySelector('.terminal-dock').classList.contains('panel-hidden')",
            "hiding terminal failed",
        )
        .await?;
        b.click("Terminal").await?;
        assert_eq!(b.js("return document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]').id").await?,terminal,"hiding terminal replaced the PTY");
    }
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Keep chat while editing",
    )
    .await?;
    b.click("Files").await?;
    b.wait_js("return [...document.querySelectorAll('.file-list button')].some(b=>b.textContent.includes('hello.txt'))","workspace file missing").await?;
    b.js("[...document.querySelectorAll('.file-list button')].find(b=>b.textContent.includes('hello.txt')).click()").await?;
    b.wait_js(
        "return !!document.querySelector('.workspace-view:not(.panel-hidden) .workspace-editor')",
        "file tab did not open",
    )
    .await?;
    b.click("Edit").await?;
    b.fill("[aria-label=\"File contents\"]", "Unsent editor draft")
        .await?;
    b.click("Usage").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"File contents\"]').value==='Unsent editor draft'","switching workspace tabs reset the editor").await?;
    b.click("hello.txt").await?;
    b.phone_viewport(390).await?;
    b.ensure_not_js(
        "return document.documentElement.scrollWidth>innerWidth",
        "phone editor overflow",
    )
    .await?;
    b.click("← Conversation").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Keep chat while editing'","phone return lost chat draft").await?;
    b.click("Workspace").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"File contents\"]').value==='Unsent editor draft'","phone workspace return lost file draft").await?;
    b.viewport(1440).await?;
    b.click("+ New").await?;
    b.wait_js("return [...document.querySelector('[aria-label=\"Profile\"]').options].some(o=>o.value&&!o.disabled)&&!!document.querySelector('[aria-label=\"Profile\"]').value","new session profile missing").await?;
    let selected = b
        .text_js("return document.querySelector('[aria-label=\"Profile\"]').value")
        .await?;
    b.native_select("[aria-label=\"Profile\"]", &selected)
        .await?;
    b.fill("[aria-label=\"Message the agent\"]", "New session draft")
        .await?;
    b.click("Refresh setup").await?;
    b.wait_args(
        "return document.querySelector('[aria-label=\"Profile\"]').value===arguments[0]",
        vec![json!(selected)],
        "configuration refresh changed profile",
    )
    .await?;
    b.driver.back().await?;
    b.wait_args(
        "return location.pathname===arguments[0]",
        vec![path],
        "return to session failed",
    )
    .await?;
    b.wait_js("return document.querySelector('[aria-label=\"File contents\"]')?.value==='Unsent editor draft'","session switch lost editor draft").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Keep chat while editing'","session switch lost conversation draft").await?;
    if !terminal.is_null() {
        assert_eq!(b.js("return document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]').id").await?,terminal,"session switch replaced terminal");
    }
    b.click("Workspace").await?;
    b.click("Close editor").await?;
    b.click("Discard changes").await?;
    b.fill("[aria-label=\"Message the agent\"]", "").await?;
    b.js("if(!document.querySelector('.session-sidebar'))document.querySelector('[aria-label=\"Toggle sessions\"]').click()").await?;
    Ok(())
}

async fn terminal_recovery(b: &Browser) -> Result {
    b.js("[...document.querySelectorAll('.terminal-toolbar button')].find(b=>b.textContent==='Reconnect')?.click()").await?;
    b.wait_js(
        "return document.querySelector('.terminal-toolbar')?.textContent.includes('Connected')",
        "terminal did not recover after signing in",
    )
    .await?;
    b.terminal_command(".terminal-screen", "printf 'RECOVERY_%s\\n' before")
        .await?;
    b.wait_js(
        "return document.querySelector('.terminal-screen').textContent.includes('RECOVERY_before')",
        "terminal command before interruption failed",
    )
    .await?;
    let prior=b.js("return document.querySelector('.terminal-screen').textContent.split('RECOVERY_before').length").await?;
    // Live terminal output streams over SSE, so fail the next terminal input/output fetch with 503
    // and trigger a Ctrl+C input to exercise transport failure, Reconnect, and cursor preservation.
    b.patched(r"window.__terminalFetch=window.fetch;window.__terminalFailed=false;window.fetch=function(input,init){const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;if(!window.__terminalFailed&&/\/terminals\/[^/]+(\/input)?$/.test(path)){window.__terminalFailed=true;return Promise.resolve(new Response(JSON.stringify({error:'temporary terminal interruption'}),{status:503,headers:{'Content-Type':'application/json'}}));}return window.__terminalFetch.call(this,input,init);};",
        "window.fetch=window.__terminalFetch;delete window.__terminalFetch;delete window.__terminalFailed",async || {
            b.click("Ctrl+C").await?;
            b.wait_js("return [...document.querySelectorAll('.terminal-toolbar button')].some(b=>b.textContent==='Reconnect')","terminal transport failure had no recovery action").await?;
            b.click("Reconnect").await?;b.wait_js("return document.querySelector('.terminal-toolbar').textContent.includes('Connected')","terminal reconnect failed").await?;
            assert_eq!(b.js("return document.querySelector('.terminal-screen').textContent.split('RECOVERY_before').length").await?,prior,"terminal replay duplicated prior output");
            b.terminal_command(".terminal-screen","printf 'RECOVERY_%s\\n' after").await?;
            b.wait_js("return document.querySelector('.terminal-screen').textContent.includes('RECOVERY_after')","terminal command after reconnect failed").await?;Ok(())
        }).await
}

pub async fn select_model(b: &Browser, value: &str) -> Result {
    b.css_click("button[aria-label=\"Model\"]").await?;
    b.wait_js(
        "return document.activeElement?.getAttribute('role')==='listbox'",
        "model menu did not receive keyboard focus",
    )
    .await?;
    b.css_click(&format!(".styled-model-menu [data-model={}]", json!(value)))
        .await?;
    assert_eq!(
        b.text_js("return document.querySelector('.model-name').textContent")
            .await?,
        value,
        "model menu selection was lost"
    );
    b.ensure_js(
        "return document.activeElement?.getAttribute('aria-label')==='Model'",
        "model selection did not restore focus",
    )
    .await
}

pub async fn composer_controls(b: &Browser) -> Result {
    let before = b
        .js("return document.querySelector('.model-name').textContent")
        .await?;
    b.css_click("button[aria-label=\"Model\"]").await?;
    b.wait_js(
        "return document.activeElement?.getAttribute('role')==='listbox'",
        "model menu focus missing",
    )
    .await?;
    b.screenshot("composer-menu-desktop.png").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Down)
        .send_keys(Key::Escape)
        .perform()
        .await?;
    b.ensure_js("return document.activeElement?.getAttribute('aria-label')==='Model'&&document.querySelector('.styled-model-menu').hidden","Escape did not close model picker and restore focus").await?;
    assert_eq!(
        b.js("return document.querySelector('.model-name').textContent")
            .await?,
        before,
        "Escape changed the model"
    );
    b.ensure_js("return !!document.querySelector('.attach-control input[aria-label=\"Attach files\"]')&&!!document.querySelector('.topbar button[aria-label=\"Terminal\"]')&&!document.querySelector('.composer-actions button[aria-label=\"Terminal\"]')","composer action placement or attachment accessible name missing").await?;
    for width in [320, 390, 768, 1024, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("composer overflow at {width}"),
        )
        .await?;
    }
    b.ensure_js("const transcript=document.querySelector('.transcript');const composer=document.querySelector('.composer-inner');const rect=composer.getBoundingClientRect();const area=transcript.getBoundingClientRect();return rect.left>=area.left&&rect.right<=area.right&&rect.width<=821","composer exceeded conversation reading width").await
}
