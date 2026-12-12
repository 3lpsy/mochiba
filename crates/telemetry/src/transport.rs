use std::{error::Error as _, fmt, fs::OpenOptions, io::Read, path::Path, sync::Arc};

use crate::worker::EXPORT_TIMEOUT;

use http::HeaderMap;
use opentelemetry_proto::{
    tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse},
    transform::{
        common::tonic::ResourceAttributesWithSchema,
        trace::tonic::group_spans_by_resource_and_scope,
    },
};
use opentelemetry_sdk::{
    Resource,
    error::{OTelSdkError, OTelSdkResult},
    trace::{SpanData, SpanExporter},
};
use prost::Message;

pub(crate) struct ExportClient {
    endpoint: String,
    client: reqwest::Client,
    headers: HeaderMap,
    resource: ResourceAttributesWithSchema,
}

impl fmt::Debug for ExportClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ExportClient([private configuration])")
    }
}

// Why a batch was lost, in words an operator can act on. Never the endpoint or a header.
fn failure(reason: &str) -> OTelSdkError {
    OTelSdkError::InternalFailure(reason.to_owned())
}

// Without its URL: the endpoint's path may name a tenant, and the host is logged apart.
fn unsent(error: reqwest::Error) -> OTelSdkError {
    if error.is_timeout() {
        return failure("no answer within two seconds");
    }
    let error = error.without_url();
    let mut chain = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
        source = cause.source();
    }
    failure(&format!("the collector could not be reached: {chain}"))
}

impl ExportClient {
    pub(crate) fn new(
        endpoint: &str,
        headers: HeaderMap,
        ca_file: Option<&Path>,
    ) -> Result<Self, String> {
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(crate::dns::Resolver::default()))
            .timeout(EXPORT_TIMEOUT)
            .connect_timeout(EXPORT_TIMEOUT);
        if let Some(path) = ca_file {
            for certificate in public_roots(path)? {
                builder = builder.add_root_certificate(certificate);
            }
        }
        let client = builder
            .build()
            .map_err(|_| "telemetry HTTPS client could not initialize")?;
        Ok(Self {
            endpoint: endpoint.into(),
            client,
            headers,
            resource: ResourceAttributesWithSchema::default(),
        })
    }
}

fn public_roots(path: &Path) -> Result<Vec<reqwest::Certificate>, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| "TRACING_CA_FILE could not be opened")?;
    let metadata = file
        .metadata()
        .map_err(|_| "TRACING_CA_FILE metadata could not be read")?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 65536 {
        return Err("TRACING_CA_FILE must be a regular public PEM file of 1..65536 bytes".into());
    }
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "TRACING_CA_FILE could not be read")?;
    if bytes.len() as u64 != metadata.len() {
        return Err("TRACING_CA_FILE changed or exceeded its bound".into());
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "TRACING_CA_FILE must contain only public certificates")?;
    let mut inside = false;
    let mut count = 0;
    for line in text
        .lines()
        .map(str::trim_ascii)
        .filter(|line| !line.is_empty())
    {
        match (inside, line) {
            (false, "-----BEGIN CERTIFICATE-----") => inside = true,
            (true, "-----END CERTIFICATE-----") => {
                inside = false;
                count += 1;
                if count > 16 {
                    return Err("TRACING_CA_FILE exceeds 16 certificates".into());
                }
            }
            (true, value)
                if value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte)) => {}
            _ => {
                return Err("TRACING_CA_FILE must contain only public certificates".into());
            }
        }
    }
    if inside || count == 0 {
        return Err("TRACING_CA_FILE must contain complete public certificates".into());
    }
    let roots = reqwest::Certificate::from_pem_bundle(&bytes)
        .map_err(|_| "TRACING_CA_FILE contains an invalid certificate")?;
    if roots.len() != count {
        return Err("TRACING_CA_FILE certificate inventory differs".into());
    }
    Ok(roots)
}

impl SpanExporter for ExportClient {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let request = ExportTraceServiceRequest {
            resource_spans: group_spans_by_resource_and_scope(batch, &self.resource),
        };
        let body = request.encode_to_vec();
        if body.len() > 1024 * 1024 {
            return Err(failure("the batch is larger than 1 MiB"));
        }
        let mut response = self
            .client
            .post(&self.endpoint)
            .headers(self.headers.clone())
            .header("content-type", "application/x-protobuf")
            .body(body)
            .send()
            .await
            .map_err(unsent)?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unsent)? {
            if chunk.len() > 65536 - bytes.len() {
                bytes.fill(0);
                return Err(failure("the collector's answer is larger than 64 KiB"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let result = if (200..300).contains(&status) {
            let parsed = ExportTraceServiceResponse::decode(bytes.as_slice())
                .map_err(|_| failure("the collector's answer is not an OTLP response"))?;
            if parsed
                .partial_success
                .is_some_and(|value| value.rejected_spans > 0 || !value.error_message.is_empty())
            {
                Err(failure("the collector rejected spans of the batch"))
            } else {
                Ok(())
            }
        } else {
            Err(failure(&format!("the collector answered {status}")))
        };
        bytes.fill(0);
        result
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.resource = resource.into();
    }
}
