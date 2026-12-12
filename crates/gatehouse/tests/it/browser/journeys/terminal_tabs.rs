use super::super::model::{Browser, Result};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    let original = b
        .js("return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) textarea').id")
        .await?;
    b.css_click("[aria-label=\"New terminal\"]").await?;
    b.wait_js("return document.querySelectorAll('.terminal-tab-rail [role=tab]').length===2 && document.querySelector('.terminal-grid:not(.terminal-tab-hidden) .terminal-toolbar').textContent.includes('Connected')","second terminal did not connect").await?;
    let grid = ".terminal-grid:not(.terminal-tab-hidden)";
    b.terminal_command(
        &format!("{grid} .terminal-screen"),
        "export TERMINAL_SLOT=second; printf 'SLOT_%s\\n' \"$TERMINAL_SLOT\"",
    )
    .await?;
    b.wait_args(
        "return document.querySelector(arguments[0]).textContent.includes('SLOT_second')",
        vec![json!(grid)],
        "second shell did not execute",
    )
    .await?;
    ensure_idle_backoff(b).await?;
    b.css_click("[aria-label=\"Split terminal into columns\"]")
        .await?;
    b.css_click("[aria-label=\"Split terminal into rows\"]")
        .await?;
    b.wait_args("const panes=[...document.querySelectorAll(arguments[0]+' .terminal-toolbar')];return panes.length===4&&panes.every(p=>p.textContent.includes('Connected'))",vec![json!(grid)],"four split shells did not connect").await?;
    b.terminal_command(
        &format!("{grid} .terminal-panel:nth-child(2) .terminal-screen"),
        "printf 'ISOLATED_%s\\n' \"${TERMINAL_SLOT:-empty}\"",
    )
    .await?;
    b.wait_args("return document.querySelector(arguments[0]+' .terminal-panel:nth-child(2)').textContent.includes('ISOLATED_empty')",vec![json!(grid)],"split shells shared shell state").await?;
    let size=b.js("return parseFloat(getComputedStyle(document.querySelector('.terminal-screen')).fontSize)").await?.as_f64().ok_or("invalid font size")?;
    b.css_click("[aria-label=\"Increase terminal font size\"]")
        .await?;
    b.wait_args("return [...document.querySelectorAll('.terminal-screen')].every(e=>parseFloat(getComputedStyle(e).fontSize)===arguments[0])",vec![json!(size+1.0)],"font increase did not apply to all terminals").await?;
    b.css_click("[aria-label=\"Decrease terminal font size\"]")
        .await?;
    b.css_click(".terminal-tab-rail [role=tab]:first-child")
        .await?;
    assert_eq!(
        b.js(
            "return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) textarea').id"
        )
        .await?,
        original,
        "tab switching replaced original shell"
    );
    b.css_click(".terminal-tab-rail [role=tab]:nth-child(2)")
        .await?;
    b.css_click("[aria-label=\"New terminal\"]").await?;
    b.wait_js(
        "return document.querySelectorAll('.terminal-tab-rail [role=tab]').length===3",
        "third tab missing",
    )
    .await?;
    b.css_click("[aria-label=\"Close terminal\"]").await?;
    b.wait_js("return document.querySelector('.terminal-tab-rail [aria-selected=true]').textContent==='Terminal 2'","closing tab did not select previous").await?;
    b.viewport(390).await?;
    b.ensure_not_js(
        "return document.documentElement.scrollWidth>innerWidth",
        "terminal splits overflow phone viewport",
    )
    .await?;
    b.viewport(1440).await?;
    b.css_click("[aria-label=\"Close terminal\"]").await?;
    b.wait_js(
        "return document.querySelectorAll('.terminal-tab-rail [role=tab]').length===1",
        "split tab did not close",
    )
    .await?;
    assert_eq!(
        b.js(
            "return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) textarea').id"
        )
        .await?,
        original,
        "closing splits replaced original shell"
    );
    Ok(())
}

async fn ensure_idle_backoff(b: &Browser) -> Result {
    let counts = b.async_js(r"
        const done = arguments[arguments.length - 1];
        const hidden = document.querySelector('.terminal-tab-hidden textarea').id.replace('terminal-input-', '');
        let visiblePolls = 0, hiddenPolls = 0;
        const observer = new PerformanceObserver(list => {
            for (const entry of list.getEntries()) {
                const url = new URL(entry.name);
                if (!url.pathname.includes('/terminals/') || !url.searchParams.has('after')) continue;
                if (url.pathname.endsWith('/' + hidden)) hiddenPolls++;
                else visiblePolls++;
            }
        });
        observer.observe({type:'resource'});
        setTimeout(() => { observer.disconnect(); done([visiblePolls, hiddenPolls]); }, 2400);
    ").await?;
    let visible = counts[0].as_u64().ok_or("missing visible poll count")?;
    let hidden = counts[1].as_u64().ok_or("missing hidden poll count")?;
    // Connected terminals stream over SSE (0 idle REST polls); fallback polling must still back off.
    assert!(
        visible <= 10 && hidden <= 6,
        "idle terminal polls over 2.4 seconds: visible {visible}, hidden {hidden}"
    );
    Ok(())
}
