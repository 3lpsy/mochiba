use super::super::model::{Browser, Result};
use std::{
    fs,
    process::{Command, Stdio},
};
use thirtyfour::Key;

pub async fn run(b: &Browser) -> Result {
    let workspace = &b.fixture.workspace;
    let git = |args: &[&str]| -> Result {
        let status = Command::new("git")
            .args(args)
            .current_dir(workspace)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(format!("fixture git failed: {args:?}").into());
        }
        Ok(())
    };
    git(&["init", "-b", "review"])?;
    let tracked = workspace.join("review-change.txt");
    fs::write(&tracked, "baseline\n")?;
    git(&["add", "review-change.txt"])?;
    git(&[
        "-c",
        "user.name=Browser fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-m",
        "Fixture baseline",
    ])?;
    fs::write(&tracked, "staged revision\n")?;
    git(&["add", "review-change.txt"])?;
    fs::write(&tracked, "working revision\n")?;
    fs::write(workspace.join("review-new.txt"), "new file contents\n")?;
    fs::write(workspace.join(".env"), "fixture-private-marker\n")?;
    b.js("document.querySelector('[aria-label=\"Workspace\"][aria-expanded=false]')?.click()")
        .await?;
    b.wait_js(
        "return !!document.querySelector('[aria-label=\"Workspace\"][aria-expanded=true]')",
        "workspace did not open",
    )
    .await?;
    b.click("Workspace").await?;
    b.wait_js("return document.querySelector('.worktree-summary .worktree-ref')?.textContent==='review' && document.querySelector('.worktree-state')?.textContent.includes('changed file')","desktop worktree summary did not report the current branch and changes").await?;
    b.css_click(".worktree-summary").await?;
    b.ensure_js("return !!document.querySelector('.workspace-tabs [aria-selected=true]')?.textContent.includes('Changes')","worktree summary did not open Changes").await?;
    b.wait_js(
        "return document.querySelectorAll('.change-row').length>=3",
        "Git changes did not arrive through runtime",
    )
    .await?;
    b.ensure_not_js(
        "return document.querySelector('.changed-files')?.textContent.includes('.env')",
        "protected Git path exposed",
    )
    .await?;
    select(b, "review-change.txt", "Staged").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"File diff\"]')?.textContent.includes('+staged revision')",
        "staged diff missing",
    )
    .await?;
    b.ensure_js(
        "return document.querySelector('.review-branch').textContent==='Staged'",
        "staged diff mislabeled",
    )
    .await?;
    select(b, "review-change.txt", "Working tree").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"File diff\"]')?.textContent.includes('+working revision')",
        "working-tree diff missing",
    )
    .await?;
    let word_changes = "return document.querySelector('.diff-removed mark')?.textContent==='staged' && document.querySelector('.diff-added mark')?.textContent==='working' && document.querySelector('.diff-added code')?.textContent==='working revision'";
    b.ensure_js(
        word_changes,
        "unified patch lost word changes or unchanged source",
    )
    .await?;
    b.click("Split").await?;
    b.wait_js(
        word_changes,
        "split patch lost word changes or unchanged source",
    )
    .await?;
    b.css_click(".review-patch.split .diff-added button")
        .await?;
    b.wait_js(
        "return document.activeElement?.matches('.diff-note textarea')",
        "line comment did not receive keyboard focus",
    )
    .await?;
    b.driver
        .action_chain()
        .send_keys(Key::Escape)
        .perform()
        .await?;
    b.wait_js("return !document.querySelector('.diff-note') && document.activeElement?.matches('.diff-added .line-anchor')", "dismissing a line comment lost its patch position").await?;
    b.driver
        .action_chain()
        .send_keys(Key::Enter)
        .perform()
        .await?;
    b.fill(".diff-note textarea", "Explain this change").await?;
    b.click("Add to draft").await?;
    b.wait_js("return document.querySelector('#composer-message').value.includes('review-change.txt:1') && document.querySelector('#composer-message').value.includes('Explain this change')", "inline comment did not reach the editable draft").await?;
    b.fill("#composer-message", "").await?;
    b.viewport(390).await?;
    b.ensure_not_js(
        "return document.documentElement.scrollWidth>innerWidth",
        "phone Git panel overflow",
    )
    .await?;
    b.viewport(1440).await?;
    b.click("Open file").await?;
    b.wait_js("return document.querySelector('.workspace-view:not(.panel-hidden) .workspace-editor')?.textContent.includes('review-change.txt')","changed file did not open in editor").await?;
    b.click("Close editor").await?;
    b.click("Changes").await?;
    b.wait_js(
        "return !!document.querySelector('.change-row')",
        "Git list did not return",
    )
    .await?;
    select(b, "review-new.txt", "Working tree").await?;
    b.wait_js(
        "return document.querySelector('.file-change')?.textContent.includes('New file. Open it')",
        "untracked file did not offer content review",
    )
    .await?;
    fs::write(tracked, "refreshed revision\n")?;
    b.click("Refresh changes").await?;
    b.wait_js(
        "return document.querySelectorAll('.change-row').length>=3",
        "Git refresh did not complete",
    )
    .await?;
    select(b, "review-change.txt", "Working tree").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"File diff\"]')?.textContent.includes('+refreshed revision')",
        "Git refresh kept stale patch",
    )
    .await?;
    b.click("Files").await?;
    Ok(())
}
async fn select(b: &Browser, path: &str, scope: &str) -> Result {
    b.click("Choose changed file").await?;
    b.click(&format!("Review {path} ({scope})")).await
}
