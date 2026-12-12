use super::super::model::{Browser, Result};

pub async fn run(b: &Browser) -> Result {
    b.viewport(1440).await?;
    b.driver.goto(&b.fixture.origin).await?;
    b.wait_js(
        "return !!document.querySelector('#username')",
        "login did not render",
    )
    .await?;
    b.fill("#username", "browser-test").await?;
    b.fill("#password", "browser-fixture-password-123").await?;
    b.click("Sign in").await?;
    b.wait_js("return !!document.querySelector('.app')", "login failed")
        .await?;
    b.wait_js("return [...document.querySelector('.session-config select').options].some(option=>option.value&&!option.disabled&&!option.text.includes('Loading'))","profile catalog unavailable").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Permissions\"]')?.value==='full_access'",
        "new session did not default to authorized Full Access",
    )
    .await?;
    for width in [320, 390, 1024, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("overflow at {width}"),
        )
        .await?;
    }
    b.open_composer_controls().await?;
    b.native_select("[aria-label=\"Permissions\"]", "on_request")
        .await?;
    b.fill("textarea", "Check the workspace").await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.transcript')?.textContent.includes('Browser fixture reply')","mock provider reply missing").await?;
    b.wait_js("return document.querySelector('.reasoning')?.textContent.includes('Planning fixture turn 1.')","provider thinking missing").await?;
    b.wait_js("return document.querySelector('.turn-summary')?.textContent.includes('Completed fixture turn 1.')","turn summary missing").await?;
    b.ensure_js("return [...document.querySelectorAll('.reasoning')].filter(e=>e.textContent.includes('Planning fixture turn 1.')).length===1","thinking was duplicated").await
}
