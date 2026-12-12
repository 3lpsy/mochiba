use crate::ProviderKind;
use gatehouse_wire::{
    BedrockConfig, InjectionPlacement, PlaceholderFormat, ProviderEndpoint, ServiceProtocol,
};

/// Default egress host, path, placeholder, and injection placement for an AI provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEgressDescriptor {
    pub slot: String,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub path_prefix: String,
    pub placement: InjectionPlacement,
    pub placeholder_format: PlaceholderFormat,
}

/// Returns the default egress injection descriptor for API-backed AI providers.
pub fn provider_egress_descriptor(
    kind: ProviderKind,
    endpoint: Option<&ProviderEndpoint>,
    bedrock: Option<&BedrockConfig>,
) -> Option<ProviderEgressDescriptor> {
    match kind {
        ProviderKind::AnthropicApi => {
            let (host, port, protocol, path_prefix) =
                endpoint_parts(endpoint, "api.anthropic.com", "/v1/");
            Some(ProviderEgressDescriptor {
                slot: "anthropic_api".into(),
                host,
                port,
                protocol,
                path_prefix,
                placement: InjectionPlacement::Header {
                    name: "x-api-key".into(),
                    prefix: None,
                },
                placeholder_format: PlaceholderFormat::AnthropicApiKey,
            })
        }
        ProviderKind::OpenAiApi => {
            let (host, port, protocol, path_prefix) =
                endpoint_parts(endpoint, "api.openai.com", "/v1/");
            Some(ProviderEgressDescriptor {
                slot: "openai_api".into(),
                host,
                port,
                protocol,
                path_prefix,
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::OpenAiApiKey,
            })
        }
        ProviderKind::GeminiApi => {
            let (host, port, protocol, path_prefix) =
                endpoint_parts(endpoint, "generativelanguage.googleapis.com", "/v1");
            Some(ProviderEgressDescriptor {
                slot: "gemini_api".into(),
                host,
                port,
                protocol,
                path_prefix,
                placement: InjectionPlacement::Header {
                    name: "x-goog-api-key".into(),
                    prefix: None,
                },
                placeholder_format: PlaceholderFormat::Opaque,
            })
        }
        ProviderKind::OpenCodeZen => {
            let (host, port, protocol, path_prefix) =
                endpoint_parts(endpoint, "opencode.ai", "/zen/");
            Some(ProviderEgressDescriptor {
                slot: "opencode_zen".into(),
                host,
                port,
                protocol,
                path_prefix,
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::BearerToken,
            })
        }
        ProviderKind::Bedrock => {
            let region = bedrock.map_or("us-east-1", |cfg| cfg.region.as_str());
            let default_host = format!("bedrock-runtime.{region}.amazonaws.com");
            let custom = bedrock.and_then(|cfg| cfg.endpoint.as_deref());
            let (host, port, protocol, path_prefix) = url_parts(custom, &default_host, "/");
            Some(ProviderEgressDescriptor {
                slot: "aws_bedrock".into(),
                host,
                port,
                protocol,
                path_prefix,
                placement: InjectionPlacement::AwsSigV4 {
                    service: "bedrock".into(),
                    region: region.to_owned(),
                },
                placeholder_format: PlaceholderFormat::AwsAccessKey,
            })
        }
        ProviderKind::ClaudeSubscription | ProviderKind::CodexSubscription => None,
    }
}

fn endpoint_parts(
    endpoint: Option<&ProviderEndpoint>,
    default_host: &str,
    default_path: &str,
) -> (String, u16, ServiceProtocol, String) {
    url_parts(
        endpoint.map(|ep| ep.url.as_str()),
        default_host,
        default_path,
    )
}

fn url_parts(
    raw_url: Option<&str>,
    default_host: &str,
    default_path: &str,
) -> (String, u16, ServiceProtocol, String) {
    let Some(raw) = raw_url else {
        return (
            default_host.to_owned(),
            443,
            ServiceProtocol::Https,
            default_path.to_owned(),
        );
    };
    let (protocol, rest) = if let Some(stripped) = raw.strip_prefix("http://") {
        (ServiceProtocol::Http, stripped)
    } else if let Some(stripped) = raw.strip_prefix("https://") {
        (ServiceProtocol::Https, stripped)
    } else {
        return (
            default_host.to_owned(),
            443,
            ServiceProtocol::Https,
            default_path.to_owned(),
        );
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let default_port = if protocol == ServiceProtocol::Http {
        80
    } else {
        443
    };
    let (host_raw, port) = if let Some(bracket_end) =
        authority.strip_prefix('[').and_then(|s| s.find(']'))
        && bracket_end > 0
    {
        let host = &authority[1..=bracket_end];
        let port = authority[bracket_end + 2..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        (host, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        match p.parse::<u16>() {
            Ok(port) => (h, port),
            Err(_) => (authority, default_port),
        }
    } else {
        (authority, default_port)
    };
    let host = if host_raw.is_empty() {
        default_host.to_owned()
    } else {
        host_raw.to_ascii_lowercase()
    };
    let path_clean = path.split(['?', '#']).next().unwrap_or("");
    let path_prefix = if path_clean.is_empty() || path_clean == "/" {
        default_path.to_owned()
    } else {
        path_clean.to_owned()
    };
    (host, port, protocol, path_prefix)
}
