use super::super::model::{Browser, Result};
use serde_json::{Value, json};

pub async fn choose_provider(b: &Browser, name: &str, profile: &str) -> Result<String> {
    b.wait_args("return [...document.querySelectorAll('[aria-label=\"AI credential provider\"] option')].some(o=>o.text===arguments[0])",vec![json!(name)],"AI credential provider unavailable").await?;
    let provider=b.js_args("return [...document.querySelector('[aria-label=\"AI credential provider\"]').options].find(o=>o.text===arguments[0]).value",vec![json!(name)]).await?.as_str().ok_or("provider ID must be text")?.to_owned();
    b.select("[aria-label=\"AI credential provider\"]", &provider)
        .await?;
    b.js_args(
        "document.querySelector('.ai-credential-form input[value=\"'+arguments[0]+'\"]').click()",
        vec![json!(profile)],
    )
    .await?;
    Ok(provider)
}

pub async fn account_use(b: &Browser) -> Result {
    let session_id = b
        .text_js("return location.pathname.split('/').pop()")
        .await?;
    let session = b
        .data_request(
            "GET",
            &format!("/api/v1/sessions/{session_id}"),
            Value::Null,
        )
        .await?["value"]
        .clone();
    let profile = session["start"]["request"]["profile_id"].clone();
    let actor = session["owner_id"].clone();
    let provider = format!("availability-{}", uuid::Uuid::now_v7().simple());
    let credential = format!("availability-{}", uuid::Uuid::now_v7().simple());
    let account = format!("availability-{}", uuid::Uuid::now_v7().simple());
    b.data_request("PUT",&format!("/api/v1/providers/{provider}"),json!({"expected_revision":null,"value":{"id":provider,"label":"Grant test provider","kind":"anthropic_api","endpoint":null,"endpoints":[],"enabled":true,"models":[]}})).await?;
    let secret=b.data_request("PUT",&format!("/api/v1/credentials/{credential}"),json!({"expected_revision":null,"value":"synthetic-use-test","metadata":{"id":credential,"label":"Shareable test key","owner":{"type":"server"},"is_active":true,"ai":{"provider_id":provider,"kind":"api_key"},"allowed_profiles":[profile],"allowed_harnesses":["claude"],"allowed_environment_names":["ANTHROPIC_API_KEY"],"allowed_deliveries":[{"purpose":"harness_environment","recipient":"provider"}]}})).await?;
    let saved=b.data_request("PUT",&format!("/api/v1/provider-accounts/{account}"),json!({"expected_revision":null,"value":{"id":account,"label":"Visible account without use grant","provider_id":provider,"owner":{"type":"server"},"enabled":true,"credential_id":credential,"allowed_profiles":[profile]}})).await?;
    assert_eq!(saved["is_credential_usable"], false);
    b.click("+ New").await?;
    b.js("document.querySelector('.launch-context').open=true")
        .await?;
    b.click("Refresh setup").await?;
    b.wait_js("const s=document.querySelector('[aria-label=\"Provider account\"]');return s&&!s.disabled&&[...s.options].some(o=>o.text.includes('Visible account without use grant')&&o.disabled)&&s.value==='';","visible but ungranted account was offered or auto-selected").await?;
    assert_eq!(
        b.data_request(
            "GET",
            &format!("/api/v1/provider-accounts/{account}/models"),
            Value::Null
        )
        .await?["is_launch_supported"],
        false
    );
    b.data_request("POST",&format!("/api/v1/credentials/{credential}/grants"),json!({"expected_revision":secret["revision"],"value":{"subject":{"type":"user","id":actor},"is_active":true,"expires_at_unix_seconds":null}})).await?;
    b.click("Refresh setup").await?;
    b.wait_js("const s=document.querySelector('[aria-label=\"Provider account\"]');return s&&!s.disabled&&s.selectedOptions[0]?.textContent==='Visible account without use grant'&&!s.selectedOptions[0].disabled","new use grant did not enable and select the sole usable account").await?;
    assert_eq!(
        b.data_request(
            "GET",
            &format!("/api/v1/provider-accounts/{account}/models"),
            Value::Null
        )
        .await?["is_launch_supported"],
        true
    );
    Ok(())
}
