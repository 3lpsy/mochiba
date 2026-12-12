use super::{
    super::model::{Browser, Result},
    open_record,
};
use serde_json::json;

pub async fn run(b: &Browser) -> Result {
    let route = b.text_js("return location.pathname").await?;
    assert!(route.starts_with("/sessions/"));
    b.js(
        "document.querySelector('[aria-label=\"Toggle sessions\"][aria-expanded=false]')?.click()",
    )
    .await?;
    b.click("Settings").await?;
    b.click("Rate Cards").await?;
    b.click("New rate card").await?;
    b.fill("[aria-label=\"Rate card version\"]", "browser-compute-v1")
        .await?;
    b.fill("[aria-label=\"Rate card unit\"]", "compute-credit")
        .await?;
    b.fill("[aria-label=\"Input rate\"]", "2").await?;
    b.fill("[aria-label=\"Output rate\"]", "4").await?;
    b.click("Profiles").await?;
    b.click("Rate Cards").await?;
    b.click("New rate card").await?;
    b.wait_js("return document.querySelector('[aria-label=\"Rate card version\"]')?.value==='browser-compute-v1'","rate card draft lost after navigation").await?;
    b.click("Save rate card").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('browser-compute-v1')","rate card creation failed").await?;
    open_record(b, "browser-compute-v1", true, false).await?;
    b.fill("[aria-label=\"Rate card version\"]", "browser-compute-v2")
        .await?;
    b.fill("[aria-label=\"Output rate\"]", "5").await?;
    b.click("Save rate card").await?;
    b.wait_js("return document.querySelector('.settings-list')?.textContent.includes('browser-compute-v2')","rate card update failed").await?;
    b.js_args(
        "history.pushState(null,'',arguments[0]);dispatchEvent(new PopStateEvent('popstate'));",
        vec![json!(route)],
    )
    .await?;
    b.click("Workspace").await?;
    b.click("Usage").await?;
    b.click("Refresh usage").await?;
    b.wait_js("return [...document.querySelectorAll('[aria-label=\"Usage rate card\"] option')].some(e=>e.textContent.includes('browser-compute-v2'))","rate card not offered for estimates").await?;
    // Rate cards and session usage load separately; the disclosures below exist only once usage has.
    b.wait_js("return !!document.querySelector('.usage-allowances')&&!!document.querySelector('.usage-counter-reports')","session usage did not load").await?;
    b.ensure_js("return !document.querySelector('.usage-estimates').open&&!document.querySelector('.usage-counter-reports').open","usage details should start collapsed").await?;
    b.ensure_js(
        "return document.querySelector('.usage-allowances').open",
        "allowance should remain visible",
    )
    .await?;
    b.css_click(".usage-token-details > summary").await?;
    b.ensure_js("return [...document.querySelectorAll('.usage-token-details dd')].some(e=>e.textContent==='Unknown')","missing counters must stay unknown").await?;
    b.css_click(".usage-token-details > summary").await?;
    b.css_click(".usage-estimates > summary").await?;
    let card=b.text_js("return [...document.querySelector('[aria-label=\"Usage rate card\"]').options].find(o=>o.textContent.includes('browser-compute-v2')).value").await?;
    b.native_select("[aria-label=\"Usage rate card\"]", &card)
        .await?;
    b.wait_js("return document.querySelector('.usage')?.textContent.includes('Estimate uses browser-compute-v2')","estimate selection did not apply").await?;
    for text in ["saved version", "provider bill"] {
        b.ensure_args(
            "return document.querySelector('.usage').textContent.includes(arguments[0])",
            vec![json!(text)],
            "estimate version or provider-billing distinction missing",
        )
        .await?;
    }
    b.ensure_js("return document.querySelector('.usage-provider-charge').textContent.includes('Not reported')","internal estimate presented as provider spending").await?;
    b.css_click(".usage-estimates > summary").await?;
    for width in [390, 1440] {
        b.viewport(width).await?;
        b.wait_args(
            "const panel=document.querySelector('.usage-panel');return innerWidth===arguments[0] && document.documentElement.scrollWidth<=innerWidth && panel.scrollWidth<=panel.clientWidth",
            vec![json!(width)],
            "usage panel did not fit the resized viewport",
        ).await?;
    }
    Ok(())
}
