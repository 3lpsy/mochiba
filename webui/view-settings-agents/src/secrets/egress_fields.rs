//! Fields for `SecretKind::EgressProxy` credentialless egress injection secrets.

use dioxus::prelude::*;
use gatehouse_wire::PlaceholderFormat;

use super::scope::SecretDraft;

pub(super) const PLACEHOLDER_FORMATS: [(PlaceholderFormat, &str); 5] = [
    (PlaceholderFormat::Opaque, "Opaque (mochiba_ph_...)"),
    (
        PlaceholderFormat::AnthropicApiKey,
        "Anthropic (sk-ant-mochiba-...)",
    ),
    (
        PlaceholderFormat::OpenAiApiKey,
        "OpenAI (sk-proj-mochiba-...)",
    ),
    (PlaceholderFormat::BearerToken, "Bearer (mochiba_tok_...)"),
    (
        PlaceholderFormat::AwsAccessKey,
        "AWS Access Key (AKIAMOCHIBA...)",
    ),
];

pub(super) fn format_id(fmt: PlaceholderFormat) -> &'static str {
    match fmt {
        PlaceholderFormat::Opaque => "opaque",
        PlaceholderFormat::AnthropicApiKey => "anthropic_api_key",
        PlaceholderFormat::OpenAiApiKey => "open_ai_api_key",
        PlaceholderFormat::BearerToken => "bearer_token",
        PlaceholderFormat::AwsAccessKey => "aws_access_key",
    }
}

pub(super) fn parse_format_id(value: &str) -> PlaceholderFormat {
    match value {
        "anthropic_api_key" => PlaceholderFormat::AnthropicApiKey,
        "open_ai_api_key" => PlaceholderFormat::OpenAiApiKey,
        "bearer_token" => PlaceholderFormat::BearerToken,
        "aws_access_key" => PlaceholderFormat::AwsAccessKey,
        _ => PlaceholderFormat::Opaque,
    }
}

#[component]
pub(super) fn EgressSecretFields(mut value: Signal<SecretDraft>) -> Element {
    rsx! {
        label { class: "full", "Credential slot"
            input {
                aria_label: "Egress credential slot",
                required: true,
                placeholder: "anthropic_api",
                value: value.read().egress_slot.clone(),
                oninput: move |e| value.write().egress_slot = e.value(),
            }
            small { "Lowercase identifier [a-z0-9_-] referenced by egress policy injection rules (stored as egress:<name>, or * for any slot)." }
        }
        label { class: "full", "Placeholder environment variable (optional)"
            input {
                aria_label: "Egress placeholder environment variable",
                placeholder: "MY_API_KEY",
                value: value.read().environment.clone(),
                oninput: move |e| value.write().environment = e.value(),
            }
            small { "If set, sandboxes receive an opaque placeholder in this env var; configure placeholder format on profile bindings or egress rules." }
        }
        p { class: "full muted", "Credentialless egress secrets never enter sandbox environments or Tier 2 JIT workers." }
    }
}
