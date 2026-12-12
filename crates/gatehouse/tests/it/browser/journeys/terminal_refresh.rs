use super::super::model::{Browser, Result, is_truthy};

pub async fn run(b: &Browser) -> Result {
    b.viewport(1440).await?;
    if !is_truthy(
        &b.js("return !!document.querySelector('.terminal-dock:not(.panel-hidden)')")
            .await?,
    ) {
        b.click("Terminal").await?;
    }
    b.wait_js(
        "return document.querySelector('.terminal-toolbar')?.textContent.includes('Connected')",
        "terminal ready before refresh",
    )
    .await?;
    b.css_click("[aria-label=\"New terminal\"]").await?;
    b.css_click("[aria-label=\"Split terminal into columns\"]")
        .await?;
    b.wait_js("const panes=[...document.querySelectorAll('.terminal-grid:not(.terminal-tab-hidden) .terminal-toolbar')];return panes.length===2&&panes.every(e=>e.textContent.includes('Connected'))","split shells ready").await?;
    b.css_click("[aria-label=\"Increase terminal font size\"]")
        .await?;
    let screen = ".terminal-grid:not(.terminal-tab-hidden) .terminal-screen";
    b.terminal_command(
        screen,
        "export REFRESH_SHELL_STATE=retained; printf 'REFRESH_%s\\n' before",
    )
    .await?;
    b.wait_js("return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) .terminal-screen').textContent.includes('REFRESH_before')","pre-refresh shell command").await?;
    let panes=b.js("return [...document.querySelectorAll('.terminal-drawer:not(.panel-hidden) .terminal-screen')].map(e=>e.id)").await?;
    let font = b
        .js("return getComputedStyle(document.querySelector('.terminal-screen')).fontSize")
        .await?;
    let active = b
        .js("return document.querySelector('.terminal-tab-rail [aria-selected=true]').textContent")
        .await?;
    let route = b.js("return location.pathname").await?;
    let stamp = b.js("return performance.timeOrigin").await?;
    b.ensure_js("return Object.keys(sessionStorage).filter(k=>k.startsWith('mochiba.terminal')).every(k=>!sessionStorage.getItem(k).includes('REFRESH_SHELL_STATE'))","terminal output was persisted in browser storage").await?;
    b.driver.refresh().await?;
    b.wait_args(
        "return performance.timeOrigin!==arguments[0]&&document.readyState==='complete'",
        vec![stamp],
        "page refreshed",
    )
    .await?;
    b.wait_args("return location.pathname===arguments[0]&&!!document.querySelector('.terminal-dock:not(.panel-hidden)')",vec![route],"terminal dock visibility restored").await?;
    b.wait_args("return JSON.stringify([...document.querySelectorAll('.terminal-drawer:not(.panel-hidden) .terminal-screen')].map(e=>e.id))===JSON.stringify(arguments[0])",vec![panes],"refresh replaced terminal identities").await?;
    b.wait_js("return [...document.querySelectorAll('.terminal-drawer:not(.panel-hidden) .terminal-toolbar')].every(e=>e.textContent.includes('Connected'))","restored shells reconnected").await?;
    b.wait_js("return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) .terminal-screen').textContent.includes('REFRESH_before')","refresh lost output previously read by this tab").await?;
    assert_eq!(
        b.js(
            "return document.querySelector('.terminal-tab-rail [aria-selected=true]').textContent"
        )
        .await?,
        active,
        "active terminal tab changed on refresh"
    );
    b.ensure_args("return [...document.querySelectorAll('.terminal-screen')].every(e=>getComputedStyle(e).fontSize===arguments[0])",vec![font],"terminal font changed on refresh").await?;
    b.terminal_command(screen, "printf 'RESTORED_%s\\n' \"$REFRESH_SHELL_STATE\"")
        .await?;
    b.wait_js("return document.querySelector('.terminal-grid:not(.terminal-tab-hidden) .terminal-screen').textContent.includes('RESTORED_retained')","refresh started a new shell instead of reattaching").await?;
    b.css_click("[aria-label=\"Decrease terminal font size\"]")
        .await?;
    b.css_click("[aria-label=\"Close terminal\"]").await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    Ok(())
}
