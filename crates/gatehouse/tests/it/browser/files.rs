use super::model::{Browser, Result};
use std::{path::Path, time::Duration};

pub async fn wait_file(path: &Path, expected: Option<&str>) -> Result {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let matches = match expected {
            Some(value) => std::fs::read_to_string(path).is_ok_and(|text| text.contains(value)),
            None => path.is_file(),
        };
        if matches {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("workspace file did not settle: {}", path.display()).into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn editor(b: &Browser) -> Result {
    b.click("Files").await?;
    b.click("New file").await?;
    b.fill("[aria-label=\"New filename\"]", "created.rs")
        .await?;
    b.click("Create file").await?;
    wait_file(&b.fixture.workspace.join("created.rs"), None).await?;
    b.wait_js("return [...document.querySelectorAll('.file-list button')].some(b=>b.textContent.includes('created.rs'))","created file not listed").await?;
    b.js("[...document.querySelectorAll('.file-list button')].find(b=>b.textContent.includes('created.rs')).click()").await?;
    b.wait_js(
        "return !!document.querySelector('.workspace-view:not(.panel-hidden) .workspace-editor')",
        "persistent editor tab not opened",
    )
    .await?;
    b.click("Edit").await?;
    b.fill(
        "[aria-label=\"File contents\"]",
        "fn main() { println!(\"Saved from browser\"); }\n",
    )
    .await?;
    b.click("Save file").await?;
    wait_file(
        &b.fixture.workspace.join("created.rs"),
        Some("Saved from browser"),
    )
    .await?;
    b.wait_js("return [...document.querySelectorAll('.workspace-editor button')].some(b=>b.textContent==='Close editor'&&!b.disabled)&&document.querySelector('.workspace-editor').textContent.includes('Saved')","save acknowledgment missing").await?;
    b.fill("[aria-label=\"File contents\"]", "unsaved draft")
        .await?;
    b.click("Close editor").await?;
    b.wait_js("return document.querySelector('.discard-confirm')?.textContent.includes('Discard unsaved')","dirty close was not guarded").await?;
    b.click("Keep editing").await?;
    b.ensure_js(
        "return document.querySelector('[aria-label=\"File contents\"]').value==='unsaved draft'",
        "draft lost",
    )
    .await?;
    b.click("Close editor").await?;
    b.click("Discard changes").await?;
    b.wait_js(
        "return !document.querySelector('.workspace-editor')",
        "discard did not close",
    )
    .await?;
    Ok(())
}
