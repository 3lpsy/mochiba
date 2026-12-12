use std::{collections::BTreeMap, fmt};

use deployer::DeployError;
use ring::hmac;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, UtcOffset};
use url::Url;
use zeroize::Zeroizing;

use crate::credentials::AwsCredentials;

pub(crate) const EC2_SERVICE: &str = "ec2";

/// Signed `SigV4` headers and deterministic metadata (secrets redacted in `Debug`).
pub(crate) struct SignedHeaders {
    pub(crate) amz_date: String,
    pub(crate) authorization: Zeroizing<String>,
    pub(crate) security_token: Option<Zeroizing<String>>,
    #[cfg(test)]
    pub(crate) canonical_request: String,
    #[cfg(test)]
    pub(crate) signature: String,
}

impl fmt::Debug for SignedHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedHeaders")
            .field("amz_date", &self.amz_date)
            .field("authorization", &"[redacted]")
            .field("has_security_token", &self.security_token.is_some())
            .finish_non_exhaustive()
    }
}

/// Parameters for computing an `AWS4-HMAC-SHA256` signature.
pub(crate) struct SignParams<'a> {
    pub(crate) method: &'a str,
    pub(crate) uri_path: &'a str,
    pub(crate) query: &'a [(String, String)],
    pub(crate) headers: &'a [(String, String)],
    pub(crate) payload: &'a [u8],
    pub(crate) region: &'a str,
    pub(crate) service: &'a str,
    pub(crate) now: OffsetDateTime,
}

/// Percent-encodes bytes outside RFC 3986 unreserved characters using uppercase hex.
pub(crate) fn percent_encode_rfc3986(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if is_rfc3986_unreserved(byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

/// Formats the `Host` header value from a URL, omitting default port 443/80.
pub(crate) fn host_header_value(url: &Url) -> Result<String, DeployError> {
    let host = url.host_str().ok_or(DeployError::Invalid)?;
    Ok(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Formats `X-Amz-Date` (`YYYYMMDDTHHMMSSZ`) and `date_stamp` (`YYYYMMDD`) in UTC.
pub(crate) fn format_amz_dates(now: OffsetDateTime) -> (String, String) {
    let utc = now.to_offset(UtcOffset::UTC);
    let year = utc.year();
    let month = u8::from(utc.month());
    let day = utc.day();
    let hour = utc.hour();
    let minute = utc.minute();
    let second = utc.second();
    (
        format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z"),
        format!("{year:04}{month:02}{day:02}"),
    )
}

/// Computes `AWS4-HMAC-SHA256` signature headers for the supplied request.
pub(crate) fn sign_request(params: &SignParams<'_>, creds: &AwsCredentials) -> SignedHeaders {
    let (amz_date, date_stamp) = format_amz_dates(params.now);
    let mut header_map: BTreeMap<String, Vec<Zeroizing<String>>> = BTreeMap::new();
    for (name, value) in params.headers {
        let lower = name.trim().to_ascii_lowercase();
        header_map
            .entry(lower)
            .or_default()
            .push(Zeroizing::new(normalize_header_value(value)));
    }
    header_map
        .entry("x-amz-date".to_owned())
        .or_insert_with(|| vec![Zeroizing::new(amz_date.clone())]);
    let security_token = creds.session_token().map(|token| {
        header_map
            .entry("x-amz-security-token".to_owned())
            .or_insert_with(|| vec![Zeroizing::new(normalize_header_value(token))]);
        Zeroizing::new(token.to_owned())
    });

    let mut canonical_headers = Zeroizing::new(String::new());
    let mut signed_names = Vec::with_capacity(header_map.len());
    for (name, values) in &header_map {
        canonical_headers.push_str(name);
        canonical_headers.push(':');
        for (idx, value) in values.iter().enumerate() {
            if idx > 0 {
                canonical_headers.push(',');
            }
            canonical_headers.push_str(value);
        }
        canonical_headers.push('\n');
        signed_names.push(name.as_str());
    }
    let signed_headers = signed_names.join(";");

    let canonical_uri = encode_uri_path(params.uri_path);
    let canonical_query = canonical_query_string(params.query);
    let payload_hash = sha256_hex(params.payload);

    let canonical_request = Zeroizing::new(format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        params.method,
        canonical_uri,
        canonical_query,
        canonical_headers.as_str(),
        signed_headers,
        payload_hash
    ));

    let credential_scope = format!(
        "{date_stamp}/{}/{}/aws4_request",
        params.region, params.service
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let signing_key = derive_signing_key(
        creds.secret_access_key(),
        &date_stamp,
        params.region,
        params.service,
    );
    let signature_bytes = hmac_sha256(signing_key.as_ref(), string_to_sign.as_bytes());
    let signature = hex::encode(signature_bytes.as_ref());

    let authorization = Zeroizing::new(format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id()
    ));

    SignedHeaders {
        amz_date,
        authorization,
        security_token,
        #[cfg(test)]
        canonical_request: canonical_request.as_str().to_owned(),
        #[cfg(test)]
        signature,
    }
}

pub(crate) fn derive_signing_key(
    secret_access_key: &str,
    date_stamp: &str,
    region: &str,
    service: &str,
) -> Zeroizing<[u8; 32]> {
    let initial = Zeroizing::new(format!("AWS4{secret_access_key}"));
    let k_date = hmac_sha256(initial.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(k_date.as_ref(), region.as_bytes());
    let k_service = hmac_sha256(k_region.as_ref(), service.as_bytes());
    hmac_sha256(k_service.as_ref(), b"aws4_request")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 32]> {
    let signing_key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let tag = hmac::sign(&signing_key, data);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(tag.as_ref());
    out
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn encode_uri_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return "/".to_owned();
    }
    path.split('/')
        .map(percent_encode_rfc3986)
        .collect::<Vec<_>>()
        .join("/")
}

fn canonical_query_string(pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut encoded: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (percent_encode_rfc3986(k), percent_encode_rfc3986(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn normalize_header_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut prev_space = false;
    for ch in value.trim().chars() {
        if ch == ' ' || ch == '\t' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

const fn is_rfc3986_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
}

const fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}
