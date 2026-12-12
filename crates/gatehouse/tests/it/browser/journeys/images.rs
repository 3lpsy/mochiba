use super::{
    super::model::{Browser, Result},
    workbench,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use thirtyfour::By;

pub async fn run(b: &Browser) -> Result {
    b.wait_js("return ['fixture-small','fixture-next','fixture-large'].every(model=>[...document.querySelectorAll('.styled-model-menu [data-model]')].some(option=>option.dataset.model===model))","provider model catalog missing").await?;
    workbench::select_model(b, "fixture-next").await?;
    b.wait_js(
        "return !!document.querySelector('.model-apply')",
        "model selection did not enable apply",
    )
    .await?;
    b.ensure_js(
        "return document.querySelector('.send').disabled",
        "send remained enabled before model confirmation",
    )
    .await?;
    b.click("Apply").await?;
    b.wait_js(
        "return !document.querySelector('.model-apply')",
        "model switch was not confirmed",
    )
    .await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Permissions\"]')?.value==='on_request'",
        "selected permissions were not retained at launch",
    )
    .await?;
    workbench::composer_controls(b).await?;
    super::voice::run(b).await?;
    super::mentions::run(b).await?;
    super::scheduled_message::run(b).await?;
    b.js("const data=new DataTransfer(); data.items.add(new File(['Acceptance criteria'], 'notes.md', {type:'text/markdown'})); document.querySelector('.composer').dispatchEvent(new DragEvent('drop',{dataTransfer:data,bubbles:true,cancelable:true}));").await?;
    b.click("Preview notes.md").await?;
    b.wait_js("return document.querySelector('.text-file-preview')?.textContent === 'Acceptance criteria'", "text preview lost file contents").await?;
    b.click("Close preview").await?;
    b.click("Remove notes.md").await?;
    let image = b.fixture.root.join("ci/webui/fixtures/reconnect.png");
    let image_b64 = STANDARD.encode(std::fs::read(&image)?);
    b.driver
        .find(By::Css(".attach-control input"))
        .await?
        .send_keys(image.to_str().ok_or("image path encoding")?)
        .await?;
    b.wait_js(
        "return !!document.querySelector('.attachment img')",
        "image preview missing",
    )
    .await?;
    // The file input resets its value on change so users can re-select the same file; build the
    // drag/paste fixture File from reconnect.png directly instead of reading input.files[0].
    b.js_args(
        "const raw=atob(arguments[0]);const bytes=new Uint8Array(raw.length);for(let i=0;i<raw.length;i++)bytes[i]=raw.charCodeAt(i);window.fixtureImage=new File([bytes],'reconnect.png',{type:'image/png'});const data=new DataTransfer();data.items.add(window.fixtureImage);document.querySelector('.composer').dispatchEvent(new DragEvent('drop',{dataTransfer:data,bubbles:true,cancelable:true}));",
        vec![json!(image_b64)],
    )
    .await?;
    b.wait_js(
        "return document.querySelectorAll('.attachment').length===2",
        "image drop failed",
    )
    .await?;
    b.js("document.querySelector('.attachment:last-child [aria-label^=\"Remove \"]').click()")
        .await?;
    b.wait_js(
        "return document.querySelectorAll('.attachment').length===1",
        "image removal failed",
    )
    .await?;
    b.js("const data=new DataTransfer();data.items.add(window.fixtureImage);document.querySelector('.composer').dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));").await?;
    b.wait_js(
        "return document.querySelectorAll('.attachment').length===2",
        "image paste failed",
    )
    .await?;
    b.js("document.querySelector('.attachment:last-child [aria-label^=\"Remove \"]').click()")
        .await?;
    b.open_composer_controls().await?;
    b.css_click("button[aria-label='Plan mode']").await?;
    b.wait_js(
        "return document.querySelector('.plan-toggle')?.getAttribute('aria-pressed')==='true'",
        "agent did not confirm plan mode",
    )
    .await?;
    b.fill("textarea", "Describe this image").await?;
    b.click("Send ↑").await?;
    b.wait_js(
        "return document.querySelector('.transcript-attachments img, .transcript-images img')?.naturalWidth>0",
        "durable image message missing",
    )
    .await?;
    b.wait_js("return [...document.querySelectorAll('.agent-message')].some(e=>e.textContent.includes('Browser fixture follow-up 2.'))","second agent reply missing before reload").await?;
    b.wait_js("return [...document.querySelectorAll('.turn-summary')].some(e=>e.textContent.includes('Completed fixture turn 2.'))","second turn did not complete").await?;
    b.wait_js("return document.querySelector('.proposed-plan')?.textContent.includes('Browser fixture follow-up 2.')","completed plan did not render").await?;
    b.open_composer_controls().await?;
    b.css_click("button[aria-label='Plan mode']").await?;
    b.wait_js(
        "return document.querySelector('.plan-toggle')?.getAttribute('aria-pressed')==='false'",
        "agent did not exit plan mode",
    )
    .await?;
    b.ensure_js("return [...document.querySelectorAll('.reasoning')].some(e=>e.textContent.includes('Planning fixture turn 2.'))","second turn thinking missing").await?;
    b.js("document.querySelector('.transcript-attachments .media-image-trigger, .transcript-images button').click()")
        .await?;
    b.wait_js(
        "return !!document.querySelector('.media-lightbox, .image-dialog')",
        "full image preview missing",
    )
    .await?;
    b.click("Close").await?;
    b.driver.refresh().await?;
    b.wait_js(
        "return !!document.querySelector('.session-link')",
        "session catalog missing after reload",
    )
    .await?;
    b.wait_js(
        "return document.querySelectorAll('.user-message').length===2",
        "deep link did not restore persisted messages",
    )
    .await?;
    b.wait_js("return [...document.querySelectorAll('.agent-message')].some(e=>e.textContent.includes('Browser fixture follow-up 2.'))","second reply was not persisted").await?;
    b.wait_js("return !!document.querySelector('.proposed-plan') && document.querySelector('.plan-toggle')?.getAttribute('aria-pressed')==='false'","plan card or confirmed mode lost after reload").await?;
    assert!(b.driver.current_url().await?.path().contains("/sessions/"));
    b.click("+ New").await?;
    b.wait_js(
        "return !!document.querySelector('.welcome')",
        "new session did not open",
    )
    .await?;
    b.ensure_js("return document.querySelector('textarea').value===''&&document.querySelectorAll('.attachment').length===0","another session draft leaked").await?;
    b.driver.back().await?;
    b.wait_js(
        "return document.querySelectorAll('.user-message').length===2",
        "browser back did not restore session",
    )
    .await?;
    Ok(())
}
