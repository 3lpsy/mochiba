use super::super::model::{Browser, Result};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.click("Settings").await?;
    b.click("Networking").await?;
    b.click("New policy").await?;
    b.wait_js(
        "return !!document.querySelector('.network-form')",
        "policy form missing",
    )
    .await?;
    b.fill(
        "[aria-label=\"Network policy name\"]",
        "Browser restricted network",
    )
    .await?;
    b.click("Add HTTPS / L7 rule").await?;
    b.wait_js(
        "return document.querySelectorAll('.egress-rule-card').length===1",
        "first egress rule missing",
    )
    .await?;
    b.fill(
        ".egress-rule-card:nth-of-type(1) input[placeholder=\"api.anthropic.com\"]",
        "example.com",
    )
    .await?;
    b.click("Add HTTPS / L7 rule").await?;
    b.wait_js(
        "return document.querySelectorAll('.egress-rule-card').length===2",
        "second egress rule missing",
    )
    .await?;
    b.fill(
        ".egress-rule-card:nth-of-type(2) input[placeholder=\"api.anthropic.com\"]",
        "blocked.example.com",
    )
    .await?;
    b.click("Add HTTPS / L7 rule").await?;
    b.wait_js(
        "return document.querySelectorAll('.egress-rule-card').length===3",
        "third egress rule missing",
    )
    .await?;
    b.select(
        ".egress-rule-card:nth-of-type(3) .egress-rule-grid select",
        "deny",
    )
    .await?;
    b.fill(
        ".egress-rule-card:nth-of-type(3) input[placeholder=\"api.anthropic.com\"]",
        "blocked.example.com",
    )
    .await?;
    for width in [390, 1440] {
        b.viewport(width).await?;
        b.ensure_not_js(
            "return document.documentElement.scrollWidth>innerWidth",
            &format!("network rules overflow at {width}"),
        )
        .await?;
    }
    b.click("Save policy").await?;
    b.wait_js("return location.pathname.includes('/policy-')&&!location.pathname.endsWith('/edit')&&!!document.querySelector('.record-details')","policy save failed").await?;
    let route = b.text_js("return location.pathname").await?;
    let policy = route
        .split_once("/policy-")
        .ok_or("missing policy route")?
        .1;
    b.wait_js(
        "return !!document.querySelector('#egress-policy-simulator')",
        "policy simulator missing",
    )
    .await?;
    b.fill("[aria-label=\"Policy test host\"]", "example.com")
        .await?;
    b.fill("[aria-label=\"Policy test addresses\"]", "8.8.8.8")
        .await?;
    b.click("Simulate").await?;
    b.wait_js("return document.querySelector('.egress-sim-result .egress-verdict')?.textContent==='Allowed'","allow preview failed").await?;
    b.fill("[aria-label=\"Policy test host\"]", "blocked.example.com")
        .await?;
    b.click("Simulate").await?;
    b.wait_js("return document.querySelector('.egress-sim-result .egress-verdict')?.textContent==='Denied'","deny preview failed").await?;
    b.click("← Back to list").await?;
    b.click("Service tunnels").await?;
    b.click("New tunnel").await?;
    b.wait_js(
        "return document.querySelector('[aria-label=\"Tunnel policy\"]')?.options.length>1",
        "tunnel choices missing",
    )
    .await?;
    b.fill("[aria-label=\"Tunnel name\"]", "Browser service tunnel")
        .await?;
    b.fill("[aria-label=\"Tunnel host\"]", "example.com")
        .await?;
    b.fill("[aria-label=\"Tunnel port\"]", "443").await?;
    b.select("[aria-label=\"Tunnel protocol\"]", "https")
        .await?;
    let selected = format!("{policy}:1");
    b.select("[aria-label=\"Tunnel policy\"]", &selected)
        .await?;
    let profile=b.text_js("const e=document.querySelector('.network-form .choice-list input');e.click();return e.value").await?;
    b.click("Save tunnel").await?;
    b.wait_js("return location.pathname.includes('/tunnel-')&&!!document.querySelector('.record-details')","tunnel save failed").await?;
    b.click("Edit").await?;
    b.wait_js("return location.pathname.endsWith('/edit')&&!!document.querySelector('[aria-label=\"Tunnel policy\"]')&&document.querySelector('[aria-label=\"Tunnel host\"]')?.value==='example.com'","tunnel edit choices missing").await?;
    b.ensure_js(
        "return document.querySelector('[aria-label=\"Tunnel host\"]').value==='example.com'",
        "saved tunnel host not selected",
    )
    .await?;
    b.ensure_args(
        "return document.querySelector('[aria-label=\"Tunnel policy\"]').value===arguments[0]",
        vec![json!(selected)],
        "saved tunnel policy not selected",
    )
    .await?;
    b.fill(
        "[aria-label=\"Tunnel name\"]",
        "Browser service tunnel edited",
    )
    .await?;
    b.click("Save tunnel").await?;
    b.wait_js("return !location.pathname.endsWith('/edit')&&document.body.textContent.includes('Browser service tunnel edited')","tunnel update failed").await?;
    b.js_args(
        "history.pushState(null,'',arguments[0]);dispatchEvent(new PopStateEvent('popstate'))",
        vec![json!(format!("/settings/profiles/{profile}/edit"))],
    )
    .await?;
    b.wait_js(
        "return !!document.querySelector('.profile-form')",
        "profile edit missing",
    )
    .await?;
    b.click("Network Access").await?;
    b.js("[...document.querySelectorAll('label')].find(e=>e.textContent==='Use a saved network policy').querySelector('input').click()").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Profile network policy\"]')?.options.length>1","profile network policies unavailable").await?;
    b.select("[aria-label=\"Profile network policy\"]", &selected)
        .await?;
    b.js("[...document.querySelectorAll('.profile-panel label')].find(e=>e.textContent.includes('Browser service tunnel edited')).querySelector('input').click()").await?;
    b.click("Save profile").await?;
    b.wait_js(
        "return !document.querySelector('.profile-form')",
        "profile network attachment failed",
    )
    .await?;
    Ok(())
}
