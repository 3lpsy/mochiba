use std::{path::Path, time::Duration};

use deployer::DeployError;
use reqwest::{
    Client,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use time::OffsetDateTime;
use tokio::io::AsyncReadExt;
use url::Url;

use crate::{
    config::AwsEc2DeployConfig,
    credentials::load_credentials,
    ec2::params::encode_form_body,
    sigv4::{EC2_SERVICE, SignParams, host_header_value, sign_request},
    xml::parse_error_code,
};

const MAX_CA_FILE_BYTES: usize = 262_144;
const MAX_RESPONSE_BYTES: usize = 2_097_152;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded; charset=utf-8";

/// Pre-signed HTTPS EC2 Query API request ready for dispatch.
pub(crate) struct PreparedPost {
    endpoint: Url,
    headers: HeaderMap,
    body: String,
}

/// Builds a strict HTTPS client (with optional pinned `ca_file`) once per backend operation.
pub(crate) async fn build_http_client(ca_file: Option<&Path>) -> Result<Client, DeployError> {
    let mut builder = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT);

    if let Some(path) = ca_file {
        let pem = read_bounded_ca_file(path).await?;
        let certs =
            reqwest::Certificate::from_pem_bundle(&pem).map_err(|_| DeployError::Invalid)?;
        if certs.is_empty() {
            return Err(DeployError::Invalid);
        }
        // Strictly trust only the operator-configured CA bundle when `ca_file` is supplied.
        builder = builder.tls_built_in_root_certs(false);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }

    builder.build().map_err(|_| DeployError::Invalid)
}

/// Reloads fresh credentials and signs an EC2 `POST /` request.
pub(crate) async fn prepare_post(
    config: &AwsEc2DeployConfig,
    params: &[(String, String)],
) -> Result<PreparedPost, DeployError> {
    let endpoint = config.effective_endpoint()?;
    let creds = load_credentials(&config.credentials_file).await?;
    let host = host_header_value(&endpoint)?;
    let body = encode_form_body(params);

    let sign_headers = vec![
        ("content-type".to_owned(), FORM_CONTENT_TYPE.to_owned()),
        ("host".to_owned(), host),
    ];
    let signed = sign_request(
        &SignParams {
            method: "POST",
            uri_path: endpoint.path(),
            query: &[],
            headers: &sign_headers,
            payload: body.as_bytes(),
            region: &config.region,
            service: EC2_SERVICE,
            now: OffsetDateTime::now_utc(),
        },
        &creds,
    );

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM_CONTENT_TYPE));
    let amz_date = HeaderValue::from_str(&signed.amz_date).map_err(|_| DeployError::Invalid)?;
    headers.insert(HeaderName::from_static("x-amz-date"), amz_date);

    let mut auth =
        HeaderValue::from_str(&signed.authorization).map_err(|_| DeployError::Invalid)?;
    auth.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth);

    if let Some(token) = &signed.security_token {
        let mut token_val = HeaderValue::from_str(token).map_err(|_| DeployError::Invalid)?;
        token_val.set_sensitive(true);
        headers.insert(HeaderName::from_static("x-amz-security-token"), token_val);
    }

    Ok(PreparedPost {
        endpoint,
        headers,
        body,
    })
}

/// Executes a prepared EC2 request using the shared client, enforcing a 2 MiB response cap.
pub(crate) async fn send_prepared(
    client: &Client,
    prepared: PreparedPost,
) -> Result<String, DeployError> {
    let mut response = client
        .post(prepared.endpoint)
        .headers(prepared.headers)
        .body(prepared.body)
        .send()
        .await
        .map_err(|_| {
            tracing::warn!("aws ec2 request transport failure");
            DeployError::Unavailable
        })?;

    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DeployError::Unavailable)?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(DeployError::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(bytes).map_err(|_| DeployError::Unavailable)?;

    if !status.is_success() {
        let code = parse_error_code(&body);
        tracing::warn!(
            status = status.as_u16(),
            error_code = code.as_deref().unwrap_or("unknown"),
            "aws ec2 api returned error"
        );
        if code.as_deref() == Some("IdempotentParameterMismatch") {
            return Err(DeployError::Conflict);
        }
        return Err(DeployError::Unavailable);
    }

    Ok(body)
}

/// Prepares and dispatches one signed EC2 Query API call on the supplied HTTPS client.
pub(crate) async fn post_action(
    client: &Client,
    config: &AwsEc2DeployConfig,
    params: &[(String, String)],
) -> Result<String, DeployError> {
    let prepared = prepare_post(config, params).await?;
    send_prepared(client, prepared).await
}

async fn read_bounded_ca_file(path: &Path) -> Result<Vec<u8>, DeployError> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts
        .open(path)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    let meta = file
        .metadata()
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CA_FILE_BYTES as u64 {
        return Err(DeployError::Invalid);
    }
    let mut bytes = Vec::new();
    file.take(MAX_CA_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if bytes.is_empty() || bytes.len() > MAX_CA_FILE_BYTES {
        return Err(DeployError::Invalid);
    }
    Ok(bytes)
}
