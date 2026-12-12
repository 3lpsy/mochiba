use super::super::model::{Browser, Result};
use serde_json::json;

pub async fn open_record(b: &Browser, name: &str, edit: bool, profile: bool) -> Result {
    b.wait_args("const row=[...document.querySelectorAll('.record-link')].find(e=>e.querySelector('strong')?.textContent===arguments[0]);if(!row)return false;row.click();return true",vec![json!(name)],&format!("record row unavailable: {name}")).await?;
    b.wait_js(
        "return !!document.querySelector('.record-details')",
        "record details missing",
    )
    .await?;
    b.ensure_not_js(
        "return !!document.querySelector('.settings form')",
        "edit form leaked onto read-only detail page",
    )
    .await?;
    b.ensure_js(
        "return !location.pathname.endsWith('/edit')",
        "list skipped the detail page",
    )
    .await?;
    if edit {
        b.click(if profile { "Edit profile" } else { "Edit" })
            .await?;
        b.wait_js("return location.pathname.endsWith('/edit')&&!!document.querySelector('.settings form')","dedicated edit route missing").await?;
    }
    Ok(())
}
