use super::{
    super::model::{Page, Result},
    checks,
    front::Front,
    model::{CANARIES, FLUSH, MISSING, MISSING_QUERY, REVOKED, Trace, Views, view_pairs},
};
use serde_json::json;
use std::time::Duration;

pub struct Proof {
    pub identity: String,
    pub trace: Trace,
    pub revoked_at: u64,
    pub allowed_views: Views,
    pub csrf: String,
    pub revocation_calls: usize,
}

impl Proof {
    pub fn verify_final(&self, front: &Front) -> Result<usize> {
        if !front.server.is_closed() {
            return Err("final SDK snapshot requires closed intake".into());
        }
        let events = front.snapshot()?;
        let mut credentials = front.credentials()?;
        credentials.push(self.csrf.clone());
        checks::privacy(&events, &credentials)?;
        if events
            .iter()
            .filter_map(|event| event.get("usr"))
            .any(|user| user != &json!({}) && user != &json!({"id":self.identity}))
        {
            return Err("final SDK user fields differ from the accepted opaque account".into());
        }
        checks::revoked(&events, self.revoked_at, &self.allowed_views)?;
        Ok(events.len())
    }
}

pub async fn run(page: &Page, front: &Front, source: Option<&str>) -> Result<Proof> {
    page.driver
        .goto(format!(
            "{}/?q=private-query-canary#private-query-canary",
            front.server.origin
        ))
        .await?;
    page.wait_js(
        "return !!document.querySelector('#username')",
        "real login did not render",
    )
    .await?;
    page.fill("#username", CANARIES[0]).await?;
    page.fill("#password", CANARIES[1]).await?;
    page.click("Sign in").await?;
    page.wait_js(
        "return !!document.querySelector('.app')",
        "real login failed",
    )
    .await?;
    page.wait_js(
        "return Boolean(window.O2_RUM?.getInternalContext())",
        "real SDK session did not start",
    )
    .await?;
    if page.text_js("return window.O2_RUM.version").await? != "0.4.3" {
        return Err("pinned SDK version differs".into());
    }
    let session=page.js("return fetch('/api/v1/browser/me').then(r=>r.json()).then(v=>({id:v.principal.actor_id,csrf:v.csrf_token,source:v.rum.source_revision}))").await?;
    let identity = session["id"]
        .as_str()
        .ok_or("real browser identity required")?
        .to_owned();
    let csrf = session["csrf"]
        .as_str()
        .ok_or("real browser CSRF token required")?
        .to_owned();
    if session["source"] != json!(source) {
        return Err("authenticated server source differs".into());
    }
    page.js(r#"window.__revocation=[];for(const name of ['setTrackingConsent','clearUser','stopSession']){const original=window.O2_RUM[name];window.O2_RUM[name]=function(...args){window.__revocation.push([name,...args]);return original.apply(this,args);};}document.body.insertAdjacentHTML('beforeend','<p id="rum-probe">private-page-canary</p>');const end=performance.now()+250;while(performance.now()<end){}history.replaceState({},'','/?q=private-query-canary#private-query-canary');"#).await?;
    let response=page.js_args("return fetch(arguments[0]).then(async r=>{await r.text();return {status:r.status,trace:r.headers.get('traceparent')};})",vec![json!(format!("{MISSING}{MISSING_QUERY}"))]).await?;
    if response["status"] != 404 {
        return Err("real missing session handler did not return404".into());
    }
    // A throw from injected script reaches the page as "Script error.", so the probe raises the error event itself.
    page.js("const error=new Error('private-error-canary /api/v1/sessions?q=private-query-canary&access_token=private-token-canary');const event=new ErrorEvent('error',{error,message:error.message,filename:location.href,lineno:1,colno:1});event.__ooIsTrusted=true;window.dispatchEvent(event);").await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    let trace = loop {
        page.js(FLUSH).await?;
        let events = front.snapshot()?;
        let mut credentials = front.credentials()?;
        credentials.push(csrf.clone());
        checks::privacy(&events, &credentials)?;
        if let Some(identity) = checks::delivered(&events, &identity, source, &front.exchanges()?)?
        {
            break identity;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(
                "actual SDK intake lacked session/performance/resource/error linkage".into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    let allowed_views = view_pairs(&front.snapshot()?)?;
    let logout=page.js("return(async()=>{const me=await fetch('/api/v1/browser/me').then(r=>r.json());const logout=await fetch('/api/v1/browser/logout',{method:'POST',credentials:'same-origin',body:'null',headers:{'Content-Type':'application/json','X-CSRF-Token':me.csrf_token}});const meAfter=await fetch('/api/v1/browser/me');return {logout:logout.status,me:meAfter.status};})();").await?;
    if logout != json!({"logout":200,"me":401}) {
        return Err("real logout and cookie revocation failed".into());
    }
    page.wait_js(
        "return !!document.querySelector('[aria-label=\"Sign in again\"]')",
        "real client did not invalidate auth owner on401",
    )
    .await?;
    let calls = page.js("return window.__revocation").await?;
    let calls = calls.as_array().ok_or("revocation calls required")?;
    if ![
        json!(["setTrackingConsent", "not-granted"]),
        json!(["clearUser"]),
        json!(["stopSession"]),
    ]
    .iter()
    .all(|call| calls.contains(call))
    {
        return Err("auth owner did not clear consent/user/session".into());
    }
    let revoked_at = page
        .js("return Date.now()")
        .await?
        .as_u64()
        .ok_or("browser timestamp required")?;
    page.js(FLUSH).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let status = page
        .js_args(
            "return fetch(arguments[0]).then(async r=>{await r.text();return r.status;})",
            vec![json!(format!("{REVOKED}?q=private-revoked-canary"))],
        )
        .await?;
    if status != 401
        || !front.exchanges()?.iter().any(|exchange| {
            exchange.path == REVOKED && exchange.status == 401 && exchange.request.is_none()
        })
    {
        return Err("revoked probe must reach real auth without browser trace injection".into());
    }
    page.js("setTimeout(()=>{throw new Error('private-revoked-canary');},0);const end=performance.now()+250;while(performance.now()<end){}").await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    page.js(FLUSH).await?;
    let events = front.snapshot()?;
    let mut credentials = front.credentials()?;
    credentials.push(csrf.clone());
    checks::privacy(&events, &credentials)?;
    checks::revoked(&events, revoked_at, &allowed_views)?;
    Ok(Proof {
        identity,
        trace,
        revoked_at,
        allowed_views,
        csrf,
        revocation_calls: calls.len(),
    })
}
