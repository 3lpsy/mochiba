use std::fmt::Write as _;

use http::{HeaderMap, HeaderName, HeaderValue, Method};
use ring::hmac;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::signing::sha256_hex;
use crate::{EgressError, ResolvedSecret};

pub(super) struct AwsCredentials {
    pub(super) access_key_id: Zeroizing<String>,
    pub(super) secret_access_key: Zeroizing<String>,
    pub(super) session_token: Option<Zeroizing<String>>,
}

/// Extracts sensitive AWS sub-secrets (`secret_access_key`, `session_token`) for response scrubbing.
pub(super) fn extract_aws_sub_secrets(raw: &str) -> Vec<ResolvedSecret> {
    let Ok(creds) = parse_aws_credentials(raw) else {
        return Vec::new();
    };
    let mut out = vec![ResolvedSecret::from_string(
        creds.secret_access_key.as_str().to_owned(),
    )];
    if let Some(tok) = creds.session_token {
        out.push(ResolvedSecret::from_string(tok.as_str().to_owned()));
    }
    out
}

pub(super) fn parse_aws_credentials(raw: &str) -> Result<AwsCredentials, EgressError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|_| EgressError::SecretUnavailable("invalid AWS JSON secret".into()))?;
        let access = value
            .get("access_key_id")
            .or_else(|| value.get("AccessKeyId"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| EgressError::SecretUnavailable("missing access_key_id".into()))?;
        let secret = value
            .get("secret_access_key")
            .or_else(|| value.get("SecretAccessKey"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| EgressError::SecretUnavailable("missing secret_access_key".into()))?;
        let session = value
            .get("session_token")
            .or_else(|| value.get("SessionToken"))
            .and_then(|v| v.as_str())
            .map(|s| Zeroizing::new(s.to_owned()));
        return Ok(AwsCredentials {
            access_key_id: Zeroizing::new(access.to_owned()),
            secret_access_key: Zeroizing::new(secret.to_owned()),
            session_token: session,
        });
    }
    let Some((access, rest)) = trimmed.split_once(':') else {
        return Err(EgressError::SecretUnavailable(
            "AWS secret must be JSON or access_key:secret_key".into(),
        ));
    };
    let (secret, session) = match rest.split_once(':') {
        Some((s, t)) if !t.is_empty() => (s, Some(Zeroizing::new(t.to_owned()))),
        _ => (rest, None),
    };
    Ok(AwsCredentials {
        access_key_id: Zeroizing::new(access.to_owned()),
        secret_access_key: Zeroizing::new(secret.to_owned()),
        session_token: session,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sign_aws_sigv4(
    method: &Method,
    host: &str,
    canonical_path: &str,
    query: Option<&str>,
    headers: &mut HeaderMap,
    body: &[u8],
    secret_raw: &str,
    service: &str,
    region: &str,
    now: OffsetDateTime,
) -> Result<(), EgressError> {
    let creds = parse_aws_credentials(secret_raw)?;
    for h in [
        "authorization",
        "x-amz-date",
        "x-amz-security-token",
        "x-amz-content-sha256",
    ] {
        headers.remove(h);
    }

    let amz_date = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    let date_stamp = &amz_date[..8];
    let payload_hash = sha256_hex(body);

    headers.insert(
        HeaderName::from_static("x-amz-date"),
        HeaderValue::from_str(&amz_date)
            .map_err(|_| EgressError::Upstream("invalid x-amz-date".into()))?,
    );
    headers.insert(
        HeaderName::from_static("x-amz-content-sha256"),
        HeaderValue::from_str(&payload_hash)
            .map_err(|_| EgressError::Upstream("invalid payload hash".into()))?,
    );
    if let Some(tok) = &creds.session_token {
        let mut val = HeaderValue::from_str(tok)
            .map_err(|_| EgressError::Upstream("invalid x-amz-security-token".into()))?;
        val.set_sensitive(true);
        headers.insert(HeaderName::from_static("x-amz-security-token"), val);
    }

    let mut canonical_headers_list: Vec<(String, String)> = vec![
        ("host".into(), host.to_ascii_lowercase()),
        ("x-amz-content-sha256".into(), payload_hash.clone()),
        ("x-amz-date".into(), amz_date.clone()),
    ];
    if let Some(tok) = &creds.session_token {
        canonical_headers_list.push(("x-amz-security-token".into(), tok.as_str().to_owned()));
    }
    canonical_headers_list.sort_by(|a, b| a.0.cmp(&b.0));

    let mut canonical_headers = String::new();
    for (k, v) in &canonical_headers_list {
        let _ = writeln!(canonical_headers, "{k}:{}", v.trim());
    }
    let signed_headers = canonical_headers_list
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");

    let canonical_query = canonicalize_aws_query(query.unwrap_or(""));
    let canonical_request = format!(
        "{}\n{canonical_path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        method.as_str()
    );
    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_secret = Zeroizing::new(format!("AWS4{}", creds.secret_access_key.as_str()));
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let auth_header = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id.as_str()
    );
    let mut val = HeaderValue::from_str(&auth_header)
        .map_err(|_| EgressError::Upstream("invalid SigV4 authorization header".into()))?;
    val.set_sensitive(true);
    headers.insert(HeaderName::from_static("authorization"), val);
    Ok(())
}

fn canonicalize_aws_query(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (k.to_owned(), v.to_owned()),
            None => (pair.to_owned(), String::new()),
        })
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    let tag = hmac::sign(&k, msg);
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}
