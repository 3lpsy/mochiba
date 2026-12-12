use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, GitSshMatch, HttpMethod,
    InjectionPlacement, InjectionSpec, PathPattern, PlaceholderFormat, ServiceProtocol,
    SshKeyPurpose,
};

use super::catalog::EgressPreset;

/// Returns the starter `EgressRule` list for a curated `EgressPreset`.
#[allow(clippy::too_many_lines)]
pub fn preset_rules(preset: EgressPreset) -> Vec<EgressRule> {
    match preset {
        EgressPreset::AnthropicApi => vec![inject_https(
            "preset-anthropic-api",
            "Anthropic API",
            DestinationPattern::Host {
                name: "api.anthropic.com".into(),
            },
            vec![HttpMethod::Post, HttpMethod::Get],
            vec![PathPattern::Prefix {
                value: "/v1/".into(),
            }],
            InjectionSpec {
                credential_slot: "anthropic_api".into(),
                placement: InjectionPlacement::Header {
                    name: "x-api-key".into(),
                    prefix: None,
                },
                placeholder_format: PlaceholderFormat::AnthropicApiKey,
                scrub_response: true,
            },
        )],
        EgressPreset::OpenAiApi => vec![inject_https(
            "preset-openai-api",
            "OpenAI API",
            DestinationPattern::Host {
                name: "api.openai.com".into(),
            },
            vec![HttpMethod::Post, HttpMethod::Get],
            vec![PathPattern::Prefix {
                value: "/v1/".into(),
            }],
            InjectionSpec {
                credential_slot: "openai_api".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::OpenAiApiKey,
                scrub_response: true,
            },
        )],
        EgressPreset::GeminiApi => vec![inject_https(
            "preset-gemini-api",
            "Gemini API",
            DestinationPattern::Host {
                name: "generativelanguage.googleapis.com".into(),
            },
            vec![HttpMethod::Post, HttpMethod::Get],
            vec![PathPattern::Prefix {
                value: "/v1beta/".into(),
            }],
            InjectionSpec {
                credential_slot: "gemini_api".into(),
                placement: InjectionPlacement::Header {
                    name: "x-goog-api-key".into(),
                    prefix: None,
                },
                placeholder_format: PlaceholderFormat::Opaque,
                scrub_response: true,
            },
        )],
        EgressPreset::AwsBedrock => vec![inject_https(
            "preset-aws-bedrock",
            "AWS Bedrock Runtime",
            DestinationPattern::Host {
                name: "bedrock-runtime.us-east-1.amazonaws.com".into(),
            },
            vec![HttpMethod::Post, HttpMethod::Get],
            vec![
                PathPattern::Prefix {
                    value: "/model/".into(),
                },
                PathPattern::Prefix {
                    value: "/foundation-models".into(),
                },
            ],
            InjectionSpec {
                credential_slot: "aws_bedrock".into(),
                placement: InjectionPlacement::AwsSigV4 {
                    service: "bedrock".into(),
                    region: "us-east-1".into(),
                },
                placeholder_format: PlaceholderFormat::AwsAccessKey,
                scrub_response: true,
            },
        )],
        EgressPreset::GitHubApi => github_api_rules(),
        EgressPreset::GitHubSsh => vec![git_ssh_rule(
            "preset-github-ssh",
            "GitHub Git SSH",
            "github.com",
            "github_ssh",
            false,
        )],
        EgressPreset::GitLabApiSsh => vec![
            inject_https(
                "preset-gitlab-api",
                "GitLab API",
                DestinationPattern::Host {
                    name: "gitlab.com".into(),
                },
                vec![HttpMethod::Get, HttpMethod::Post, HttpMethod::Put],
                vec![PathPattern::Prefix {
                    value: "/api/v4/".into(),
                }],
                InjectionSpec {
                    credential_slot: "gitlab_token".into(),
                    placement: InjectionPlacement::Header {
                        name: "PRIVATE-TOKEN".into(),
                        prefix: None,
                    },
                    placeholder_format: PlaceholderFormat::BearerToken,
                    scrub_response: true,
                },
            ),
            git_ssh_rule(
                "preset-gitlab-ssh",
                "GitLab Git SSH",
                "gitlab.com",
                "gitlab_ssh",
                false,
            ),
        ],
        EgressPreset::ForgejoSsh => vec![
            inject_https(
                "preset-forgejo-api",
                "Forgejo API",
                DestinationPattern::Host {
                    name: "git.example.com".into(),
                },
                vec![HttpMethod::Get, HttpMethod::Post, HttpMethod::Patch],
                vec![PathPattern::Prefix {
                    value: "/api/v1/".into(),
                }],
                InjectionSpec {
                    credential_slot: "forgejo_token".into(),
                    placement: InjectionPlacement::Header {
                        name: "Authorization".into(),
                        prefix: Some("token ".into()),
                    },
                    placeholder_format: PlaceholderFormat::BearerToken,
                    scrub_response: true,
                },
            ),
            git_ssh_rule(
                "preset-forgejo-ssh",
                "Forgejo Git SSH",
                "git.example.com",
                "forgejo_ssh",
                true,
            ),
        ],
        EgressPreset::NpmRegistry => vec![readonly_https(
            "preset-npm-registry",
            "npm Registry",
            "registry.npmjs.org",
        )],
        EgressPreset::CratesIo => vec![
            readonly_https("preset-crates-index", "crates.io Index", "index.crates.io"),
            readonly_https(
                "preset-crates-static",
                "crates.io Downloads",
                "static.crates.io",
            ),
            readonly_https("preset-crates-api", "crates.io API", "crates.io"),
        ],
        EgressPreset::PyPi => vec![
            readonly_https("preset-pypi-simple", "PyPI Index", "pypi.org"),
            readonly_https(
                "preset-pypi-files",
                "PyPI Package Files",
                "files.pythonhosted.org",
            ),
        ],
        EgressPreset::DockerHub => vec![
            readonly_https(
                "preset-docker-registry",
                "Docker Hub Registry",
                "registry-1.docker.io",
            ),
            readonly_https("preset-docker-auth", "Docker Hub Auth", "auth.docker.io"),
            readonly_https(
                "preset-docker-cdn",
                "Docker Hub Blobs",
                "production.cloudflare.docker.com",
            ),
            readonly_https("preset-ghcr", "GHCR Registry", "ghcr.io"),
        ],
    }
}

fn github_api_rules() -> Vec<EgressRule> {
    vec![
        inject_https(
            "preset-github-api",
            "GitHub REST & GraphQL API",
            DestinationPattern::Host {
                name: "api.github.com".into(),
            },
            vec![
                HttpMethod::Get,
                HttpMethod::Head,
                HttpMethod::Post,
                HttpMethod::Put,
                HttpMethod::Patch,
                HttpMethod::Delete,
            ],
            vec![PathPattern::Prefix { value: "/".into() }],
            InjectionSpec {
                credential_slot: "github_token".into(),
                placement: InjectionPlacement::Bearer,
                placeholder_format: PlaceholderFormat::BearerToken,
                scrub_response: true,
            },
        ),
        inject_https(
            "preset-github-git-https",
            "GitHub HTTPS Git",
            DestinationPattern::Host {
                name: "github.com".into(),
            },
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
            InjectionSpec {
                credential_slot: "github_token".into(),
                placement: InjectionPlacement::Basic {
                    username: Some("x-access-token".into()),
                },
                placeholder_format: PlaceholderFormat::BearerToken,
                scrub_response: true,
            },
        ),
    ]
}

fn inject_https(
    id: &str,
    label: &str,
    destination: DestinationPattern,
    methods: Vec<HttpMethod>,
    paths: Vec<PathPattern>,
    injection: InjectionSpec,
) -> EgressRule {
    EgressRule {
        id: id.into(),
        label: label.into(),
        enabled: true,
        matcher: EgressMatch {
            destination,
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods,
            paths,
            git_ssh: None,
        },
        action: EgressAction::InterceptAndInject {
            injections: vec![injection],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

fn readonly_https(id: &str, label: &str, host: &str) -> EgressRule {
    EgressRule {
        id: id.into(),
        label: label.into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host { name: host.into() },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Get, HttpMethod::Head],
            paths: vec![PathPattern::Prefix { value: "/".into() }],
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

fn git_ssh_rule(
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
