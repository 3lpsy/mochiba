use super::super::model::{Browser, Result};
use super::agent_switch_probe::{
    confirm_reviewed, conversation, delayed_accounts, process, reply, turn,
};
use serde_json::json;
use std::time::Duration;

pub async fn run(b: &Browser) -> Result {
    let route = b.text_js("return location.pathname").await?;
    let root = route.rsplit('/').next().ok_or("missing session ID")?;
    b.js("if(!document.querySelector('.terminal-dock:not(.panel-hidden)'))[...document.querySelectorAll('button')].find(b=>b.getAttribute('aria-label')==='Terminal').click()").await?;
    b.wait_js(
        "return !!document.querySelector('.terminal-dock .terminal-screen')",
        "conversation terminal missing",
    )
    .await?;
    let terminal = b
        .js("return document.querySelector('.terminal-dock .terminal-screen').id")
        .await?;
    let initial = conversation(b, root).await?;
    let profile = initial["profile_id"].clone();
    let owner = json!({"type":"user","id":initial["owner_id"]});
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let provider = format!("switch-provider-{suffix}");
    let credential = format!("switch-key-{suffix}");
    let account = format!("switch-account-{suffix}");
    b.data_request("PUT",&format!("/api/v1/providers/{provider}"),json!({"expected_revision":null,"value":{"id":provider,"label":"Switch fixture OpenAI","kind":"open_ai_api","enabled":true,"endpoint":null,"endpoints":[],"models":[{"id":"fixture-codex","label":"Fixture Codex"},{"id":"fixture-opencode","label":"Fixture OpenCode"}]}})).await?;
    b.data_request("PUT",&format!("/api/v1/credentials/{credential}"),json!({"expected_revision":null,"value":"mock-switch-browser-only","metadata":{"id":credential,"label":"Switch fixture key","owner":owner,"is_active":true,"allowed_profiles":[profile],"allowed_harnesses":["codex","open_code"],"allowed_environment_names":["OPENAI_API_KEY"],"allowed_deliveries":[{"purpose":"harness_environment","recipient":"provider"}],"ai":{"provider_id":provider,"kind":"api_key"}}})).await?;
    b.data_request("PUT",&format!("/api/v1/provider-accounts/{account}"),json!({"expected_revision":null,"value":{"id":account,"label":"Switch fixture account","provider_id":provider,"owner":owner,"enabled":true,"credential_id":credential,"allowed_profiles":[profile]}})).await?;
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "switch-test:claude-before",
    )
    .await?;
    b.click("Send ↑").await?;
    let before = reply(b, "claude-before").await?;
    let original = conversation(b, root).await?;
    let source = original["active_session_id"].clone();
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Draft preserved across agent switch switch-test:codex-first",
    )
    .await?;
    switch(
        b,
        root,
        &route,
        "codex",
        Some("fixture-codex"),
        false,
        Some(&account),
    )
    .await?;
    let value = conversation(b, root).await?;
    let target = value["children"]
        .as_array()
        .ok_or("missing child sessions")?
        .iter()
        .find(|child| child["session_id"] == source)
        .ok_or("missing original session")?["target"]
        .clone();
    b.click("Terminal").await?;
    b.ensure_not_js(
        "return !!document.querySelector('.terminal-dock:not(.panel-hidden)')",
        "terminal toggle failed while Codex active",
    )
    .await?;
    b.click("Terminal").await?;
    assert_eq!(
        b.js(
            "return document.querySelector('.terminal-dock:not(.panel-hidden) .terminal-screen').id"
        )
        .await?,
        terminal,
        "agent switch replaced workspace terminal"
    );
    b.wait_js("return document.querySelector('[aria-label=\"Message the agent\"]').value==='Draft preserved across agent switch switch-test:codex-first'","switch discarded draft").await?;
    b.click("Send ↑").await?;
    assert!(
        reply(b, "codex-first")
            .await?
            .contains("Codex fixture turn 1. History context: yes."),
        "Codex did not receive context"
    );
    switch(
        b,
        root,
        &route,
        "opencode",
        Some("openai/fixture-opencode"),
        false,
        Some(&account),
    )
    .await?;
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "Continue from Codex switch-test:opencode-first",
    )
    .await?;
    b.click("Send ↑").await?;
    assert!(
        reply(b, "opencode-first")
            .await?
            .contains("OpenCode fixture turn 1. History context: yes."),
        "OpenCode did not receive context"
    );
    switch(
        b,
        root,
        &route,
        target["harness"].as_str().ok_or("missing source harness")?,
        target["model"].as_str(),
        true,
        target["account_id"].as_str(),
    )
    .await?;
    assert_eq!(
        conversation(b, root).await?["active_session_id"],
        source,
        "return opened a new native session"
    );
    assert_eq!(
        b.js("return document.querySelector('.terminal-dock .terminal-screen').id")
            .await?,
        terminal,
        "return replaced workspace terminal"
    );
    b.fill(
        "[aria-label=\"Message the agent\"]",
        "switch-test:claude-return",
    )
    .await?;
    b.click("Send ↑").await?;
    let after = reply(b, "claude-return").await?;
    assert_eq!(
        process(&before)?,
        process(&after)?,
        "return replaced native Claude process"
    );
    assert_eq!(
        turn(&after)?,
        turn(&before)? + 1,
        "native Claude turn counter was not retained"
    );
    assert!(
        after.contains("History context: yes."),
        "return did not receive unseen history"
    );
    b.ensure_js(
        "return !!document.querySelector('.conversation-history')",
        "previous agent history missing",
    )
    .await
}

async fn switch(
    b: &Browser,
    root: &str,
    route: &str,
    harness: &str,
    model: Option<&str>,
    retained: bool,
    account: Option<&str>,
) -> Result {
    b.wait_js(
        "return !document.querySelector('button[aria-label=\"Switch agent\"]').disabled",
        "switch control unavailable",
    )
    .await?;
    b.open_composer_controls().await?;
    if harness == "codex" && !retained {
        delayed_accounts(b).await?;
    } else {
        b.click("Switch agent").await?;
    }
    if retained {
        b.wait_js("const d=document.querySelector('.agent-switch-dialog details');if(!d)return false;d.open=true;return true;","previous agents missing").await?;
        b.wait_args("const norm=s=>String(s??'').toLowerCase().replace(/[^a-z0-9]/g,'');const b=[...document.querySelectorAll('.previous-agent-choice')].find(e=>norm(e.textContent.split(' · ')[0])===norm(arguments[0])&&e.textContent.endsWith(' · '+arguments[1]));if(!b)return false;b.click();return true;",vec![json!(harness),json!(model.filter(|m|!m.is_empty()).unwrap_or("Provider default"))],"retained agent choice missing").await?;
    } else {
        b.wait_args("return !!document.querySelector('[aria-label=\"Switch to agent\"] option[value=\"'+arguments[0]+'\"]')",vec![json!(harness)],"supported agent missing").await?;
        b.native_select("[aria-label=\"Switch to agent\"]", harness)
            .await?;
        b.wait_js("return !!document.querySelector('.agent-switch-dialog [aria-label=\"Provider account\"]')","switch account missing").await?;
        b.native_select(
            ".agent-switch-dialog [aria-label=\"Provider account\"]",
            account.unwrap_or(""),
        )
        .await?;
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            b.native_select("[aria-label=\"Switch to model\"]", "__custom__")
                .await?;
            b.fill("[aria-label=\"Switch custom model\"]", model)
                .await?;
        } else {
            b.native_select("[aria-label=\"Switch to model\"]", "")
                .await?;
        }
    }
    confirm_reviewed(b, harness, model, retained).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let value = conversation(b, root).await?;
        let active = value["children"].as_array().and_then(|children| {
            children
                .iter()
                .find(|c| c["session_id"] == value["active_session_id"])
        });
        if value["transition"].is_null()
            && active
                .and_then(|c| c["target"]["harness"].as_str())
                .is_some_and(|h| h.replace('_', "") == harness)
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("agent transition did not complete".into());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(
        b.text_js("return location.pathname").await?,
        route,
        "switch replaced logical conversation route"
    );
    Ok(())
}
