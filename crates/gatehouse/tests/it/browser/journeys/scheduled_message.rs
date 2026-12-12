use super::super::model::{Browser, Result};
use thirtyfour::Key;

pub(super) async fn run(b: &Browser) -> Result {
    b.viewport(390).await?;
    b.css_click("button[aria-label='Command palette']").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Down)
        .perform()
        .await?;
    b.wait_js("const input=document.querySelector('#command-query');const option=document.getElementById(input?.getAttribute('aria-activedescendant'));return document.activeElement===input && option?.getAttribute('aria-selected')==='true' && option.textContent.toLowerCase().includes('settings');","palette arrow navigation did not expose the selected command").await?;
    b.fill("#command-query", "Settings").await?;
    b.wait_js("return document.querySelector('#command-palette[open]')?.textContent.toLowerCase().includes('settings') && document.activeElement.id==='command-query'","palette did not match the command or focus its input").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Escape)
        .perform()
        .await?;
    b.wait_js("return !document.querySelector('#command-palette') && document.activeElement?.getAttribute('aria-label')==='Command palette'","dismissing the palette did not restore keyboard focus").await?;
    b.open_composer_controls().await?;
    b.fill("#composer-message", "Review next week's release notes")
        .await?;
    b.click("Follow-ups").await?;
    b.js("const d=new Date(Date.now()+7200000); d.setMinutes(d.getMinutes()-d.getTimezoneOffset());const field=document.querySelector('.followup-panel input');field.value=d.toISOString().slice(0,16);field.dispatchEvent(new Event('input',{bubbles:true}));").await?;
    b.click("Schedule message").await?;
    b.wait_js("return document.querySelector('.followup-text')?.textContent.includes('release notes') && document.querySelector('#composer-message').value===''", "scheduling did not store the draft").await?;
    b.ensure_js(
        "return document.documentElement.scrollWidth<=innerWidth",
        "follow-up panel overflowed the phone viewport",
    )
    .await?;
    b.click("Follow-ups").await?;
    b.click("Follow-ups").await?;
    b.wait_js(
        "return !!document.querySelector('.followup-text')?.textContent.includes('release notes')",
        "saved follow-up did not reload",
    )
    .await?;
    b.css_click("button[aria-label='Cancel queued message']")
        .await?;
    b.wait_js(
        "return !document.querySelector('.followup-text')",
        "cancelled follow-up stayed in the queue",
    )
    .await?;
    b.click("Follow-ups").await?;
    b.viewport(1440).await?;
    Ok(())
}
