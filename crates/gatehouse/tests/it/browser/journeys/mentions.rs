use super::super::model::{Browser, Result};

pub(super) async fn run(b: &Browser) -> Result {
    b.fill("#composer-message", "").await?;
    b.css_click("#composer-message").await?;
    b.keys("Read @hello").await?;
    b.wait_js(
        "return document.querySelector('#mention-0')?.textContent.includes('hello.txt')",
        "workspace file suggestion did not appear",
    )
    .await?;
    b.driver
        .action_chain()
        .send_keys(thirtyfour::Key::Tab)
        .perform()
        .await?;
    b.wait_js("return document.activeElement?.id==='composer-message' && document.activeElement.value==='Read @hello.txt '", "Tab did not complete the file reference in the draft").await?;

    b.fill("#composer-message", "Review the branch /sta")
        .await?;
    b.wait_js(
        "return document.querySelector('#mention-0')?.textContent.includes('/stash')",
        "stash completion missing",
    )
    .await?;
    b.js("document.querySelector('#composer-message').dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}))").await?;
    b.wait_js(
        "return document.querySelector('#composer-message').value === ''",
        "stash did not save the draft",
    )
    .await?;
    b.fill("#composer-message", "/rec").await?;
    b.css_click("#mention-0").await?;
    b.wait_js(
        "return document.querySelector('#composer-message').value === 'Review the branch'",
        "recall lost stashed text",
    )
    .await?;
    b.fill("#composer-message", "/goal Review the branch")
        .await?;
    b.click("Send ↑").await?;
    b.wait_js("return document.querySelector('.thread-goal textarea')?.value==='Review the branch' && document.querySelector('#composer-message')?.value===''", "goal command did not open the session goal editor with the draft").await?;
    b.css_click(".thread-goal > button").await?;
    b.fill("#composer-message", "").await?;
    Ok(())
}
