use super::super::model::{Browser, Result};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    b.js("document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=\"false\"]')?.click()").await?;
    for label in ["Settings", "Workspaces", "New workspace"] {
        b.click(label).await?;
    }
    b.wait_js("return !!document.querySelector('.workspace-form')&&!document.querySelector('.workspace-form button[type=submit]').disabled","workspace options missing").await?;
    b.fill(".workspace-form input[type=text]", "Private Git project")
        .await?;
    b.click("Git repository").await?;
    b.fill(
        "[aria-label=\"Workspace repository URL\"]",
        "https://example.com/team/private.git",
    )
    .await?;
    b.js("document.querySelector('.workspace-profiles input').click()")
        .await?;
    b.click("Create Git secret").await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Git secret repository URL\"]')",
        "Git secret form missing",
    )
    .await?;
    b.ensure_args("return document.querySelector('[aria-label=\"Git secret repository URL\"]').value===arguments[0]",vec![json!("https://example.com/team/private.git")],"Git repository prefill differs").await?;
    b.wait_js(
        "return !!document.querySelector('input[aria-label^=\"Secret profile\"]:checked')",
        "prefilled Git profile scope missing",
    )
    .await?;
    b.fill("[aria-label=\"Secret name\"]", "Private Git token")
        .await?;
    b.fill("[aria-label=\"Git username\"]", "oauth2").await?;
    b.fill(
        "[aria-label=\"Git access token\"]",
        "synthetic-browser-git-token",
    )
    .await?;
    b.click("Save secret").await?;
    b.wait_js(
        "return !!document.querySelector('.workspace-form')",
        "workspace draft not restored",
    )
    .await?;
    b.ensure_js("return document.querySelector('.workspace-form input[type=text]').value==='Private Git project'","workspace draft title differs").await?;
    b.wait_js("return [...document.querySelectorAll('.workspace-form select')].some(e=>e.selectedOptions[0]?.textContent==='Private Git token')","created secret not selected").await?;
    b.ensure_not_js(
        "return document.body.textContent.includes('synthetic-browser-git-token')",
        "secret leaked into page text",
    )
    .await?;
    b.js("const route=document.querySelector('[aria-label=\"Git acquisition route\"]');route.value='gatehouse';route.dispatchEvent(new Event('change',{bubbles:true}))").await?;
    b.ensure_js("return document.querySelector('[aria-label=\"Git acquisition route\"]').value==='gatehouse'","Git acquisition route differs").await?;
    b.click("Create workspace").await?;
    b.wait_js("return !document.querySelector('.workspace-form')&&document.body.textContent.includes('Private Git project')","private Git definition rejected").await?;
    Ok(())
}
