use super::scope::{McpBindingMode, SecretDraft, SecretKind};
use gatehouse_webui_api::Principal;
use gatehouse_wire::{ActorId, CredentialPurpose, GitCredentialKind, HarnessKind, ProfileId};
use std::collections::BTreeSet;
#[test]
fn git_form_derives_scope_without_harness_delivery() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let mut draft = SecretDraft::new(None);
    draft.kind = SecretKind::Git;
    draft.label = "Repository token".into();
    draft.repository = "https://EXAMPLE.com:443/team/repo.git".into();
    draft.profiles.insert(ProfileId::new());
    draft.harnesses.clear();
    let metadata = draft.metadata(&principal, None).unwrap();
    assert!(metadata.ai.is_none());
    assert!(
        metadata.allowed_harnesses.is_empty(),
        "not empty: {:?}",
        metadata.allowed_harnesses
    );
    assert_eq!(
        metadata.git.as_ref().unwrap().repository,
        "https://example.com/team/repo.git"
    );
    assert_eq!(
        metadata.allowed_deliveries[0].recipient,
        gatehouse_wire::git_credential_recipient(&draft.repository).unwrap()
    );
    assert_eq!(metadata.allowed_environment_names, ["GIT_AUTH"]);
    let record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata,
        revision: 1,
        version: 1,
    };
    let restored = SecretDraft::new(Some(&record));
    assert_eq!(restored.kind, SecretKind::Git);
    assert_eq!(restored.repository, "https://example.com/team/repo.git");
    draft.git_kind = GitCredentialKind::SshKey;
    assert!(draft.metadata(&principal, None).is_err());
}
#[test]
fn git_payload_never_uses_raw_token_format() {
    let encoded = super::git_fields::encode(
        GitCredentialKind::HttpsToken,
        "oauth2".into(),
        "synthetic-token".into(),
    )
    .unwrap();
    let value: gatehouse_wire::GitCredentialValue = serde_json::from_str(&encoded).unwrap();
    assert!(value.ensure_kind(GitCredentialKind::HttpsToken).is_ok());
    assert!(
        super::git_fields::encode(
            GitCredentialKind::HttpsToken,
            "bad:user".into(),
            "token".into()
        )
        .is_err()
    );
}

#[test]
fn legacy_asset_secret_stays_an_asset() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let mut draft = SecretDraft::new(None);
    draft.label = "Asset token".into();
    draft.kind = SecretKind::Asset;
    draft.recipient = "asset-source".into();
    draft.profiles.insert(ProfileId::new());
    let record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: draft.metadata(&principal, None).unwrap(),
        revision: 1,
        version: 1,
    };
    assert_eq!(SecretDraft::new(Some(&record)).kind, SecretKind::Asset);
}

#[test]
fn mcp_server_secret_supports_stdio_env_and_http_header_modes() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let mut stdio = SecretDraft::new(None);
    stdio.kind = SecretKind::McpServer;
    stdio.label = "Git MCP token".into();
    stdio.mcp_server_id = "git-mcp".into();
    stdio.mcp_binding_mode = McpBindingMode::StdioEnv;
    stdio.environment = "GITHUB_TOKEN".into();
    stdio.profiles.insert(ProfileId::new());
    stdio.harnesses.insert(HarnessKind::Acp);

    let stdio_meta = stdio.metadata(&principal, None).unwrap();
    assert_eq!(
        stdio_meta.allowed_deliveries[0].purpose,
        CredentialPurpose::McpServer
    );
    assert_eq!(stdio_meta.allowed_deliveries[0].recipient, "mcp:git-mcp");
    assert_eq!(stdio_meta.allowed_environment_names, ["GITHUB_TOKEN"]);
    assert!(stdio_meta.allowed_harnesses.contains(&HarnessKind::Acp));

    let stdio_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: stdio_meta,
        revision: 1,
        version: 1,
    };
    let restored_stdio = SecretDraft::new(Some(&stdio_record));
    assert_eq!(restored_stdio.kind, SecretKind::McpServer);
    assert_eq!(restored_stdio.mcp_binding_mode, McpBindingMode::StdioEnv);
    assert_eq!(restored_stdio.mcp_server_id, "git-mcp");
    assert_eq!(restored_stdio.environment, "GITHUB_TOKEN");

    // Reserved env vars and reserved server ID are rejected.
    stdio.environment = "LD_PRELOAD".into();
    assert!(stdio.metadata(&principal, None).is_err());
    stdio.environment = "GITHUB_TOKEN".into();
    stdio.mcp_server_id = "mochiba".into();
    assert!(stdio.metadata(&principal, None).is_err());

    let mut http = SecretDraft::new(None);
    http.kind = SecretKind::McpServer;
    http.label = "Linear API Key".into();
    http.mcp_server_id = "linear-mcp".into();
    http.mcp_binding_mode = McpBindingMode::HttpHeader;
    http.mcp_header_name = "X-Api-Key".into();
    http.profiles.insert(ProfileId::new());

    let http_meta = http.metadata(&principal, None).unwrap();
    assert_eq!(
        http_meta.allowed_deliveries[0].purpose,
        CredentialPurpose::McpServer
    );
    assert_eq!(http_meta.allowed_deliveries[0].recipient, "mcp:linear-mcp");
    assert_eq!(
        http_meta.allowed_environment_names,
        ["MCP_HEADER_X_API_KEY"]
    );

    let http_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: http_meta,
        revision: 1,
        version: 1,
    };
    let restored_http = SecretDraft::new(Some(&http_record));
    assert_eq!(restored_http.kind, SecretKind::McpServer);
    assert_eq!(restored_http.mcp_binding_mode, McpBindingMode::HttpHeader);
    assert_eq!(restored_http.mcp_server_id, "linear-mcp");
    assert_eq!(
        gatehouse_wire::mcp_header_env_name(&restored_http.mcp_header_name),
        "MCP_HEADER_X_API_KEY"
    );

    // Hop-by-hop header is rejected.
    http.mcp_header_name = "Host".into();
    assert!(http.metadata(&principal, None).is_err());
}

#[test]
fn git_hosting_secret_supports_host_and_https_url_recipients_without_harnesses() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let mut draft = SecretDraft::new(None);
    draft.kind = SecretKind::GitHosting;
    draft.label = "GitHub PAT".into();
    draft.recipient = "forge:API.GitHub.com".into();
    draft.harnesses.clear();
    assert!(draft.metadata(&principal, None).is_err());

    draft.profiles.insert(ProfileId::new());
    let host_meta = draft.metadata(&principal, None).unwrap();
    assert_eq!(
        host_meta.allowed_deliveries[0].purpose,
        gatehouse_wire::CredentialPurpose::GitHosting
    );
    assert_eq!(
        host_meta.allowed_deliveries[0].recipient,
        "forge:api.github.com"
    );
    assert!(
        host_meta.allowed_harnesses.is_empty(),
        "expected empty harnesses: {:?}",
        host_meta.allowed_harnesses
    );
    assert_eq!(host_meta.allowed_environment_names, ["GIT_HOSTING_AUTH"]);

    draft.recipient = "https://github.com/org/repo.git".into();
    let repo_meta = draft.metadata(&principal, None).unwrap();
    assert_eq!(
        repo_meta.allowed_deliveries[0].recipient,
        gatehouse_wire::git_credential_recipient("https://github.com/org/repo.git").unwrap()
    );
    let record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: repo_meta,
        revision: 1,
        version: 1,
    };
    let restored = SecretDraft::new(Some(&record));
    assert_eq!(restored.kind, SecretKind::GitHosting);
    assert!(restored.metadata(&principal, Some(&record)).is_ok());
}

#[test]
fn notification_secret_requires_no_profiles_or_harnesses() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let mut draft = SecretDraft::new(None);
    draft.kind = SecretKind::Notification;
    draft.label = "Ops ntfy token".into();
    draft.recipient = "ops-ntfy".into();
    draft.profiles.clear();
    draft.harnesses.clear();
    draft.server_owned = true;
    let meta = draft.metadata(&principal, None).unwrap();
    assert_eq!(meta.owner, gatehouse_wire::CredentialOwner::Server);
    assert!(
        meta.allowed_profiles.is_empty(),
        "expected empty profiles: {:?}",
        meta.allowed_profiles
    );
    assert!(
        meta.allowed_harnesses.is_empty(),
        "expected empty harnesses: {:?}",
        meta.allowed_harnesses
    );
    assert_eq!(
        meta.allowed_deliveries[0].purpose,
        gatehouse_wire::CredentialPurpose::Notification
    );
    assert_eq!(meta.allowed_deliveries[0].recipient, "ops-ntfy");
    assert_eq!(meta.allowed_environment_names, ["NOTIFICATION_AUTH"]);
    let record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: meta,
        revision: 1,
        version: 1,
    };
    assert_eq!(
        SecretDraft::new(Some(&record)).kind,
        SecretKind::Notification
    );
}

#[test]
fn egress_proxy_and_git_ssh_proxy_secrets_produce_valid_slot_deliveries() {
    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let profile_id = ProfileId::new();

    // New secrets default to credentialless EgressProxy.
    let mut egress = SecretDraft::new(None);
    assert_eq!(egress.kind, SecretKind::EgressProxy);
    egress.label = "Anthropic Egress Key".into();
    egress.egress_slot = "Anthropic_API".into();
    egress.profiles.insert(profile_id);
    let egress_meta = egress.metadata(&principal, None).unwrap();
    assert_eq!(
        egress_meta.allowed_deliveries[0].purpose,
        CredentialPurpose::EgressInjection
    );
    assert_eq!(
        egress_meta.allowed_deliveries[0].recipient,
        "egress:anthropic_api"
    );

    let egress_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: egress_meta,
        revision: 1,
        version: 1,
    };
    let restored = SecretDraft::new(Some(&egress_record));
    assert_eq!(restored.kind, SecretKind::EgressProxy);
    assert_eq!(restored.egress_slot, "anthropic_api");

    // Wildcard egress:* is preserved and round-trips cleanly.
    egress.egress_slot = "*".into();
    let wild_meta = egress.metadata(&principal, None).unwrap();
    assert_eq!(wild_meta.allowed_deliveries[0].recipient, "egress:*");

    // Git SSH key with in-session Git SSH Proxy opt-in adds git-ssh:<slot> delivery.
    let mut git_ssh = SecretDraft::new(None);
    git_ssh.kind = SecretKind::Git;
    git_ssh.label = "GitHub Deploy Key".into();
    git_ssh.git_kind = GitCredentialKind::SshKey;
    git_ssh.repository = "ssh://git@github.com/org/repo.git".into();
    git_ssh.git_ssh_proxy_enabled = true;
    git_ssh.git_ssh_slot = "github_ssh".into();
    git_ssh.profiles.insert(profile_id);
    git_ssh.harnesses.clear();
    let ssh_meta = git_ssh.metadata(&principal, None).unwrap();
    assert!(ssh_meta.allowed_deliveries.iter().any(|d| {
        d.purpose == CredentialPurpose::GitSshProxy && d.recipient == "git-ssh:github_ssh"
    }));
    let ssh_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: ssh_meta,
        revision: 1,
        version: 1,
    };
    let restored_ssh = SecretDraft::new(Some(&ssh_record));
    assert!(restored_ssh.git_ssh_proxy_enabled);
    assert_eq!(restored_ssh.git_ssh_slot, "github_ssh");

    // Forge host recipient `forge:<host>` is preserved in SecretDraft and produces a valid slot in ProfileSecrets.
    git_ssh.git_ssh_slot = "forge:GitHub.com".into();
    let forge_meta = git_ssh.metadata(&principal, None).unwrap();
    assert!(forge_meta.allowed_deliveries.iter().any(|d| {
        d.purpose == CredentialPurpose::GitSshProxy && d.recipient == "forge:github.com"
    }));
    let forge_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: forge_meta,
        revision: 1,
        version: 1,
    };
    let restored_forge = SecretDraft::new(Some(&forge_record));
    assert_eq!(restored_forge.git_ssh_slot, "forge:github.com");
}

#[test]
#[allow(clippy::too_many_lines)]
fn profile_secret_bindings_default_and_transition_cleanly() {
    use gatehouse_wire::CredentialDeliveryMode;

    let principal = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        targets: BTreeSet::default(),
        profiles: BTreeSet::default(),
    };
    let profile_id = ProfileId::new();
    let mut egress = SecretDraft::new(None);
    egress.label = "Anthropic Egress Key".into();
    egress.egress_slot = "Anthropic_API".into();
    egress.profiles.insert(profile_id);
    let egress_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: egress.metadata(&principal, None).unwrap(),
        revision: 1,
        version: 1,
    };

    let mut git_ssh = SecretDraft::new(None);
    git_ssh.kind = SecretKind::Git;
    git_ssh.label = "GitHub Deploy Key".into();
    git_ssh.git_kind = GitCredentialKind::SshKey;
    git_ssh.repository = "ssh://git@github.com/org/repo.git".into();
    git_ssh.git_ssh_proxy_enabled = true;
    git_ssh.git_ssh_slot = "github_ssh".into();
    git_ssh.profiles.insert(profile_id);
    git_ssh.harnesses.clear();
    let ssh_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: git_ssh.metadata(&principal, None).unwrap(),
        revision: 1,
        version: 1,
    };
    git_ssh.git_ssh_slot = "forge:GitHub.com".into();
    let forge_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: git_ssh.metadata(&principal, None).unwrap(),
        revision: 1,
        version: 1,
    };

    // Profile secret default binding chooses Credentialless EgressInjected for egress secrets and SshProxy for SSH keys.
    let profile = gatehouse_webui_api::Profile {
        id: profile_id,
        name: "Zero-secret".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/repo".into()],
        execution: gatehouse_wire::ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 4,
        allowed_actions: BTreeSet::new(),
        approval_policies: BTreeSet::new(),
        skill_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        tunnel_ids: BTreeSet::new(),
        assets: Vec::new(),
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };
    assert!(super::profile_binding::is_available(
        &egress_record,
        &profile
    ));
    assert!(super::profile_binding::is_available(&ssh_record, &profile));
    let default_egress =
        super::profile_binding::default_binding_for_record(&egress_record, &profile);
    assert!(matches!(
        default_egress.delivery,
        CredentialDeliveryMode::EgressInjected { .. }
    ));
    assert_eq!(
        default_egress.credential_slot.as_deref(),
        Some("anthropic_api")
    );
    let default_ssh = super::profile_binding::default_binding_for_record(&ssh_record, &profile);
    assert_eq!(default_ssh.delivery, CredentialDeliveryMode::SshProxy);
    assert_eq!(default_ssh.credential_slot.as_deref(), Some("github_ssh"));

    let default_forge = super::profile_binding::default_binding_for_record(&forge_record, &profile);
    assert_eq!(default_forge.delivery, CredentialDeliveryMode::SshProxy);
    assert_eq!(default_forge.credential_slot.as_deref(), Some("github_com"));

    // Delivery mode transition populates environment_name when switching to direct_env and restores slot when switching back.
    let mut env_draft = SecretDraft::new(None);
    env_draft.kind = SecretKind::Environment;
    env_draft.label = "Legacy Env Token".into();
    env_draft.environment = "LEGACY_TOKEN".into();
    env_draft.profiles.insert(profile_id);
    let mut env_meta = env_draft.metadata(&principal, None).unwrap();
    env_meta
        .allowed_deliveries
        .push(gatehouse_webui_api::Delivery {
            purpose: CredentialPurpose::EgressInjection,
            recipient: "egress:legacy_slot".into(),
        });
    let hybrid_record = gatehouse_webui_api::CredentialRecord {
        source: None,
        metadata: env_meta,
        revision: 1,
        version: 1,
    };
    let mut binding = super::profile_binding::default_binding_for_record(&hybrid_record, &profile);
    binding.environment_name.clear();
    super::profile_binding::transition_binding_mode(&mut binding, &hybrid_record, "direct_env");
    assert_eq!(binding.delivery, CredentialDeliveryMode::DirectEnv);
    assert_eq!(binding.environment_name, "LEGACY_TOKEN");
    assert!(binding.credential_slot.is_none());
    super::profile_binding::transition_binding_mode(
        &mut binding,
        &hybrid_record,
        "egress_injected",
    );
    assert!(matches!(
        binding.delivery,
        CredentialDeliveryMode::EgressInjected { .. }
    ));
    assert_eq!(binding.credential_slot.as_deref(), Some("legacy_slot"));
}
