use super::super::{
    files::wait_file,
    model::{Browser, Result},
};
use serde_json::json;
use thirtyfour::By;

pub async fn run(b: &Browser) -> Result {
    b.click("Workspace").await?;
    b.wait_js(
        "return document.querySelector('.file-list')?.textContent.includes('hello.txt')",
        "workspace listing missing",
    )
    .await?;
    b.js("[...document.querySelectorAll('.file-list button')].find(b=>b.textContent.includes('hello.txt')).click()").await?;
    b.wait_js("return document.querySelector('.workspace-editor .code-view')?.textContent.includes('Workspace fixture contents')","file editor contents missing").await?;
    b.click("Close editor").await?;
    b.wait_js(
        "return !document.querySelector('.workspace-editor')",
        "file editor did not close",
    )
    .await?;
    let upload = b.fixture.output.join("uploaded.txt");
    std::fs::write(&upload, "Browser upload contents\n")?;
    b.driver
        .find(By::Css(".file-upload input"))
        .await?
        .send_keys(upload.to_str().ok_or("upload path encoding")?)
        .await?;
    b.wait_js("return [...document.querySelectorAll('button')].some(b=>b.textContent.trim()==='Upload file')","file picker failed").await?;
    b.click("Upload file").await?;
    wait_file(&b.fixture.workspace.join("uploaded.txt"), None).await?;
    assert_eq!(
        std::fs::read_to_string(b.fixture.workspace.join("uploaded.txt"))?,
        "Browser upload contents\n"
    );
    b.click("Usage").await?;
    b.wait_js("return [...document.querySelectorAll('.usage-observation')].filter(e=>e.textContent.includes('Latest report:')).length===2&&[...document.querySelectorAll('.usage-observation')].some(e=>e.textContent.includes('reported totals'))","both native token observations missing").await?;
    b.wait_js("return [...document.querySelectorAll('.account-usage .usage-window')].some(e=>e.textContent.includes('five hour')&&e.querySelector('progress')?.value===4200)&&[...document.querySelectorAll('.account-usage .usage-window')].some(e=>e.textContent.includes('seven day')&&e.querySelector('progress')?.value===1700)","native subscription windows missing").await?;
    b.ensure_js(
        "return document.querySelector('.usage')?.textContent.includes('Unknown')",
        "missing reasoning token counter must remain unknown",
    )
    .await?;
    assert_eq!(b.js("const total=[...document.querySelectorAll('.usage-observation')].find(e=>e.querySelector('h3')?.textContent==='Claude reported totals');return [...total.querySelectorAll('dd')].map(e=>e.textContent)").await?,json!(["14","6","22","4","Unknown"]),"completed Claude totals missing or double-counted");
    b.click("Files").await?;
    for (name, width) in [("desktop", 1440), ("phone", 390), ("small-phone", 320)] {
        if name == "desktop" {
            b.viewport(width).await?;
        } else {
            b.phone_viewport(width).await?;
        }
        if name == "phone" {
            b.click("← Conversation").await?;
        }
        b.ensure_js(
                "const bounds=s=>document.querySelector(s)?.getBoundingClientRect();const mic=bounds('.voice-trigger'),send=bounds('.composer-actions .send');return !!(mic && send && Math.abs((mic.y+mic.height/2)-(send.y+send.height/2))<4 && send.right<=innerWidth);",
                "Send and microphone must share a row inside the viewport",
            ).await?;
        b.screenshot(&format!("{name}.png")).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            "workbench overflow",
        )
        .await?;
        if name == "phone" {
            drawer_survives_height_change(b, width).await?;
        }
    }
    b.viewport(1440).await?;
    b.js("if(!document.querySelector('.session-sidebar'))document.querySelector('[aria-label=\"Toggle sessions\"]').click()").await?;
    b.click("Workspace").await?;
    b.wait_js(
        "return !!document.querySelector('.file-list')",
        "files did not reopen for editor journey",
    )
    .await?;
    Ok(())
}

// A phone's window changes height as its toolbar hides; only the change to phone width closes the drawer.
async fn drawer_survives_height_change(b: &Browser, width: u32) -> Result {
    let toggle = "document.querySelector('[aria-label=\"Toggle sessions\"]').click()";
    b.js(toggle).await?;
    b.wait_js(
        "return !!document.querySelector('.session-sidebar')",
        "phone drawer did not open",
    )
    .await?;
    b.viewport_size(width, 700).await?;
    // The terminal splitter's limit follows the height, so it shows the app rendered the resize.
    b.wait_js(
        "return document.querySelector('#resize-terminal')?.getAttribute('aria-valuemax')==='350'",
        "app did not handle the height change",
    )
    .await?;
    b.async_js(
        "const done=arguments[0];requestAnimationFrame(()=>requestAnimationFrame(()=>done(null)))",
    )
    .await?;
    b.ensure_js(
        "return !!document.querySelector('.session-sidebar')",
        "a height change at phone width closed the session drawer",
    )
    .await?;
    b.js(toggle).await?;
    b.wait_js(
        "return !document.querySelector('.session-sidebar')",
        "phone drawer did not close",
    )
    .await?;
    b.viewport_size(width, 900).await
}
