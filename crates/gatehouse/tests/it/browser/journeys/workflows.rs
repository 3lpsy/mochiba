use super::super::model::{Browser, Result};

pub(super) async fn run(b: &Browser) -> Result {
    b.driver
        .goto(format!("{}/settings/workflows", b.fixture.origin))
        .await?;
    b.wait_js("return [...document.querySelectorAll('button')].some(b=>b.textContent==='New workflow'&&!b.disabled)","workflow settings did not load").await?;
    b.click("New workflow").await?;
    b.fill(".workflow-editor input", "Draft release notes")
        .await?;
    let source=b.wait_js("return [...(document.querySelector('.workflow-editor select')?.options??[])].find(o=>o.value)?.value","no source thread available").await?;
    b.select(
        ".workflow-editor select",
        source.as_str().ok_or("missing session ID")?,
    )
    .await?;
    b.fill(".workflow-step textarea", "Draft a short release note")
        .await?;
    b.click("Add step").await?;
    b.fill(".workflow-step:nth-of-type(2) textarea", "Check the draft")
        .await?;
    b.click("Save workflow").await?;
    b.wait_js(
        "return document.querySelector('.workflow-record h3')?.textContent==='Draft release notes'",
        "saved workflow did not appear",
    )
    .await?;
    for width in [320, 390, 1440] {
        b.viewport(width).await?;
        b.ensure_js(
            "return document.documentElement.scrollWidth<=innerWidth",
            "workflow list overflows the viewport",
        )
        .await?;
    }
    b.click("Run now").await?;
    b.wait_long("return document.querySelector('.workflow-history summary')?.textContent.includes('Completed')","scheduled prompts did not complete").await?;
    b.css_click(".workflow-history summary").await?;
    b.ensure_js("return document.querySelectorAll('.workflow-history li a[href^=\"/sessions/\"]').length===2","missing run evidence").await?;
    b.click("Pause").await?;
    b.click("Archive").await?;
    b.wait_js(
        "return !document.querySelector('.workflow-record')",
        "archive did not remove the workflow",
    )
    .await?;
    b.css_click(".workflow-check input").await?;
    b.wait_js(
        "return document.querySelector('.workflow-record')?.textContent.includes('Restore')",
        "archive history unavailable",
    )
    .await?;
    Ok(())
}
