//! Curated one-click service presets expanding into editable least-privilege egress rules.

use std::collections::BTreeSet;

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressPresetSummary, EgressRule, GitSshMatch,
    HttpMethod, InjectionPlacement, InjectionSpec, PathPattern, PlaceholderFormat, ServiceProtocol,
    SshKeyPurpose,
};

use super::presets_extra::{forgejo_preset, oci_preset, package_presets};

pub(super) const SELF_HOSTED_PLACEHOLDER_HOST: &str = "git.example.com";

pub(super) fn https_rule(
    id: &str,
    label: &str,
    host: &str,
    methods: Vec<HttpMethod>,
    paths: Vec<PathPattern>,
    action: EgressAction,
) -> EgressRule {
    EgressRule {
        id: id.into(),
        label: label.into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host { name: host.into() },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods,
            paths,
            git_ssh: None,
        },
        action,
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

pub(super) fn inject_action(
    slot: &str,
    placement: InjectionPlacement,
    placeholder_format: PlaceholderFormat,
) -> EgressAction {
    EgressAction::InterceptAndInject {
        injections: vec![InjectionSpec {
            credential_slot: slot.into(),
            placement,
            placeholder_format,
            scrub_response: true,
        }],
    }
}

pub(super) fn git_ssh_rule(
    id: &str,
    label: &str,
    host: &str,
    slot: &str,
    allow_unbound_host_key: bool,
) -> EgressRule {
    EgressRule {
        id: id.into(),
        label: label.into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host { name: host.into() },
            protocol: ServiceProtocol::GitSsh,
            ports: vec![22],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: Some(GitSshMatch {
                allowed_users: vec!["git".into()],
                known_hosts: String::new(),
                allow_unbound_host_key,
                key_purpose: SshKeyPurpose::SshAuth,
                url_aliases: vec![format!("git@{host}:")],
            }),
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![InjectionSpec {
                credential_slot: slot.into(),
                placement: InjectionPlacement::GitSshAgent,
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: false,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

/// Returns true when a preset targets a self-hosted placeholder domain needing operator input.
pub fn is_self_hosted_preset(preset: &EgressPresetSummary) -> bool {
    preset.rules.iter().any(|rule| {
        matches!(
            &rule.matcher.destination,
            DestinationPattern::Host { name } if name == SELF_HOSTED_PLACEHOLDER_HOST
        )
    })
}

/// Curated one-click egress presets aligned with backend `/api/v1/network/presets`.
pub fn curated_presets() -> Vec<EgressPresetSummary> {
    let mut presets = ai_presets();
    presets.extend(git_presets());
    presets.push(forgejo_preset());
    presets.extend(package_presets());
    presets.push(oci_preset());
    presets
}

fn ai_presets() -> Vec<EgressPresetSummary> {
    vec![
        EgressPresetSummary {
            id: "anthropic_api".into(),
            label: "Anthropic API".into(),
            category: "AI Providers".into(),
            description: "Injects x-api-key for api.anthropic.com requests.".into(),
            credential_slots: vec!["anthropic_api".into()],
            rules: vec![https_rule(
                "preset-anthropic-api",
                "Anthropic API",
                "api.anthropic.com",
                vec![HttpMethod::Post, HttpMethod::Get],
                vec![PathPattern::Prefix {
                    value: "/v1/".into(),
                }],
                inject_action(
                    "anthropic_api",
                    InjectionPlacement::Header {
                        name: "x-api-key".into(),
                        prefix: None,
                    },
                    PlaceholderFormat::AnthropicApiKey,
                ),
            )],
        },
        EgressPresetSummary {
            id: "openai_api".into(),
            label: "OpenAI API".into(),
            category: "AI Providers".into(),
            description: "Injects Bearer token for api.openai.com requests.".into(),
            credential_slots: vec!["openai_api".into()],
            rules: vec![https_rule(
                "preset-openai-api",
                "OpenAI API",
                "api.openai.com",
                vec![HttpMethod::Post, HttpMethod::Get],
                vec![PathPattern::Prefix {
                    value: "/v1/".into(),
                }],
                inject_action(
                    "openai_api",
                    InjectionPlacement::Bearer,
                    PlaceholderFormat::OpenAiApiKey,
                ),
            )],
        },
        EgressPresetSummary {
            id: "gemini_api".into(),
            label: "Gemini API".into(),
            category: "AI Providers".into(),
            description: "Injects x-goog-api-key for generativelanguage.googleapis.com.".into(),
            credential_slots: vec!["gemini_api".into()],
            rules: vec![https_rule(
                "preset-gemini-api",
                "Gemini API",
                "generativelanguage.googleapis.com",
                vec![HttpMethod::Post, HttpMethod::Get],
                vec![PathPattern::Prefix {
                    value: "/v1beta/".into(),
                }],
                inject_action(
                    "gemini_api",
                    InjectionPlacement::Header {
                        name: "x-goog-api-key".into(),
                        prefix: None,
                    },
                    PlaceholderFormat::Opaque,
                ),
            )],
        },
        EgressPresetSummary {
            id: "aws_bedrock".into(),
            label: "AWS Bedrock".into(),
            category: "AI Providers".into(),
            description: "Signs region-scoped Bedrock runtime requests with SigV4.".into(),
            credential_slots: vec!["aws_bedrock".into()],
            rules: vec![https_rule(
                "preset-aws-bedrock",
                "AWS Bedrock Runtime",
                "bedrock-runtime.us-east-1.amazonaws.com",
                vec![HttpMethod::Post, HttpMethod::Get],
                vec![
                    PathPattern::Prefix {
                        value: "/model/".into(),
                    },
                    PathPattern::Prefix {
                        value: "/foundation-models".into(),
                    },
                ],
                inject_action(
                    "aws_bedrock",
                    InjectionPlacement::AwsSigV4 {
                        service: "bedrock".into(),
                        region: "us-east-1".into(),
                    },
                    PlaceholderFormat::AwsAccessKey,
                ),
            )],
        },
    ]
}

fn github_api_preset() -> EgressPresetSummary {
    EgressPresetSummary {
        id: "github_api".into(),
        label: "GitHub API & HTTPS Git".into(),
        category: "Source Control".into(),
        description: "Injects Bearer token for GitHub API and Basic auth for Git HTTPS.".into(),
        credential_slots: vec!["github_token".into()],
        rules: vec![
            https_rule(
                "preset-github-api",
                "GitHub REST & GraphQL API",
                "api.github.com",
                vec![
                    HttpMethod::Get,
                    HttpMethod::Head,
                    HttpMethod::Post,
                    HttpMethod::Put,
                    HttpMethod::Patch,
                    HttpMethod::Delete,
                ],
                vec![PathPattern::Prefix { value: "/".into() }],
                inject_action(
                    "github_token",
                    InjectionPlacement::Bearer,
                    PlaceholderFormat::BearerToken,
                ),
            ),
            https_rule(
                "preset-github-git-https",
                "GitHub HTTPS Git",
                "github.com",
                vec![HttpMethod::Get, HttpMethod::Head, HttpMethod::Post],
                vec![
                    PathPattern::Glob {
                        value: "/*/*/info/refs".into(),
                    },
                    PathPattern::Glob {
                        value: "/*/*/git-upload-pack".into(),
                    },
                    PathPattern::Glob {
                        value: "/*/*/git-receive-pack".into(),
                    },
                ],
                inject_action(
                    "github_token",
                    InjectionPlacement::Basic {
                        username: Some("x-access-token".into()),
                    },
                    PlaceholderFormat::BearerToken,
                ),
            ),
        ],
    }
}

fn git_presets() -> Vec<EgressPresetSummary> {
    vec![
        github_api_preset(),
        EgressPresetSummary {
            id: "github_ssh".into(),
            label: "GitHub Git SSH".into(),
            category: "Source Control".into(),
            description: "Filtered SSH agent proxy for github.com.".into(),
            credential_slots: vec!["github_ssh".into()],
            rules: vec![git_ssh_rule(
                "preset-github-ssh",
                "GitHub Git SSH",
                "github.com",
                "github_ssh",
                false,
            )],
        },
        EgressPresetSummary {
            id: "gitlab_api_ssh".into(),
            label: "GitLab API & Git SSH".into(),
            category: "Source Control".into(),
            description: "PRIVATE-TOKEN header on gitlab.com /api/v4/ and filtered SSH agent."
                .into(),
            credential_slots: vec!["gitlab_token".into(), "gitlab_ssh".into()],
            rules: vec![
                https_rule(
                    "preset-gitlab-api",
                    "GitLab API",
                    "gitlab.com",
                    vec![HttpMethod::Get, HttpMethod::Post, HttpMethod::Put],
                    vec![PathPattern::Prefix {
                        value: "/api/v4/".into(),
                    }],
                    inject_action(
                        "gitlab_token",
                        InjectionPlacement::Header {
                            name: "PRIVATE-TOKEN".into(),
                            prefix: None,
                        },
                        PlaceholderFormat::BearerToken,
                    ),
                ),
                git_ssh_rule(
                    "preset-gitlab-ssh",
                    "GitLab Git SSH",
                    "gitlab.com",
                    "gitlab_ssh",
                    false,
                ),
            ],
        },
    ]
}

/// Appends preset rules with deduplicated rule IDs and optional custom host substitution.
pub fn expand_preset_into_rules_with_host(
    existing_ids: &BTreeSet<String>,
    preset: &EgressPresetSummary,
    custom_host: Option<&str>,
) -> Vec<EgressRule> {
    let replacement = custom_host
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());
    let mut taken = existing_ids.clone();
    let mut added = Vec::with_capacity(preset.rules.len());
    for rule in &preset.rules {
        let mut next = rule.clone();
        if let Some(host) = &replacement {
            if let DestinationPattern::Host { name } = &mut next.matcher.destination
                && name == SELF_HOSTED_PLACEHOLDER_HOST
            {
                name.clone_from(host);
            }
            if let Some(git) = &mut next.matcher.git_ssh {
                for alias in &mut git.url_aliases {
                    if alias.contains(SELF_HOSTED_PLACEHOLDER_HOST) {
                        *alias = alias.replace(SELF_HOSTED_PLACEHOLDER_HOST, host);
                    }
                }
            }
        }
        if !taken.insert(next.id.clone()) {
            let mut suffix = 2_u32;
            loop {
                let candidate = format!("{}-{suffix}", rule.id);
                if taken.insert(candidate.clone()) {
                    next.id = candidate;
                    break;
                }
                suffix += 1;
            }
        }
        added.push(next);
    }
    added
}

/// Appends preset rules with deduplicated rule IDs so repeated insertions stay valid.
#[cfg(test)]
pub fn expand_preset_into_rules(
    existing_ids: &BTreeSet<String>,
    preset: &EgressPresetSummary,
) -> Vec<EgressRule> {
    expand_preset_into_rules_with_host(existing_ids, preset, None)
}
