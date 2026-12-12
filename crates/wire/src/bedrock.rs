use serde::{Deserialize, Serialize};

use crate::{EnsureValid, ValidationErrors, validation::ValidationBuilder};

/// AWS Bedrock runtime routing parameters for Claude sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BedrockConfig {
    pub region: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

/// Returns whether a string matches a canonical AWS region identifier such as `us-east-1`.
pub fn is_valid_aws_region(value: &str) -> bool {
    if !(6..=32).contains(&value.len()) {
        return false;
    }
    let parts: Vec<&str> = value.split('-').collect();
    if parts.len() < 3 || parts.len() > 4 {
        return false;
    }
    let first = parts[0];
    let last = parts[parts.len() - 1];
    let middle = &parts[1..parts.len() - 1];
    first.len() == 2
        && first.bytes().all(|b| b.is_ascii_lowercase())
        && middle.iter().all(|seg| {
            !seg.is_empty() && seg.len() <= 16 && seg.bytes().all(|b| b.is_ascii_lowercase())
        })
        && (1..=2).contains(&last.len())
        && last.bytes().all(|b| b.is_ascii_digit())
        && !last.starts_with('0')
}

impl EnsureValid for BedrockConfig {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.require(
            is_valid_aws_region(&self.region),
            "region",
            "invalid_region",
            "must be a lowercase AWS region identifier such as us-east-1",
        );
        if let Some(url) = &self.endpoint {
            let valid = url.len() <= 2048
                && !url.chars().any(char::is_control)
                && url::Url::parse(url).is_ok_and(|parsed| {
                    parsed.scheme() == "https"
                        && parsed.host_str().is_some()
                        && parsed.username().is_empty()
                        && parsed.password().is_none()
                        && parsed.query().is_none()
                        && parsed.fragment().is_none()
                });
            validation.require(
                valid,
                "endpoint",
                "invalid_endpoint",
                "must be an HTTPS URL without credentials, query, or fragment",
            );
        }
        validation.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_canonical_aws_regions_and_rejects_malformed_values() {
        for region in [
            "us-east-1",
            "us-west-2",
            "eu-central-1",
            "ap-southeast-4",
            "us-gov-west-1",
            "us-iso-east-1",
            "cn-northwest-1",
        ] {
            assert!(is_valid_aws_region(region), "expected valid: {region}");
        }
        for region in [
            "",
            "us",
            "us-east",
            "us-1",
            "US-EAST-1",
            "us-east-0",
            "us-east-01",
            "us-east-1 ",
            "us-east-1;id",
            "us_east_1",
            "a-b-c-d-1",
        ] {
            assert!(!is_valid_aws_region(region), "expected invalid: {region}");
        }
    }

    #[test]
    fn bedrock_config_requires_https_endpoint_when_present() {
        let valid = BedrockConfig {
            region: "us-east-1".into(),
            endpoint: Some("https://bedrock-runtime.us-east-1.amazonaws.com".into()),
        };
        assert!(valid.ensure_valid().is_ok());

        for endpoint in [
            "http://bedrock.example.test",
            "https://user:pass@bedrock.example.test",
            "https://bedrock.example.test?foo=bar",
            "https://bedrock.example.test#frag",
            "not-a-url",
        ] {
            let invalid = BedrockConfig {
                region: "us-east-1".into(),
                endpoint: Some(endpoint.into()),
            };
            assert!(
                invalid.ensure_valid().is_err(),
                "expected invalid: {endpoint}"
            );
        }
    }
}
