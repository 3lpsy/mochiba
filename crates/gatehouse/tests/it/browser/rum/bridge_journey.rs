use super::{
    super::model::{Page, Result},
    checks,
    front::Front,
    harness,
    model::{CANARIES, FLUSH, Views, view_pairs},
    rust_error::{self, Callsite},
};
use serde_json::{Value, json};
use std::time::Duration;

pub struct Proof {
    pub baseline: usize,
    pub previous_view: String,
    pub identity: String,
    pub csrf: String,
    pub revoked_at: u64,
    pub allowed: Views,
}
pub async fn run(page: &Page, front: &Front, source: Option<&str>) -> Result<Proof> {
    page.driver.goto(&front.server.origin).await?;
    page.wait_js(
        "return !!document.querySelector('#username')",
        "real sign-in form required",
    )
    .await?;
    page.fill("#username", CANARIES[0]).await?;
    page.fill("#password", CANARIES[1]).await?;
    page.click("Sign in").await?;
    page.wait_js(
        "return !!document.querySelector('.app')",
        "real production sign-in required",
    )
    .await?;
    page.wait_js(
        "return Boolean(window.O2_RUM?.getInternalContext()?.view?.id)",
        "signed-in workbench must have a distinct SDK view",
    )
    .await?;
    let previous_view = page
        .text_js("return window.O2_RUM.getInternalContext().view.id")
        .await?;
    let baseline = front.snapshot()?.len();
    page.driver
        .goto(format!("{}/__rust_bridge/index.html", front.server.origin))
        .await?;
    page.wait_js(
        "return Boolean(window.__rust_bridge)",
        "actual WASM harness did not initialize",
    )
    .await?;
    page.ensure_not_js(
        "return Boolean(window.O2_RUM)",
        "harness must have its own fresh SDK global",
    )
    .await?;
    page.js("window.__rust_bridge.error()").await?;
    let session=page.js("return(async()=>{const response=await fetch('/api/v1/browser/me');if(response.status!==200)throw new Error('real session required');const session=await response.json();window.__rust_bridge.accept_session(JSON.stringify(session));return {id:session.principal.actor_id,csrf:session.csrf_token,source:session.rum.source_revision};})();").await?;
    if session["source"] != json!(source) {
        return Err("real session source differs from native product".into());
    }
    let identity = session["id"]
        .as_str()
        .ok_or("real browser identity required")?
        .to_owned();
    let csrf = session["csrf"]
        .as_str()
        .ok_or("real browser CSRF token required")?
        .to_owned();
    page.wait_js(
        "return Boolean(window.O2_RUM?.getInternalContext())",
        "actual SDK did not start",
    )
    .await?;
    if page.text_js("return window.O2_RUM.version").await? != "0.4.3" {
        return Err("actual pinned SDK required".into());
    }
    page.js(FLUSH).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    if !rust_error::custom(&bridge_events(
        &front.snapshot()?[baseline..],
        &previous_view,
    ))
    .is_empty()
    {
        return Err("pre-consent Rust event was queued".into());
    }
    page.js("window.__rust_bridge.warning()").await?;
    page.js(FLUSH).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    if !rust_error::custom(&bridge_events(
        &front.snapshot()?[baseline..],
        &previous_view,
    ))
    .is_empty()
    {
        return Err("Rust warning or pre-consent error reached intake".into());
    }
    page.js("window.__rust_bridge.error()").await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        page.js(FLUSH).await?;
        if !rust_error::custom(&bridge_events(
            &front.snapshot()?[baseline..],
            &previous_view,
        ))
        .is_empty()
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("genuine Rust ERROR did not reach actual SDK".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut credentials = front.credentials()?;
    credentials.push(csrf.clone());
    rust_error::one(
        &bridge_events(&front.snapshot()?[baseline..], &previous_view),
        &identity,
        &Callsite {
            client_source: source,
            server_source: source,
            file: harness::FILE,
            line: harness::line()?,
        },
        &credentials,
    )?;
    let allowed = view_pairs(&front.snapshot()?[baseline..])?;
    page.js("window.__rust_bridge.revoke()").await?;
    let result=page.js_args("return fetch('/api/v1/browser/logout',{method:'POST',credentials:'same-origin',body:'null',headers:{'Content-Type':'application/json','X-CSRF-Token':arguments[0]}}).then(async response=>{await response.text();const me=await fetch('/api/v1/browser/me');return {logout:response.status,me:me.status};});",vec![json!(csrf)]).await?;
    if result != json!({"logout":200,"me":401}) {
        return Err("real server logout did not revoke session".into());
    }
    let revoked_at = page
        .js("return Date.now()")
        .await?
        .as_u64()
        .ok_or("browser timestamp required")?;
    page.js("window.__rust_bridge.error()").await?;
    page.js(FLUSH).await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(Proof {
        baseline,
        previous_view,
        identity,
        csrf,
        revoked_at,
        allowed,
    })
}
impl Proof {
    pub fn verify_final(&self, front: &Front, source: Option<&str>) -> Result<usize> {
        if !front.server.is_closed() {
            return Err("Rust ERROR proof requires closed SDK intake".into());
        }
        let all = front.snapshot()?;
        let events = all
            .get(self.baseline..)
            .ok_or("SDK event snapshot regressed")?;
        let mut credentials = front.credentials()?;
        credentials.push(self.csrf.clone());
        credentials.extend(rust_error::PRIVATE_FIELDS.iter().map(ToString::to_string));
        checks::privacy(&all, &credentials)?;
        rust_error::one(
            &bridge_events(events, &self.previous_view),
            &self.identity,
            &Callsite {
                client_source: source,
                server_source: source,
                file: harness::FILE,
                line: harness::line()?,
            },
            &credentials,
        )?;
        checks::revoked(events, self.revoked_at, &self.allowed)?;
        Ok(events.len())
    }
}

// Requests aborted by navigation can report a final error under the preceding signed-in view.
// Keep unknown view IDs in the consent check and check redaction across the entire intake.
fn bridge_events(events: &[Value], previous_view: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|event| event["view"]["id"].as_str() != Some(previous_view))
        .cloned()
        .collect()
}
