use super::{
    super::model::{Browser, Result},
    open_record,
};

pub async fn run(b: &Browser) -> Result {
    b.js("document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=\"false\"]')?.click()").await?;
    b.click("Settings").await?;
    b.click("Runtimes").await?;
    b.wait_js("return document.querySelector('.runtime-list')?.textContent.includes('1 orchestrator configured')","local runtime report missing").await?;
    b.ensure_js("return [...document.querySelectorAll('.settings-nav-group a')].map(e=>e.textContent).join('|').includes('Orchestrators|Runtimes|Networking')","runtime navigation order").await?;
    open_record(b, "Local process", false, false).await?;
    b.wait_js(
        "return !!document.querySelector('.runtime-orchestrator')",
        "supporting orchestrator missing",
    )
    .await?;
    b.ensure_js("return document.querySelector('.runtime-detail').textContent.includes('process execution')","reported capability missing").await?;
    b.ensure_js("return document.querySelector('.runtime-detail').textContent.includes('same user has no filesystem or network isolation')","local boundary missing").await?;
    for width in [390, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("runtime detail overflow at {width}"),
        )
        .await?;
    }
    b.click("← All runtimes").await?;
    open_record(b, "Docker", false, false).await?;
    b.wait_js("return document.querySelector('.runtime-detail')?.textContent.includes('No connected record advertises this runtime')","container deployment incorrectly implies Docker runtime").await?;
    b.click("← All runtimes").await?;
    open_record(b, "libvirt / QEMU", false, false).await?;
    b.wait_js("return document.querySelector('.runtime-detail')?.textContent.includes('No connected record advertises this runtime')","libvirt runtime missing from active execution backends").await?;
    b.click("← All runtimes").await?;
    b.js("document.querySelector('.runtime-planned').open=true")
        .await?;
    open_record(b, "In process", false, false).await?;
    b.wait_js("return document.querySelector('.runtime-detail')?.textContent.includes('Not available for session launch')","planned runtime presented as enabled").await?;
    b.ensure_not_js(
        "return !!document.querySelector('.runtime-detail input,.runtime-detail select')",
        "inventory offered runtime configuration",
    )
    .await?;
    b.js("document.querySelector('a[aria-label=\"About Runtimes\"]').click()")
        .await?;
    b.wait_js(
        "return location.pathname==='/explain/runtimes'&&!!document.querySelector('.concept-flow')",
        "runtime explanation missing",
    )
    .await?;
    Ok(())
}
