use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    ActorId, AiCredentialBinding, AiCredentialKind, CredentialOwner, CredentialPurpose,
    CredentialSubject, GitCredentialBinding, GitCredentialKind, HarnessKind, ProfileId,
};
use serde::Serialize;

use crate::data::common::{
    CLOCK_EPOCH_SECS, SAMPLE_ASSET_SECRET_ID, SAMPLE_CREDENTIAL_ID, SAMPLE_EGRESS_SECRET_ID,
    SAMPLE_ENV_SECRET_ID, SAMPLE_GIT_SECRET_ID, SAMPLE_GIT_SSH_SECRET_ID,
    SAMPLE_MCP_GIT_CREDENTIAL_ID, SAMPLE_MCP_LINEAR_CREDENTIAL_ID, actor_id, profile_id,
    secondary_actor_id,
};
pub use crate::data::tokens::{api_tokens, issued_api_token, member_api_tokens};

#[derive(Debug, Clone, Serialize)]
pub struct Delivery {
    pub purpose: CredentialPurpose,
    pub recipient: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CredentialMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<GitCredentialBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiCredentialBinding>,
    pub id: String,
    pub label: String,
    pub owner: CredentialOwner,
    pub is_active: bool,
    pub allowed_profiles: Vec<ProfileId>,
    pub allowed_harnesses: Vec<HarnessKind>,
    pub allowed_environment_names: Vec<String>,
    pub allowed_deliveries: Vec<Delivery>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CredentialRecord {
    pub source: Option<String>,
    pub revision: u64,
    pub version: u64,
    pub metadata: CredentialMetadata,
}

#[derive(Debug, Clone, Serialize)]
pub struct UseGrant {
    pub subject: CredentialSubject,
    pub is_active: bool,
    pub expires_at_unix_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub members: BTreeSet<ActorId>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamRecord {
    pub revision: u64,
    pub team: Team,
}

pub fn secret_sources() -> BTreeMap<String, String> {
    BTreeMap::from([("local".to_owned(), "Encrypted database store".to_owned())])
}

fn local_record(revision: u64, metadata: CredentialMetadata) -> CredentialRecord {
    CredentialRecord {
        source: Some("local".to_owned()),
        revision,
        version: 1,
        metadata,
    }
}

pub fn credentials(populated: bool) -> Vec<CredentialRecord> {
    if !populated {
        return Vec::new();
    }
    vec![
        local_record(
            2,
            CredentialMetadata {
                git: None,
                ai: Some(AiCredentialBinding {
                    provider_id: "anthropic".to_owned(),
                    kind: AiCredentialKind::ApiKey,
                }),
                id: SAMPLE_CREDENTIAL_ID.to_owned(),
                label: "Primary Claude API key".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec!["ANTHROPIC_API_KEY".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "api.example.invalid".to_owned(),
                }],
            },
        ),
        local_record(
            1,
            CredentialMetadata {
                git: Some(GitCredentialBinding {
                    repository: "https://git.example.invalid/demo/service.git".to_owned(),
                    kind: GitCredentialKind::HttpsToken,
                }),
                ai: None,
                id: SAMPLE_GIT_SECRET_ID.to_owned(),
                label: "Demo repository HTTPS token".to_owned(),
                owner: CredentialOwner::User(actor_id()),
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: Vec::new(),
                allowed_environment_names: Vec::new(),
                allowed_deliveries: Vec::new(),
            },
        ),
        local_record(
            1,
            CredentialMetadata {
                git: None,
                ai: None,
                id: SAMPLE_ENV_SECRET_ID.to_owned(),
                label: "Deploy preview token".to_owned(),
                owner: CredentialOwner::User(actor_id()),
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![HarnessKind::Claude, HarnessKind::Codex],
                allowed_environment_names: vec!["DEPLOY_PREVIEW_TOKEN".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "harness".to_owned(),
                }],
            },
        ),
        local_record(
            1,
            CredentialMetadata {
                git: None,
                ai: None,
                id: SAMPLE_ASSET_SECRET_ID.to_owned(),
                label: "Forge remote asset token".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                ],
                allowed_environment_names: vec!["ASSET_AUTH".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::AssetFetch,
                    recipient: "security-audit-skill".to_owned(),
                }],
            },
        ),
    ]
    .into_iter()
    .chain(egress_credentials())
    .chain(mcp_credentials())
    .collect()
}

fn egress_credentials() -> Vec<CredentialRecord> {
    vec![
        local_record(
            1,
            CredentialMetadata {
                git: None,
                ai: None,
                id: SAMPLE_EGRESS_SECRET_ID.to_owned(),
                label: "Anthropic egress API key".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                ],
                allowed_environment_names: Vec::new(),
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::EgressInjection,
                    recipient: "egress:anthropic_api".to_owned(),
                }],
            },
        ),
        local_record(
            1,
            CredentialMetadata {
                git: Some(GitCredentialBinding {
                    repository: "ssh://git@github.com/demo/service.git".to_owned(),
                    kind: GitCredentialKind::SshKey,
                }),
                ai: None,
                id: SAMPLE_GIT_SSH_SECRET_ID.to_owned(),
                label: "GitHub filtered SSH key".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: Vec::new(),
                allowed_environment_names: vec!["GIT_AUTH".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitSshProxy,
                    recipient: "git-ssh:github_ssh".to_owned(),
                }],
            },
        ),
    ]
}

fn mcp_credentials() -> Vec<CredentialRecord> {
    vec![
        local_record(
            1,
            CredentialMetadata {
                git: None,
                ai: None,
                id: SAMPLE_MCP_GIT_CREDENTIAL_ID.to_owned(),
                label: "Git MCP token".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                    HarnessKind::Acp,
                ],
                allowed_environment_names: vec!["GIT_MCP_TOKEN".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::McpServer,
                    recipient: "mcp:git-mcp".to_owned(),
                }],
            },
        ),
        local_record(
            1,
            CredentialMetadata {
                git: None,
                ai: None,
                id: SAMPLE_MCP_LINEAR_CREDENTIAL_ID.to_owned(),
                label: "Linear MCP bearer key".to_owned(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id()],
                allowed_harnesses: vec![
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                    HarnessKind::Acp,
                ],
                allowed_environment_names: vec!["MCP_HEADER_AUTHORIZATION".to_owned()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::McpServer,
                    recipient: "mcp:linear-mcp".to_owned(),
                }],
            },
        ),
    ]
}

pub fn credential_grants() -> Vec<UseGrant> {
    vec![UseGrant {
        subject: CredentialSubject::User(secondary_actor_id()),
        is_active: true,
        expires_at_unix_seconds: Some(CLOCK_EPOCH_SECS + 86_400 * 14),
    }]
}

pub fn teams(populated: bool) -> Vec<TeamRecord> {
    if !populated {
        return Vec::new();
    }
    vec![TeamRecord {
        revision: 1,
        team: Team {
            id: "platform".to_owned(),
            name: "Platform".to_owned(),
            members: BTreeSet::from([actor_id(), secondary_actor_id()]),
            is_active: true,
        },
    }]
}
