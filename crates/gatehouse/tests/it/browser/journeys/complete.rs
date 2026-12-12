use super::{
    super::model::{Browser, Result},
    agent_switch, changes, editor, editor_console, images, management, panel_resize, reauth,
    session_controls, terminal_input, terminal_refresh, usage, workbench, workspace_files,
};

pub async fn run(b: &Browser, workbench_only: bool) -> Result {
    images::run(b).await?;
    terminal_input::run(b).await?;
    workspace_files::run(b).await?;
    reauth::run(b).await?;
    workbench::run(b).await?;
    changes::run(b).await?;
    usage::run(b).await?;
    let context = if b.fixture.editor {
        Some(editor::run(b).await?)
    } else {
        None
    };
    if workbench_only {
        return Ok(());
    }
    session_controls::run(b).await?;
    panel_resize::run(b).await?;
    let route = b.js("return location.pathname").await?;
    management::run(b).await?;
    navigation(b).await?;
    b.js_args(
        "history.pushState({},'',arguments[0]);dispatchEvent(new PopStateEvent('popstate'))",
        vec![route],
    )
    .await?;
    b.wait_js(
        "return !!document.querySelector('.conversation')",
        "conversation did not reopen",
    )
    .await?;
    agent_switch::run(b).await?;
    terminal_refresh::run(b).await?;
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.click("Sign out").await?;
    b.wait_js(
        "return !!document.querySelector('#username')",
        "logout failed",
    )
    .await?;
    let logs = b.driver.get_log("browser").await?;
    let conflict = format!(
        "{}/api/v1/me/preferences - Failed to load resource: the server responded with a status of 409 (Conflict)",
        b.fixture.origin
    );
    let is_conflict = |entry: &thirtyfour::BrowserLogEntry| {
        entry.source.as_deref() == Some("network") && entry.message == conflict
    };
    assert_eq!(
        logs.iter().filter(|entry| is_conflict(entry)).count(),
        1,
        "expected exactly the deliberately injected preference conflict"
    );
    let failures: Vec<_> = logs
        .iter()
        .filter(|e| {
            e.level == "SEVERE"
                && !is_conflict(e)
                && !e.message.contains("401")
                && !editor_console::is_expected(e, context.as_ref())
        })
        .collect();
    assert!(
        failures.is_empty(),
        "unexpected browser errors: {failures:?}"
    );
    Ok(())
}

async fn navigation(b: &Browser) -> Result {
    b.click("Profiles").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('Browser review profile')","management screenshot not ready").await?;
    b.phone_viewport(390).await?;
    b.native_click("Settings pages").await?;
    b.native_click("Accounts").await?;
    b.wait_js("return location.pathname==='/settings/accounts'&&!document.querySelector('.settings-tabs').classList.contains('is-open')","phone settings navigation did not close after choosing page").await?;
    b.native_click("Settings pages").await?;
    b.native_click("Profiles").await?;
    b.wait_js(
        "return location.pathname==='/settings/profiles'",
        "phone settings back to profiles failed",
    )
    .await?;
    for (name, width) in [("management-desktop", 1440), ("management-phone", 390)] {
        if width < 600 {
            b.phone_viewport(width).await?;
        } else {
            b.viewport(width).await?;
        }
        b.screenshot(&format!("{name}.png")).await?;
    }
    b.viewport(1440).await?;
    b.wait_js(
        "return !!document.querySelector('.settings')",
        "settings unavailable",
    )
    .await?;
    b.js("if(!document.querySelector('.session-sidebar'))document.querySelector('[aria-label=\"Toggle sessions\"]').click()").await?;
    Ok(())
}
