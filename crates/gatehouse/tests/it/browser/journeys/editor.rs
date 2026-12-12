use super::super::{
    files::wait_file,
    model::{Browser, Result, is_truthy},
};
use serde_json::json;
use std::time::Duration;
use thirtyfour::{By, Key};

pub struct Context {
    pub prefix: String,
    pub closed_at: i64,
    pub workspace: String,
}

async fn control(b: &Browser, key: &str) -> Result {
    b.driver
        .action_chain()
        .key_down(Key::Control)
        .send_keys(key)
        .key_up(Key::Control)
        .perform()
        .await?;
    Ok(())
}
async fn insert(b: &Browser, text: &str) -> Result {
    b.keys(&text.replace('\n', "\u{e007}")).await
}
async fn enter(b: &Browser) -> Result {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut last = String::new();
    loop {
        let result = async {
            b.driver.enter_default_frame().await?;
            b.driver
                .find(By::Css(".ide-view:not(.panel-hidden) iframe"))
                .await?
                .enter_frame()
                .await?;
            b.js("return !!document.querySelector('.monaco-workbench')")
                .await
        }
        .await;
        match result {
            Ok(value) if is_truthy(&value) => return Ok(()),
            Err(error) => last = error.to_string(),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("VS Code workbench did not load: {last}").into());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub async fn run(b: &Browser) -> Result<Context> {
    if !b.fixture.editor {
        return Err("real editor purpose requires MOCHIBA_BROWSER_EDITOR_EXECUTABLE".into());
    }
    std::fs::write(
        b.fixture.workspace.join("browser-ide-typescript.ts"),
        "const count: number = \"wrong\";\n",
    )?;
    if !is_truthy(
        &b.js("return !!document.querySelector('.workspace-tabs')?.getClientRects().length")
            .await?,
    ) {
        b.click("Workspace").await?;
    }
    b.click("IDE").await?;
    b.wait_long(
        "return !!document.querySelector('.ide-view:not(.panel-hidden) iframe')",
        "real browser editor did not launch",
    )
    .await?;
    let prefix = b
        .text_js("return document.querySelector('.ide-view:not(.panel-hidden) iframe').src")
        .await?;
    let result = inside(b).await;
    let returned = b.driver.enter_default_frame().await;
    match (result, returned) {
        (Err(error), Err(cleanup)) => {
            return Err(format!("{error}; restore browser frame: {cleanup}").into());
        }
        (Err(error), _) => return Err(error),
        (Ok(()), Err(error)) => return Err(error.into()),
        _ => {}
    }
    b.screenshot("browser-ide-desktop.png").await?;
    b.ensure_js(
        "return !!document.querySelector('.composer textarea')",
        "agent composer disappeared with IDE open",
    )
    .await?;
    let closed_at = b
        .js("return Date.now()")
        .await?
        .as_i64()
        .ok_or("invalid browser clock")?;
    b.click("Close IDE").await?;
    b.wait_js(
        "return !document.querySelector('.ide-view iframe')",
        "Close IDE did not remove hosted workbench",
    )
    .await?;
    Ok(Context {
        prefix,
        closed_at,
        workspace: b
            .fixture
            .workspace
            .to_str()
            .ok_or("workspace path encoding")?
            .to_owned(),
    })
}

async fn inside(b: &Browser) -> Result {
    enter(b).await?;
    b.wait_js("const trust=[...document.querySelectorAll('a,button')].find(e=>e.textContent.trim()==='Yes, I trust the authors');trust?.click();return !!trust;","VS Code initial workspace trust decision missing").await?;
    quick_open(b, "hello.txt").await?;
    b.wait_js("return [...document.querySelectorAll('.tabs-container .tab')].some(e=>e.textContent.includes('hello.txt'))","workspace file did not open").await?;
    b.wait_js(
        "return !!document.querySelector('.monaco-editor .view-line')?.textContent.trim()",
        "VS Code document content missing",
    )
    .await?;
    b.ensure_js("const input=document.querySelector('.monaco-editor textarea,.monaco-editor [role=textbox],.monaco-editor [contenteditable=true]');input?.focus();return !!input&&document.activeElement===input;","Monaco input could not be focused").await?;
    control(b, "a").await?;
    insert(b, "Saved from the hosted VS Code editor\n").await?;
    control(b, "s").await?;
    let hello = b.fixture.workspace.join("hello.txt");
    wait_file(&hello, Some("Saved from the hosted VS Code editor\n")).await?;
    assert_eq!(
        std::fs::read_to_string(hello)?,
        "Saved from the hosted VS Code editor\n"
    );
    control(b, "`").await?;
    b.wait_js("const trust=[...document.querySelectorAll('a,button')].find(e=>e.textContent.trim()==='Trust Folder & Continue');if(trust){trust.click();return false;}if(document.body.innerText.includes('Restricted Mode'))return false;const input=document.querySelector('.xterm-helper-textarea');input?.focus();return !!input&&document.activeElement===input;","VS Code terminal input could not be focused").await?;
    b.wait_js("return !!document.querySelector('.terminal-command-decoration.codicon-terminal-decoration-incomplete')","VS Code shell prompt did not become ready").await?;
    insert(b, "printf editor-terminal > browser-ide-terminal.txt").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Enter)
        .perform()
        .await?;
    let terminal = b.fixture.workspace.join("browser-ide-terminal.txt");
    wait_file(&terminal, Some("editor-terminal")).await?;
    assert_eq!(std::fs::read_to_string(terminal)?, "editor-terminal");
    quick_open(b, "browser-ide-typescript.ts").await?;
    b.wait_long(
        "return !!document.querySelector('.monaco-editor .squiggly-error')",
        "TypeScript language service did not report fixture type error",
    )
    .await?;
    b.keys("\u{e038}").await?;
    b.wait_js("return document.body.innerText.includes(\"Type 'string' is not assignable to type 'number'\")","TypeScript diagnostic detail missing").await?;
    Ok(())
}
async fn quick_open(b: &Browser, file: &str) -> Result {
    control(b, "p").await?;
    b.wait_js(
        "return !!document.querySelector('.quick-input-widget input')",
        "VS Code quick-open missing",
    )
    .await?;
    insert(b, file).await?;
    b.wait_args("return [...document.querySelectorAll('.quick-input-list .monaco-list-row')].some(e=>e.textContent.includes(arguments[0]))",vec![json!(file)],"workspace file search missing").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Enter)
        .perform()
        .await?;
    Ok(())
}
