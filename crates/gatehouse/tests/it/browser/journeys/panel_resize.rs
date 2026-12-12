use super::super::model::{Browser, Result};
use thirtyfour::Key;

pub async fn run(b: &Browser) -> Result {
    b.viewport(1440).await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    if !super::super::model::is_truthy(
        &b.js("return !!document.querySelector('#workspace-panel')?.getClientRects().length")
            .await?,
    ) {
        b.click("Workspace").await?;
    }
    b.wait_js(
        "return !!document.querySelector('#resize-workspace')",
        "workspace splitter missing",
    )
    .await?;
    b.ensure_not_js(
        "return !!document.querySelector('[aria-label=\"Workspace width\"]')",
        "old panel width widget remains",
    )
    .await?;
    b.drag("#resize-sessions", 420, 350).await?;
    b.wait_js(
        "return document.querySelector('#sessions-panel').getBoundingClientRect().width>400",
        "left pointer resize failed",
    )
    .await?;
    b.focus_key("#resize-sessions", Key::End).await?;
    b.ensure_js("return Math.abs(document.querySelector('#sessions-panel').getBoundingClientRect().width-innerWidth*.33)<2","left maximum exceeded").await?;
    b.focus_key("#resize-workspace", Key::End).await?;
    b.ensure_js("return document.querySelector('#workspace-panel').getBoundingClientRect().width<=innerWidth*.33+1","right maximum exceeded").await?;
    b.focus_key("#resize-sessions", Key::Home).await?;
    b.ensure_js("return Math.abs(document.querySelector('#sessions-panel').getBoundingClientRect().width-234)<1","left minimum changed").await?;
    if !super::super::model::is_truthy(
        &b.js("return !!document.querySelector('.terminal-dock:not(.panel-hidden)')")
            .await?,
    ) {
        b.click("Terminal").await?;
    }
    b.wait_js(
        "return !!document.querySelector('#resize-terminal')?.getClientRects().length",
        "terminal splitter missing",
    )
    .await?;
    b.focus_key("#resize-terminal", Key::End).await?;
    b.ensure_js("return Math.abs(document.querySelector('.terminal-dock:not(.panel-hidden)').getBoundingClientRect().height-innerHeight*.5)<2","terminal max height incorrect").await?;
    b.drag("#resize-terminal", 700, 790).await?;
    b.ensure_js("return document.querySelector('.terminal-dock:not(.panel-hidden)').getBoundingClientRect().height>=159","terminal minimum violated").await?;
    b.ensure_not_js(
        "return document.documentElement.hasAttribute('data-panel-resizing')",
        "drag cursor lock leaked",
    )
    .await?;
    b.ensure_js(
        "return JSON.parse(localStorage.getItem('mochiba.panel-sizes.v1')).left===234",
        "panel sizes not persisted",
    )
    .await?;
    b.viewport(1024).await?;
    b.wait_js("return Number(document.querySelector('#resize-workspace').getAttribute('aria-valuemax'))===Math.round(innerWidth*.33)","ARIA resize limits stayed stale").await?;
    b.ensure_js("return document.querySelector('#workspace-panel').getBoundingClientRect().width<=innerWidth*.33+1","resize did not clamp saved width").await?;
    b.viewport(390).await?;
    b.wait_js(
        "return !document.querySelector('#resize-workspace')?.getClientRects().length",
        "phone splitters remained interactive",
    )
    .await?;
    b.ensure_not_js(
        "return document.documentElement.scrollWidth>innerWidth",
        "phone resize overflow",
    )
    .await?;
    b.viewport(1440).await?;
    b.wait_js("return Math.abs(document.querySelector('.detail-sidebar').getBoundingClientRect().width - innerWidth*.33)<2", "desktop workspace width was lost after resizing").await?;
    Ok(())
}
