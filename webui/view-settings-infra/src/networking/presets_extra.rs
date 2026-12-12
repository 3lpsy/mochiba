//! Forgejo, package registry, and OCI registry curated egress presets.

use gatehouse_wire::{
    EgressAction, EgressPresetSummary, HttpMethod, InjectionPlacement, PathPattern,
    PlaceholderFormat,
};

use super::presets::{git_ssh_rule, https_rule, inject_action};

pub(super) fn forgejo_preset() -> EgressPresetSummary {
    EgressPresetSummary {
        id: "forgejo_ssh".into(),
        label: "Forgejo API & Git SSH".into(),
        category: "Source Control".into(),
        description:
            "Token header on Forgejo /api/v1/ and filtered SSH agent for self-hosted Forgejo."
                .into(),
        credential_slots: vec!["forgejo_token".into(), "forgejo_ssh".into()],
        rules: vec![
            https_rule(
                "preset-forgejo-api",
                "Forgejo API",
                "git.example.com",
                vec![HttpMethod::Get, HttpMethod::Post, HttpMethod::Patch],
                vec![PathPattern::Prefix {
                    value: "/api/v1/".into(),
                }],
                inject_action(
                    "forgejo_token",
                    InjectionPlacement::Header {
                        name: "Authorization".into(),
                        prefix: Some("token ".into()),
                    },
                    PlaceholderFormat::BearerToken,
                ),
            ),
            git_ssh_rule(
                "preset-forgejo-ssh",
                "Forgejo Git SSH",
                "git.example.com",
                "forgejo_ssh",
                true,
            ),
        ],
    }
}

pub(super) fn package_presets() -> Vec<EgressPresetSummary> {
    let read_only = || vec![HttpMethod::Get, HttpMethod::Head];
    vec![
        EgressPresetSummary {
            id: "crates_io".into(),
            label: "crates.io".into(),
            category: "Packages".into(),
            description: "Read-only Cargo index and crate downloads.".into(),
            credential_slots: Vec::new(),
            rules: vec![
                https_rule(
                    "preset-crates-index",
                    "crates.io index",
                    "index.crates.io",
                    read_only(),
                    vec![PathPattern::Prefix { value: "/".into() }],
                    EgressAction::Allow,
                ),
                https_rule(
                    "preset-crates-static",
                    "crates.io static",
                    "static.crates.io",
                    read_only(),
                    vec![PathPattern::Prefix {
                        value: "/crates/".into(),
                    }],
                    EgressAction::Allow,
                ),
            ],
        },
        EgressPresetSummary {
            id: "npm_registry".into(),
            label: "npm Registry".into(),
            category: "Packages".into(),
            description: "Read-only npm package metadata and tarballs.".into(),
            credential_slots: Vec::new(),
            rules: vec![https_rule(
                "preset-npm",
                "npm registry",
                "registry.npmjs.org",
                read_only(),
                vec![PathPattern::Prefix { value: "/".into() }],
                EgressAction::Allow,
            )],
        },
        EgressPresetSummary {
            id: "pypi".into(),
            label: "PyPI".into(),
            category: "Packages".into(),
            description: "Read-only PyPI simple index and wheel downloads.".into(),
            credential_slots: Vec::new(),
            rules: vec![
                https_rule(
                    "preset-pypi-index",
                    "PyPI simple",
                    "pypi.org",
                    read_only(),
                    vec![PathPattern::Prefix {
                        value: "/simple/".into(),
                    }],
                    EgressAction::Allow,
                ),
                https_rule(
                    "preset-pypi-files",
                    "PyPI files",
                    "files.pythonhosted.org",
                    read_only(),
                    vec![PathPattern::Prefix {
                        value: "/packages/".into(),
                    }],
                    EgressAction::Allow,
                ),
            ],
        },
    ]
}

pub(super) fn oci_preset() -> EgressPresetSummary {
    let read_only = || vec![HttpMethod::Get, HttpMethod::Head];
    EgressPresetSummary {
        id: "docker_hub".into(),
        label: "Docker / GHCR / OCI".into(),
        category: "Containers".into(),
        description: "Pull-only access to Docker Hub and GHCR v2 endpoints.".into(),
        credential_slots: Vec::new(),
        rules: vec![
            https_rule(
                "preset-docker-registry",
                "Docker Hub registry",
                "registry-1.docker.io",
                read_only(),
                vec![PathPattern::Prefix {
                    value: "/v2/".into(),
                }],
                EgressAction::Allow,
            ),
            https_rule(
                "preset-docker-auth",
                "Docker Hub auth",
                "auth.docker.io",
                vec![HttpMethod::Get],
                vec![PathPattern::Prefix {
                    value: "/token".into(),
                }],
                EgressAction::Allow,
            ),
            https_rule(
                "preset-ghcr",
                "GHCR registry",
                "ghcr.io",
                read_only(),
                vec![PathPattern::Prefix {
                    value: "/v2/".into(),
                }],
                EgressAction::Allow,
            ),
        ],
    }
}
