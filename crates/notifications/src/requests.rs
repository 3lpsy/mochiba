use crate::Error;
use gatehouse_wire::{
    NotificationAuthMode, NotificationMethod, NotificationRequest, SessionNotification,
};
use http::{HeaderMap, HeaderName, HeaderValue};
use std::collections::BTreeMap;
use url::Url;

pub struct RenderedRequest {
    pub method: reqwest::Method,
    pub content_type: String,
    pub title: Option<String>,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

const RESERVED_HEADERS: &[&str] = &[
    "authorization",
    "host",
    "content-type",
    "content-length",
    "idempotency-key",
    "title",
    "x-http-method-override",
];

pub fn auth_header_name(mode: &NotificationAuthMode) -> Option<&str> {
    match mode {
        NotificationAuthMode::None | NotificationAuthMode::Bearer => None,
        NotificationAuthMode::CustomHeader { header }
        | NotificationAuthMode::HmacSha256 { header } => Some(header.as_str()),
    }
}

pub fn validate_auth_mode(mode: &NotificationAuthMode) -> Result<(), Error> {
    if let Some(header) = auth_header_name(mode) {
        validate_header_name_inner(header, None)?;
    }
    Ok(())
}

fn validate_header_name_inner(raw: &str, auth_header: Option<&str>) -> Result<HeaderName, Error> {
    let name = HeaderName::from_bytes(raw.as_bytes()).map_err(|_| Error::Invalid)?;
    let lower = name.as_str();
    if !lower.starts_with("x-")
        || lower.starts_with("x-forwarded-")
        || lower.starts_with("x-original-")
        || RESERVED_HEADERS.contains(&lower)
        || auth_header.is_some_and(|auth| lower.eq_ignore_ascii_case(auth))
    {
        return Err(Error::Invalid);
    }
    Ok(name)
}

pub fn validate_custom_header(
    raw_name: &str,
    raw_value: &str,
    auth_header: Option<&str>,
) -> Result<(HeaderName, HeaderValue), Error> {
    let name = validate_header_name_inner(raw_name, auth_header)?;
    if raw_value.len() > 512 {
        return Err(Error::Invalid);
    }
    let value = HeaderValue::from_str(raw_value).map_err(|_| Error::Invalid)?;
    Ok((name, value))
}

/// Validates a destination auth header name and secret value (allowing up to 8192 bytes).
pub(crate) fn validate_auth_header(
    raw_name: &str,
    raw_value: &str,
) -> Result<(HeaderName, HeaderValue), Error> {
    let name = validate_header_name_inner(raw_name, None)?;
    if raw_value.is_empty() || raw_value.len() > 8192 {
        return Err(Error::Invalid);
    }
    let value = HeaderValue::from_str(raw_value).map_err(|_| Error::Invalid)?;
    Ok((name, value))
}

pub fn validate_default_headers(
    headers: &BTreeMap<String, String>,
    auth_mode: &NotificationAuthMode,
) -> Result<(), Error> {
    validate_auth_mode(auth_mode)?;
    if headers.len() > 12 {
        return Err(Error::Invalid);
    }
    let auth_header = auth_header_name(auth_mode);
    for (name, value) in headers {
        validate_custom_header(name, value, auth_header)?;
    }
    Ok(())
}

pub fn validate(request: &NotificationRequest) -> Result<(), Error> {
    validate_for_auth(request, &NotificationAuthMode::None)
}

pub fn validate_for_auth(
    request: &NotificationRequest,
    auth_mode: &NotificationAuthMode,
) -> Result<(), Error> {
    let NotificationRequest::Http {
        headers,
        body,
        content_type,
        ..
    } = request
    else {
        return Ok(());
    };
    if !matches!(content_type.as_str(), "application/json" | "text/plain")
        || body.len() > 8192
        || headers.len() > 12
    {
        return Err(Error::Invalid);
    }
    if content_type == "application/json"
        && serde_json::from_str::<serde_json::Value>(body).is_err()
    {
        return Err(Error::Invalid);
    }
    let auth_header = auth_header_name(auth_mode);
    for (name, value) in headers {
        validate_custom_header(name, value, auth_header)?;
    }
    Ok(())
}

/// Renders method, custom headers, and exact wire body bytes before signing or transport.
pub fn render(
    request: &NotificationRequest,
    event: SessionNotification,
) -> Result<RenderedRequest, Error> {
    validate(request)?;
    let expand = |template: &str| {
        template
            .replace("{{event}}", event.event.label())
            .replace("{{session}}", &event.session_id.to_string())
            .replace("{{sequence}}", &event.sequence.to_string())
    };
    match request {
        NotificationRequest::Ntfy => Ok(RenderedRequest {
            method: reqwest::Method::POST,
            content_type: "text/plain".into(),
            title: Some(event.event.label().into()),
            headers: HeaderMap::new(),
            body: format!("Mochiba session {}", event.session_id).into_bytes(),
        }),
        NotificationRequest::Http {
            method,
            content_type,
            headers,
            body,
        } => {
            let method = match method {
                NotificationMethod::Post => reqwest::Method::POST,
                NotificationMethod::Put => reqwest::Method::PUT,
                NotificationMethod::Patch => reqwest::Method::PATCH,
            };
            let mut map = HeaderMap::new();
            for (name, value) in headers {
                let (hname, hval) = validate_custom_header(name, &expand(value), None)?;
                map.insert(hname, hval);
            }
            Ok(RenderedRequest {
                method,
                content_type: content_type.clone(),
                title: None,
                headers: map,
                body: expand(body).into_bytes(),
            })
        }
    }
}

pub(super) fn build(
    client: &reqwest::Client,
    url: &Url,
    request: &NotificationRequest,
    event: SessionNotification,
) -> Result<reqwest::RequestBuilder, Error> {
    let rendered = render(request, event)?;
    let mut headers = rendered.headers;
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_str(&rendered.content_type).map_err(|_| Error::Invalid)?,
    );
    if let Some(title) = rendered.title {
        headers.insert(
            HeaderName::from_static("title"),
            HeaderValue::from_str(&title).map_err(|_| Error::Invalid)?,
        );
    }
    headers.insert(
        HeaderName::from_static("idempotency-key"),
        HeaderValue::from_str(&format!("{}-{}", event.session_id, event.sequence))
            .map_err(|_| Error::Invalid)?,
    );
    Ok(client
        .request(rendered.method, url.clone())
        .headers(headers)
        .body(rendered.body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::{NotificationEvent, SessionId};
    use std::collections::BTreeMap;

    #[test]
    fn custom_request_keeps_destination_and_expands_only_event_fields() {
        let event = SessionNotification {
            event: NotificationEvent::Approval,
            session_id: SessionId::new(),
            sequence: 15,
        };
        let request = NotificationRequest::Http {
            method: NotificationMethod::Patch,
            headers: BTreeMap::from([("X-Sequence".into(), "{{sequence}}".into())]),
            content_type: "application/json".into(),
            body: r#"{"status":"{{event}}","session":"{{session}}"}"#.into(),
        };
        let url = Url::parse("https://notify.example/hook").unwrap();
        let actual = build(&reqwest::Client::new(), &url, &request, event)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(actual.url(), &url);
        assert_eq!(actual.method(), reqwest::Method::PATCH);
        assert_eq!(actual.headers()["X-Sequence"], "15");
        let body: serde_json::Value =
            serde_json::from_slice(actual.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["session"], event.session_id.to_string());
        assert_eq!(body["status"], "Approval needed");
        let ntfy = build(
            &reqwest::Client::new(),
            &url,
            &NotificationRequest::Ntfy,
            event,
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(ntfy.headers()["Title"], "Approval needed");
        assert_eq!(
            ntfy.headers()["Idempotency-Key"],
            actual.headers()["Idempotency-Key"]
        );
    }

    #[test]
    fn rejects_routing_and_credential_headers() {
        for name in [
            "Host",
            "Authorization",
            "Content-Type",
            "Idempotency-Key",
            "Title",
            "X-Forwarded-Host",
            "X-Original-URL",
            "X-HTTP-Method-Override",
        ] {
            let req = NotificationRequest::Http {
                method: NotificationMethod::Post,
                headers: BTreeMap::from([(name.into(), "rejected".into())]),
                content_type: "text/plain".into(),
                body: String::new(),
            };
            assert!(validate(&req).is_err());
        }
        let auth = NotificationAuthMode::HmacSha256 {
            header: "X-Signature-256".into(),
        };
        let req = NotificationRequest::Http {
            method: NotificationMethod::Post,
            headers: BTreeMap::from([("x-signature-256".into(), "forged".into())]),
            content_type: "text/plain".into(),
            body: "hi".into(),
        };
        assert!(validate_for_auth(&req, &auth).is_err());
    }
}
