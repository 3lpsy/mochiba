use crate::{ApiError, session};
use gatehouse_cli::BootstrapArgs;
use gatehouse_wire::HarnessKind;
use std::path::PathBuf;
use zeroize::Zeroizing;

pub(super) struct Source {
    pub name: &'static str,
    pub label: &'static str,
    pub provider: &'static str,
    pub provider_label: &'static str,
    pub kind: &'static str,
    pub harnesses: Vec<HarnessKind>,
    pub environment: &'static str,
    pub recipient: &'static str,
    pub endpoint: Option<String>,
    pub models: Vec<String>,
    pub is_enabled: bool,
    pub material: Material,
}
pub(super) enum Material {
    Value(Zeroizing<String>),
    File(PathBuf),
}
impl Source {
    pub fn is_native(&self) -> bool {
        matches!(self.material, Material::File(_))
    }
    pub fn value(&self) -> Result<Zeroizing<String>, ApiError> {
        match &self.material {
            Material::Value(value)
                if !value.is_empty() && value.len() <= 65536 && !value.contains('\0') =>
            {
                Ok(value.clone())
            }
            Material::Value(_) => Err(ApiError::Invalid("development provider key exceeds limits")),
            Material::File(path) => {
                let value = session::read_file(path, 65536, false)?;
                let harness = self
                    .recipient
                    .parse()
                    .map_err(|_| ApiError::Invalid("unsupported native auth source"))?;
                orch_runtime::HarnessAuthFile { harness, content: orch_runtime::SecretString::new(value.as_str()) }.ensure_valid()
                    .map_err(|_| ApiError::Invalid(if harness == HarnessKind::Claude {
                        "Claude auth file must contain claudeAiOauth.accessToken and scopes including user:inference; choose the credentials file from the working Claude profile"
                    } else { "Codex auth file must contain native ChatGPT subscription credentials" }))?;
                if harness == HarnessKind::Claude {
                    super::native_auth::report(value.as_str());
                }
                Ok(value)
            }
        }
    }
}
fn native_sources(args: &BootstrapArgs) -> Vec<Source> {
    let mut sources = Vec::new();
    for (path, name, label, kind, harness) in [
        (
            &args.claude_auth_file,
            "claude-subscription",
            "Development Claude subscription",
            "claude_subscription",
            "claude",
        ),
        (
            &args.codex_auth_file,
            "codex-subscription",
            "Development Codex subscription",
            "codex_subscription",
            "codex",
        ),
    ] {
        if let Some(path) = path {
            sources.push(Source {
                name,
                label,
                provider: name,
                provider_label: label,
                kind,
                harnesses: vec![if harness == "claude" {
                    HarnessKind::Claude
                } else {
                    HarnessKind::Codex
                }],
                environment: "HARNESS_AUTH_FILE",
                recipient: harness,
                endpoint: None,
                models: vec![],
                is_enabled: true,
                material: Material::File(path.clone()),
            });
        }
    }
    sources
}

pub(super) fn sources(
    args: &BootstrapArgs,
    read: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Source>, ApiError> {
    let mut sources = native_sources(args);
    for (key, name, label, provider, provider_label, kind, harnesses, environment) in [
        (
            "ANTHROPIC_API_KEY",
            "anthropic-key",
            "Development Anthropic API",
            "anthropic",
            "Anthropic API",
            "anthropic_api",
            vec![HarnessKind::Claude, HarnessKind::OpenCode],
            "ANTHROPIC_API_KEY",
        ),
        (
            "OPENAI_API_KEY",
            "openai-key",
            "Development OpenAI API",
            "openai",
            "OpenAI API",
            "open_ai_api",
            vec![HarnessKind::Codex, HarnessKind::OpenCode],
            "OPENAI_API_KEY",
        ),
        (
            "GEMINI_API_KEY",
            "gemini-key",
            "Development Gemini API",
            "gemini",
            "Gemini API",
            "gemini_api",
            vec![HarnessKind::Antigravity],
            "GEMINI_API_KEY",
        ),
        (
            "CODEX_API_KEY",
            "codex-key",
            "Development Codex API key",
            "openai",
            "OpenAI API",
            "open_ai_api",
            vec![HarnessKind::Codex],
            "OPENAI_API_KEY",
        ),
        (
            "LITELLM_API_KEY",
            "litellm-key",
            "Development LiteLLM",
            "litellm",
            "LiteLLM",
            "open_ai_api",
            vec![HarnessKind::OpenCode],
            "OPENAI_API_KEY",
        ),
    ] {
        if let Some(value) = read(key).filter(|value| !value.is_empty()) {
            let endpoint = match provider {
                "openai" => read("OPENAI_BASE_URL"),
                "litellm" => read("LITELLM_BASE_URL"),
                _ => None,
            }
            .filter(|value| !value.is_empty());
            let is_enabled = provider != "litellm" || endpoint.is_some();
            sources.push(Source {
                name,
                label,
                provider,
                provider_label,
                kind,
                harnesses,
                environment,
                recipient: "provider",
                endpoint,
                models: vec![],
                is_enabled,
                material: Material::Value(Zeroizing::new(value)),
            });
        }
    }
    sources.extend(super::opencode::sources(args, &read)?);
    Ok(sources)
}
