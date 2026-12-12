use super::config::Error;
use gatehouse_wire::{
    ActorId, ApprovalPolicy, ExecutionTarget, HarnessKind, ProfileId, SessionAction,
    SessionIdentity,
};
use mochiba_accounts::{ApiTokens as _, CreateUser, UserAccounts as _};
use mochiba_notification_delivery::NotificationWorker as _;
use mochiba_sessions::SessionPolicy as _;
use mochiba_source_control::GitAccess as _;
use mochiba_state::{Gatehouse, Principal, Profile};
use mochiba_workspaces::WorkspaceArtifactsConfiguration as _;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};

#[derive(Serialize, Deserialize)]
pub(super) struct Setup {
    pub actor_id: ActorId,
    pub profile_id: ProfileId,
}
pub(super) async fn initialize(
    directory: &Path,
    workspace: &Path,
    username: &str,
    password: &str,
) -> Result<(Gatehouse, Principal, Setup), Error> {
    ensure_private(directory)?;
    std::fs::create_dir_all(workspace)?;
    let ca =
        gatehouse_identity::IdentityAuthority::load_or_create(directory.join("identity"), now())?;
    let url = format!(
        "sqlite://{}?mode=rwc",
        directory.join("gatehouse.db").display()
    );
    let store = gatehouse_store::Store::connect(&url).await?;
    let vault = gatehouse_vault::Vault::open(store.clone(), &directory.join("vault.key")).await?;
    let attachments = Arc::new(mochiba_state::attachments::AttachmentStore::new(
        directory.join("attachments"),
    )?);
    let server = Gatehouse::new(store, Arc::new(ca))
        .with_vault(Arc::new(vault.with_provider_env()?))
        .with_attachments(attachments)
        .with_notifications_env()?
        .with_voice_env()?
        .with_rum_env()?
        .with_forges_env()?
        .with_workspace_git_env(directory)?;
    if let Some(document) = server.store.get("dev_setup", "local").await? {
        let setup: Setup = serde_json::from_value(document.value)?;
        let document = server
            .store
            .get("users", &setup.actor_id.to_string())
            .await?
            .ok_or("development user missing")?;
        if document.value["username"] != username || document.value["enabled"] != true {
            return Err("development user was renamed or disabled; explicit administrator recovery required".into());
        }
        let principal: Principal = serde_json::from_value(document.value["principal"].clone())?;
        if !principal.is_admin {
            return Err(
                "development administrator was demoted; automatic restoration refused".into(),
            );
        }
        tracing::info!(
            "using existing development account; environment password does not replace its stored password"
        );
        return Ok((server, principal, setup));
    }
    if !server.store.list("users", 1).await?.is_empty() {
        return Err("refusing to initialize development account in an existing server".into());
    }
    let bootstrap = ActorId::new();
    let token = gatehouse_identity::ApiToken::mint()?;
    server.bootstrap(bootstrap, token.expose_secret()).await?;
    let admin = server.authenticate(token.expose_secret()).await?;
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: principal.clone(),
                username: username.into(),
                password: Some(password.into()),
            },
        )
        .await?;
    let setup = Setup {
        actor_id: principal.actor_id,
        profile_id: ProfileId::new(),
    };
    let profile = development_profile(&setup, workspace);
    server.put_profile(&admin, None, profile).await?;
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "dev_setup".into(),
            id: "local".into(),
            expected_revision: None,
            value: Some(serde_json::to_value(&setup)?),
        }])
        .await?;
    Ok((server, principal, setup))
}
pub(super) fn ensure_private(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if !path.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 {
        return Err("development state directory must be private, regular directory".into());
    }
    Ok(())
}
pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn development_profile(setup: &Setup, workspace: &Path) -> Profile {
    Profile {
        id: setup.profile_id,
        name: "local-development".into(),
        harnesses: [
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::OpenCode,
            HarnessKind::Antigravity,
        ]
        .into(),
        workspace_roots: vec![workspace.to_string_lossy().into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [
            SessionAction::Start,
            SessionAction::SendInput,
            SessionAction::Observe,
            SessionAction::RespondApproval,
            SessionAction::Interrupt,
            SessionAction::Terminate,
            SessionAction::BrowseFiles,
            SessionAction::CreateFiles,
            SessionAction::WriteFiles,
            SessionAction::DeleteFiles,
            SessionAction::Terminal,
        ]
        .into(),
        approval_policies: [
            ApprovalPolicy::Untrusted,
            ApprovalPolicy::OnRequest,
            ApprovalPolicy::OnFailure,
            ApprovalPolicy::Never,
            ApprovalPolicy::Auto,
            ApprovalPolicy::FullAccess,
        ]
        .into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    }
}
