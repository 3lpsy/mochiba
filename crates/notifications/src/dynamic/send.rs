use crate::{
    Error,
    requests::{self, auth_header_name, validate_auth_header, validate_custom_header},
    ssrf::{NotificationHttpPolicy, build_pinned_client},
};
use gatehouse_trace_context::{Operation, note_host, note_status, operation_result};
use gatehouse_wire::{
    NotificationAuthMode, NotificationDestinationKind, NotificationRequest, SessionNotification,
};
use http::{HeaderMap, HeaderName, HeaderValue};
use std::collections::BTreeMap;
use url::Url;

const MAX_RESPONSE_DRAIN_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicDeliveryResult {
    pub status_code: u16,
    pub delivered: bool,
}

pub struct DynamicSendParams<'a> {
    pub url: &'a Url,
    pub kind: NotificationDestinationKind,
    pub auth_mode: &'a NotificationAuthMode,
    pub secret: Option<&'a str>,
    pub default_headers: &'a BTreeMap<String, String>,
    pub rule_request: &'a NotificationRequest,
    pub event: SessionNotification,
    pub idempotency_key: &'a str,
}

/// Renders exact wire bytes, applies headers with overwrite semantics, signs HMAC last, and delivers via pinned client.
pub async fn send_dynamic(
    policy: &NotificationHttpPolicy,
    params: DynamicSendParams<'_>,
) -> Result<DynamicDeliveryResult, Error> {
    operation_result(Operation::WebhookSend, send_dynamic_traced(policy, params)).await
}

async fn send_dynamic_traced(
    policy: &NotificationHttpPolicy,
    params: DynamicSendParams<'_>,
) -> Result<DynamicDeliveryResult, Error> {
    requests::validate_default_headers(params.default_headers, params.auth_mode)?;
    requests::validate_for_auth(params.rule_request, params.auth_mode)?;
    let _ = params.kind;
    let rendered = requests::render(params.rule_request, params.event)?;
    let auth_header = auth_header_name(params.auth_mode);

    let mut headers = HeaderMap::new();
    for (name, value) in params.default_headers {
        let (hname, hval) = validate_custom_header(name, value, auth_header)?;
        headers.insert(hname, hval);
    }
    for (name, value) in &rendered.headers {
        if auth_header.is_some_and(|auth| name.as_str().eq_ignore_ascii_case(auth)) {
            return Err(Error::Invalid);
        }
        headers.insert(name.clone(), value.clone());
    }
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
        HeaderValue::from_str(params.idempotency_key).map_err(|_| Error::Invalid)?,
    );
    apply_auth_header(
        &mut headers,
        params.auth_mode,
        params.secret,
        &rendered.body,
    )?;

    note_host(params.url);
    let client = build_pinned_client(policy, params.url).await?;
    let mut response = client
        .request(rendered.method, params.url.clone())
        .headers(headers)
        .body(rendered.body)
        .send()
        .await
        .map_err(|_| Error::Delivery)?;
    let status = response.status();
    note_status(status.as_u16());
    let mut drained = 0usize;
    while let Ok(Some(chunk)) = response.chunk().await {
        drained = drained.saturating_add(chunk.len());
        if drained >= MAX_RESPONSE_DRAIN_BYTES {
            break;
        }
    }
    Ok(DynamicDeliveryResult {
        status_code: status.as_u16(),
        delivered: status.is_success(),
    })
}

fn apply_auth_header(
    headers: &mut HeaderMap,
    mode: &NotificationAuthMode,
    secret: Option<&str>,
    body: &[u8],
) -> Result<(), Error> {
    match mode {
        NotificationAuthMode::None => Ok(()),
        NotificationAuthMode::Bearer => {
            let token = secret.ok_or(Error::Delivery)?;
            let value =
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Invalid)?;
            headers.insert(http::header::AUTHORIZATION, value);
            Ok(())
        }
        NotificationAuthMode::CustomHeader { header } => {
            let token = secret.ok_or(Error::Delivery)?;
            let (name, value) = validate_auth_header(header, token)?;
            headers.insert(name, value);
            Ok(())
        }
        NotificationAuthMode::HmacSha256 { header } => {
            let token = secret.ok_or(Error::Delivery)?;
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, token.as_bytes());
            let sig = ring::hmac::sign(&key, body);
            let formatted = format!("sha256={}", hex::encode(sig.as_ref()));
            let (name, value) = validate_auth_header(header, &formatted)?;
            headers.insert(name, value);
            Ok(())
        }
    }
}
