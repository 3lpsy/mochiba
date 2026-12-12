use std::collections::BTreeSet;

use gatehouse_wire::{
    ApprovalPolicy, AssetKind, AssetPlacement, CredentialDeliveryMode, ExecutionTarget,
    HarnessKind, PlaceholderFormat, ProfileId, ProfileSecretBinding, ResolvedAsset,
    RuntimeConstraints, SessionAction, SessionIdentity,
};
use gatehouse_workspace::{
    AcquisitionRoute, Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess,
    WorkspacePlacement, WorkspaceSource,
};
use serde::Serialize;

use crate::data::common::{
    Catalog, Document, SAMPLE_EGRESS_SECRET_ID, SAMPLE_ENV_SECRET_ID, SAMPLE_GIT_SSH_SECRET_ID,
    SAMPLE_SCRATCH_WORKSPACE_ID, SAMPLE_TUNNEL_ID, SAMPLE_WORKSPACE_ID, Versioned, actor_id,
    profile_id,
};

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub harnesses: BTreeSet<HarnessKind>,
    pub workspace_roots: Vec<String>,
    pub execution: ExecutionTarget,
    pub runtime: RuntimeConstraints,
    pub enabled: bool,
    pub max_sessions: u32,
    pub allowed_actions: BTreeSet<SessionAction>,
    pub approval_policies: BTreeSet<ApprovalPolicy>,
    pub skill_ids: BTreeSet<String>,
    pub secret_bindings: Vec<gatehouse_wire::ProfileSecretBinding>,
    pub tunnel_ids: BTreeSet<String>,
    pub assets: Vec<ResolvedAsset>,
    pub agent_tools: gatehouse_wire::AgentToolPolicy,
    pub allowed_mcp_server_ids: BTreeSet<String>,
    pub acp_agent_ids: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceGitSupport {
    pub gatehouse: bool,
    pub can_use: bool,
    pub git_credential_profiles: Option<Vec<ProfileId>>,
    pub has_ready_placement: bool,
    pub placement_machine_id: Option<String>,
    pub placement_storage_id: Option<String>,
}

pub fn profiles_catalog(populated: bool) -> Catalog<Profile> {
    if !populated {
        return Catalog {
            items: vec![],
            next: None,
        };
    }
    let instruction_asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "instructions/coding-standards.md",
        b"Keep crates small, prefer strong types, and validate inputs at boundaries.\n".to_vec(),
    )
    .approved();
    Catalog {
        items: vec![Document {
            id: profile_id().to_string(),
            revision: 3,
            value: Profile {
                id: profile_id(),
                name: "Standard Sandbox".to_owned(),
                harnesses: BTreeSet::from([
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                    HarnessKind::Acp,
                ]),
                workspace_roots: vec!["/srv/workspaces".to_owned()],
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                runtime: RuntimeConstraints::default(),
                enabled: true,
                max_sessions: 6,
                allowed_actions: BTreeSet::from([
                    SessionAction::Start,
                    SessionAction::SendInput,
                    SessionAction::Observe,
                    SessionAction::BrowseFiles,
                    SessionAction::CreateFiles,
                    SessionAction::WriteFiles,
                    SessionAction::DeleteFiles,
                    SessionAction::Terminal,
                    SessionAction::RespondApproval,
                    SessionAction::Interrupt,
                    SessionAction::Terminate,
                ]),
                approval_policies: BTreeSet::from([
                    ApprovalPolicy::OnRequest,
                    ApprovalPolicy::Never,
                ]),
                skill_ids: BTreeSet::from(["rust-review".to_owned()]),
                secret_bindings: vec![
                    ProfileSecretBinding {
                        credential_id: SAMPLE_EGRESS_SECRET_ID.to_owned(),
                        environment_name: String::new(),
                        harnesses: BTreeSet::from([HarnessKind::Claude, HarnessKind::Codex]),
                        delivery: CredentialDeliveryMode::EgressInjected {
                            placeholder_format: PlaceholderFormat::AnthropicApiKey,
                        },
                        credential_slot: Some("anthropic_api".to_owned()),
                    },
                    ProfileSecretBinding {
                        credential_id: SAMPLE_GIT_SSH_SECRET_ID.to_owned(),
                        environment_name: String::new(),
                        harnesses: BTreeSet::from([HarnessKind::Claude, HarnessKind::Codex]),
                        delivery: CredentialDeliveryMode::SshProxy,
                        credential_slot: Some("github_ssh".to_owned()),
                    },
                    ProfileSecretBinding {
                        credential_id: SAMPLE_ENV_SECRET_ID.to_owned(),
                        environment_name: "DEPLOY_PREVIEW_TOKEN".to_owned(),
                        harnesses: BTreeSet::from([HarnessKind::Claude]),
                        delivery: CredentialDeliveryMode::DirectEnv,
                        credential_slot: None,
                    },
                ],
                tunnel_ids: BTreeSet::from([SAMPLE_TUNNEL_ID.to_owned()]),
                assets: vec![instruction_asset],
                agent_tools: crate::data::agent_tools::sample_agent_tool_policy(),
                allowed_mcp_server_ids: BTreeSet::from([
                    "git-mcp".to_owned(),
                    "linear-mcp".to_owned(),
                ]),
                acp_agent_ids: BTreeSet::from(["cursor".to_owned(), "kiro".to_owned()]),
            },
        }],
        next: None,
    }
}

pub fn sample_workspace() -> Versioned<Workspace> {
    Versioned {
        revision: 4,
        value: Workspace {
            id: SAMPLE_WORKSPACE_ID.to_owned(),
            label: "demo-api".to_owned(),
            owner_id: actor_id(),
            enabled: true,
            allowed_profiles: BTreeSet::from([profile_id()]),
            access: WorkspaceAccess::default(),
            source: WorkspaceSource::Git {
                repository: "https://git.example.invalid/demo/service.git".to_owned(),
                reference: "main".to_owned(),
                credential_id: None,
                acquisition: AcquisitionRoute::Orchestrator,
                ssh_known_hosts: None,
                ca_pem: None,
            },
            durability: Durability::Persistent,
            placement: PlacementPolicy::Orchestrator {
                machine_id: "worker-alpha".to_owned(),
            },
            transfer: TransferPolicy::default(),
        },
    }
}

pub fn sample_scratch_workspace() -> Versioned<Workspace> {
    Versioned {
        revision: 1,
        value: Workspace {
            id: SAMPLE_SCRATCH_WORKSPACE_ID.to_owned(),
            label: "scratch-sandbox".to_owned(),
            owner_id: actor_id(),
            enabled: true,
            allowed_profiles: BTreeSet::from([profile_id()]),
            access: WorkspaceAccess::default(),
            source: WorkspaceSource::Empty,
            durability: Durability::Scratch,
            placement: PlacementPolicy::Orchestrator {
                machine_id: "worker-alpha".to_owned(),
            },
            transfer: TransferPolicy::default(),
        },
    }
}

pub fn workspaces(populated: bool) -> Vec<Versioned<Workspace>> {
    if populated {
        vec![sample_workspace(), sample_scratch_workspace()]
    } else {
        Vec::new()
    }
}

pub fn workspace_placement() -> WorkspacePlacement {
    WorkspacePlacement {
        id: "place-demo-api".to_owned(),
        workspace_id: SAMPLE_WORKSPACE_ID.to_owned(),
        machine_id: "worker-alpha".to_owned(),
        path: "/srv/workspaces/demo-api".to_owned(),
        storage_id: None,
        generation: 2,
        checked_out_commit: Some("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned()),
    }
}

pub fn workspace_git_support() -> WorkspaceGitSupport {
    WorkspaceGitSupport {
        gatehouse: true,
        can_use: true,
        git_credential_profiles: Some(vec![profile_id()]),
        has_ready_placement: true,
        placement_machine_id: Some("worker-alpha".to_owned()),
        placement_storage_id: None,
    }
}
