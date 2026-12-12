use super::super::{
    files::wait_file,
    model::{Browser, Result, is_truthy},
};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    b.click("Terminal").await?;
    b.wait_js(
        "return document.querySelector('.terminal-toolbar')?.textContent.includes('Connected')",
        "terminal did not connect",
    )
    .await?;
    b.js("document.querySelector('.terminal-screen').focus()")
        .await?;
    b.keys("printf 'browser-terminal-ok\\n'\u{e007}").await?;
    b.wait_js("return document.querySelector('.terminal-screen')?.textContent.includes('browser-terminal-ok')","PTY keyboard command missing").await?;
    b.js_args("const data=new DataTransfer();data.setData('text/plain',arguments[0]);document.querySelector('.terminal-screen').dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));",vec![json!("printf 'paste-terminal-ok\\n'\r")]).await?;
    b.wait_js("return document.querySelector('.terminal-screen')?.textContent.includes('paste-terminal-ok')","terminal paste failed").await?;
    let sidebar = is_truthy(
        &b.js("return !!document.querySelector('.session-sidebar')")
            .await?,
    );
    b.phone_viewport(390).await?;
    // The lower section scrolls on a short viewport, so bring the terminal into view before hit-testing it.
    b.wait_js("const e=document.querySelector('.terminal-screen');e?.scrollIntoView({block:'center'});const r=e?.getBoundingClientRect();return r?.height>0&&r.width>0&&e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))","mobile terminal layout did not settle").await?;
    b.css_click(".terminal-screen").await?;
    b.wait_js("return document.activeElement?.matches('textarea[aria-label=\"Terminal mobile keyboard input\"]')","terminal tap did not focus mobile keyboard input").await?;
    b.js_args("const e=document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]');e.value=arguments[0];e.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertText'}));",vec![json!(" printf 'mobile-input-ok\\n' > mobile-input.txt\n")]).await?;
    wait_file(&b.fixture.workspace.join("mobile-input.txt"), None).await?;
    assert_eq!(
        std::fs::read_to_string(b.fixture.workspace.join("mobile-input.txt"))?,
        "mobile-input-ok\n"
    );
    b.ensure_js("return document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]').value===' '","mobile input sentinel was not reset").await?;
    b.js_args("const e=document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]');e.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));e.value=arguments[0];e.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertCompositionText',isComposing:true}));",vec![json!(" printf x >> ime-input.txt\n")]).await?;
    assert!(
        !b.fixture.workspace.join("ime-input.txt").exists(),
        "IME input sent before composition committed"
    );
    b.js("const e=document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]');e.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));e.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertText'}));").await?;
    wait_file(&b.fixture.workspace.join("ime-input.txt"), None).await?;
    b.js("const e=document.querySelector('[aria-label=\"Terminal mobile keyboard input\"]');e.value=' printf done > ime-finished.txt\\n';e.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertText'}));").await?;
    wait_file(&b.fixture.workspace.join("ime-finished.txt"), None).await?;
    assert_eq!(
        std::fs::read_to_string(b.fixture.workspace.join("ime-input.txt"))?,
        "x",
        "IME composition sent more than once"
    );
    b.viewport(1440).await?;
    if sidebar {
        b.js("document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()")
            .await?;
        b.wait_js(
            "return !!document.querySelector('.session-sidebar')",
            "session sidebar did not reopen",
        )
        .await?;
    }
    b.js("document.querySelector('[aria-label=\"Close terminal\"]').click()")
        .await?;
    b.wait_js(
        "return !document.querySelector('.terminal-panel')",
        "terminal did not close",
    )
    .await?;
    b.click("Terminal").await?;
    b.wait_js(
        "return document.querySelector('.terminal-toolbar')?.textContent.includes('Connected')",
        "terminal did not reopen",
    )
    .await?;
    Ok(())
}
