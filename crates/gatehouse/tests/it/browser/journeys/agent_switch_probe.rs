use super::super::model::{Browser, Result};
use serde_json::{Value, json};

pub(super) async fn delayed_accounts(b: &Browser) -> Result {
    b.patched("window.__accountLoading={original:window.fetch,release:null};window.fetch=function(input,init){const probe=window.__accountLoading;const path=new URL(typeof input==='string'?input:input.url,location.href).pathname;if(path==='/api/v1/providers')return new Promise((resolve,reject)=>{probe.release=()=>probe.original.call(window,input,init).then(resolve,reject);});return probe.original.call(this,input,init);};",
        "if(window.__accountLoading){window.fetch=window.__accountLoading.original;window.__accountLoading.release?.();delete window.__accountLoading;}",async || {
            b.click("Switch agent").await?;b.wait_js("return typeof window.__accountLoading.release==='function'","account provider request was not intercepted").await?;
            b.wait_js("const s=document.querySelector('.agent-switch-dialog [aria-label=\"Provider account\"]');return s?.disabled&&s.value==='__accounts_pending__'&&s.selectedOptions[0]?.textContent==='Loading accounts…'","loading accounts exposed selectable runtime default").await?;
            b.ensure_js("return document.querySelector('.agent-switch-dialog .switch-actions button.primary')?.disabled","preview enabled before account setup completed").await?;
            b.js("window.__accountLoading.release();window.__accountLoading.release=null").await?;
            b.wait_js("const s=document.querySelector('.agent-switch-dialog [aria-label=\"Provider account\"]');return s&&!s.disabled&&s.value!=='__accounts_pending__'","account selection remained disabled after setup").await?;Ok(())
        }).await
}
pub(super) fn process(text: &str) -> Result<&str> {
    let value = text
        .split_once("Process: ")
        .ok_or("missing fixture process marker")?
        .1;
    let end = value
        .find(|c: char| !c.is_ascii_hexdigit() || c.is_ascii_uppercase())
        .unwrap_or(value.len());
    if end == 0 {
        return Err("invalid fixture process marker".into());
    }
    Ok(&value[..end])
}
pub(super) fn turn(text: &str) -> Result<u32> {
    let value = text
        .split_once("fixture turn ")
        .ok_or("missing fixture turn")?
        .1;
    let end = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    Ok(value[..end].parse()?)
}

pub(super) async fn conversation(b: &Browser, id: &str) -> Result<Value> {
    b.data_request(
        "GET",
        &format!("/api/v1/sessions/{id}/conversation"),
        Value::Null,
    )
    .await
}
pub(super) async fn reply(b: &Browser, marker: &str) -> Result<String> {
    let marker = format!("Marker: {marker}.");
    b.wait_args(
        "return [...document.querySelectorAll('.conversation > .transcript .agent-message')].find(e=>e.textContent.includes(arguments[0])&&e.closest('.conversation-turn')?.querySelector('.turn-summary'))?.textContent",
        vec![json!(marker)],
        "completed fixture reply missing",
    ).await?.as_str().map(str::to_owned).ok_or_else(|| "missing fixture reply".into())
}

pub(super) async fn confirm_reviewed(
    b: &Browser,
    harness: &str,
    model: Option<&str>,
    retained: bool,
) -> Result {
    let heading = if retained {
        "Resume a previous agent session"
    } else {
        "Start a new agent session"
    };
    let mut previous_review = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        b.click("Review switch").await?;
        let review = b.wait_js(
            "const d=document.querySelector('.agent-switch-dialog');return d?.querySelector('dl')?'ready':d?.querySelector('[role=alert]')?.textContent",
            "switch review did not return a preview or an error",
        ).await?;
        let outcome = if review == "ready" {
            b.ensure_args(
                "const norm=s=>String(s??'').toLowerCase().replace(/[^a-z0-9]/g,'');const d=document.querySelector('.agent-switch-dialog'),target=d.querySelector('.switch-target')?.textContent.split(' · ');return d.querySelector('h3')?.textContent===arguments[0]&&norm(target?.[0])===norm(arguments[1])&&target.at(-1)===arguments[2]&&d.querySelector('dl').textContent.includes('Additional input estimate')",
                vec![json!(heading), json!(harness), json!(model.filter(|m| !m.is_empty()).unwrap_or("Provider default"))],
                "switch preview differs from requested agent or history transfer",
            ).await?;
            let plan = b
                .text_js("return document.querySelector('.agent-switch-dialog').textContent")
                .await?;
            if previous_review
                .as_ref()
                .is_some_and(|previous| previous != &plan)
            {
                return Err("switch terms changed after the previous confirmation".into());
            }
            previous_review = Some(plan);
            b.click("Confirm switch").await?;
            b.wait_js(
                "const d=document.querySelector('.agent-switch-dialog');return !d?'accepted':d.querySelector('[role=alert]')?.textContent",
                "switch confirmation did not return",
            ).await?
        } else {
            review
        };
        if outcome == "accepted" {
            return Ok(());
        }
        let message = outcome.as_str().unwrap_or("unknown switch response");
        if !message.starts_with("The session changed or is still busy.")
            || tokio::time::Instant::now() >= deadline
        {
            return Err(format!("agent switch failed: {message}").into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}
