use super::super::model::Result;
use serde_json::Value;
use std::collections::BTreeSet;

pub const MISSING: &str = "/api/v1/sessions/01900000-0000-7000-8000-000000000001";
pub const REVOKED: &str = "/api/v1/sessions/01900000-0000-7000-8000-000000000002";
// Browser values the backend's logs and spans never carry.
pub const CANARIES: [&str; 8] = [
    "private-user-canary",
    "private-password-canary-123",
    "private-page-canary",
    "private-query-canary",
    "private-error-canary",
    "private-revoked-canary",
    "private-export-canary",
    "private-token-canary",
];
// What RUM intake never carries: the password, a credential query value and anything after revocation.
// The other canaries are ordinary data RUM sends to identify a bug.
pub const SECRETS: [&str; 3] = [
    "private-password-canary-123",
    "private-revoked-canary",
    "private-token-canary",
];
// The probe's query: `q` is sent as written, `access_token` is redacted.
pub const MISSING_QUERY: &str = "?q=private-query-canary&access_token=private-token-canary";
pub const MISSING_SENT: &str = "?q=private-query-canary&access_token=[redacted]";
pub const FLUSH: &str = r#"Object.defineProperty(document,"visibilityState",{configurable:true,get:()=>"hidden"});const event=new Event("visibilitychange",{bubbles:true});event.__ooIsTrusted=true;document.dispatchEvent(event);return new Promise(done=>setTimeout(()=>done(true),500));"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    pub trace_id: String,
    pub span_id: String,
}
#[derive(Debug, Clone)]
pub struct Exchange {
    pub path: String,
    pub status: u16,
    pub request: Option<String>,
    pub response: Option<String>,
}
pub type Views = BTreeSet<(String, String)>;

pub fn trace(value: Option<&str>) -> Result<Trace> {
    let value = value.ok_or("missing W3C trace identity")?;
    let fields: Vec<_> = value.split('-').collect();
    if fields.len() != 4
        || fields[0] != "00"
        || fields[1].len() != 32
        || fields[2].len() != 16
        || fields[3].len() != 2
        || !fields[1..].iter().all(|field| {
            field
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        || [fields[1], fields[2]]
            .iter()
            .any(|field| field.bytes().all(|b| b == b'0'))
    {
        return Err("nonzero W3C trace identity required".into());
    }
    Ok(Trace {
        trace_id: fields[1].to_owned(),
        span_id: fields[2].to_owned(),
    })
}
/// The path of a URL the SDK reports, without its query or fragment.
pub fn path_of(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or_default()
}
pub fn view_pairs(events: &[Value]) -> Result<Views> {
    let mut pairs = Views::new();
    for event in events.iter().filter(|event| event["type"] == "view") {
        let view = event["view"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing SDK view identity")?;
        let session = event["session"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing SDK session identity")?;
        pairs.insert((view.to_owned(), session.to_owned()));
    }
    if pairs.is_empty() {
        return Err("pre-revocation SDK view identity required".into());
    }
    Ok(pairs)
}
