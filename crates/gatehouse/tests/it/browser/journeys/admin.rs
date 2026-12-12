use super::{
    super::model::{Browser, Result},
    open_record,
};

pub async fn run(b: &Browser) -> Result {
    b.click("Users").await?;
    b.click("Add user").await?;
    b.fill(".settings form input:not([type=password])", "browser-other")
        .await?;
    b.click("Save user").await?;
    b.wait_js(
        "return document.querySelector('.settings-list')?.textContent.includes('browser-other')",
        "user creation failed",
    )
    .await?;
    open_record(b, "browser-other", true, false).await?;
    b.wait_js("return [...document.querySelectorAll('.settings details summary')].some(e=>e.textContent==='Reset password')","password reset form missing").await?;
    b.js("[...document.querySelectorAll('.settings details summary')].find(e=>e.textContent==='Reset password').click()").await?;
    b.js("for(const label of document.querySelectorAll('.settings details label')){if(label.textContent.startsWith('New password')||label.textContent.startsWith('Confirm new password')){const e=label.querySelector('input');e.value='mock-user-reset-password';e.dispatchEvent(new Event('input',{bubbles:true}));}}").await?;
    b.click("Reset password").await?;
    b.wait_js(
        "return document.querySelector('.settings').textContent.includes('Password reset.')",
        "admin password reset failed",
    )
    .await?;
    Ok(())
}
