use std::collections::BTreeSet;

use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery};
use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, ForgeKind, ForgePermission, GitConnectionInput,
    GitCredentialBinding, GitCredentialKind, ProfileId,
};

use super::model::{ensure_draft, is_git_credential, suggest_api_url};

#[test]
fn suggest_api_url_handles_github_forgejo_gitlab_and_bitbucket() {
    assert_eq!(
        suggest_api_url(ForgeKind::Github, "https://github.com/octo/repo.git").as_deref(),
        Some("https://api.github.com/repos/octo/repo")
    );
    assert_eq!(
        suggest_api_url(ForgeKind::Github, "https://git.corp.example/octo/repo.git").as_deref(),
        Some("https://git.corp.example/api/v3/repos/octo/repo")
    );
    assert_eq!(
        suggest_api_url(ForgeKind::Forgejo, "https://code.example.org/team/app.git").as_deref(),
        Some("https://code.example.org/api/v1/repos/team/app")
    );
    assert_eq!(
        suggest_api_url(
            ForgeKind::Gitlab,
            "https://gitlab.com/group/sub/project.git"
        )
        .as_deref(),
        Some("https://gitlab.com/api/v4/projects/group%2Fsub%2Fproject")
    );
    assert_eq!(
        suggest_api_url(
            ForgeKind::Bitbucket,
            "https://bitbucket.org/team/service.git"
        )
        .as_deref(),
        Some("https://api.bitbucket.org/2.0/repositories/team/service")
    );
    assert_eq!(
        suggest_api_url(ForgeKind::Git, "https://git.example.org/repo.git"),
        None
    );
}

#[test]
fn is_git_credential_accepts_git_hosting_and_https_git_tokens() {
    let base = |git, purpose| CredentialRecord {
        source: None,
        revision: 1,
        version: 1,
        metadata: CredentialMetadata {
            id: "cred-1".into(),
            label: "Token".into(),
            owner: CredentialOwner::User(ActorId::new()),
            is_active: true,
            allowed_profiles: vec![ProfileId::new()],
            allowed_harnesses: vec![],
            allowed_environment_names: vec!["GIT_HOSTING_AUTH".into()],
            allowed_deliveries: vec![Delivery {
                purpose,
                recipient: "forge:api.github.com".into(),
            }],
            git,
            ai: None,
        },
    };
    assert!(is_git_credential(&base(
        None,
        CredentialPurpose::GitHosting
    )));
    assert!(is_git_credential(&base(
        Some(GitCredentialBinding {
            repository: "https://github.com/org/repo.git".into(),
            kind: GitCredentialKind::HttpsToken,
        }),
        CredentialPurpose::AssetFetch,
    )));
    assert!(!is_git_credential(&base(
        Some(GitCredentialBinding {
            repository: "ssh://git@github.com/org/repo.git".into(),
            kind: GitCredentialKind::SshKey,
        }),
        CredentialPurpose::AssetFetch,
    )));
    assert!(!is_git_credential(&base(
        None,
        CredentialPurpose::Notification
    )));
}

#[test]
fn ensure_draft_validates_git_and_azure_rules() {
    let mut input = GitConnectionInput {
        id: "conn-1".into(),
        label: "Main".into(),
        kind: ForgeKind::Git,
        repository: "https://git.example.com/team/repo.git".into(),
        api: None,
        actor: ActorId::new(),
        profile: ProfileId::new(),
        permissions: BTreeSet::from([ForgePermission::Push]),
        api_credential_id: None,
        push_credential_id: Some("cred-1".into()),
        push_username: None,
        api_username: None,
        reviewer_id: None,
        enabled: true,
    };
    assert!(ensure_draft(&input).is_ok());

    input.permissions.insert(ForgePermission::Read);
    assert!(ensure_draft(&input).is_err());

    input.kind = ForgeKind::Azure;
    input.api = Some("https://dev.azure.com/org/proj/_apis/git/repositories/repo".into());
    input.api_credential_id = Some("cred-1".into());
    input.permissions = BTreeSet::from([ForgePermission::Review]);
    assert!(ensure_draft(&input).is_err());

    input.reviewer_id =
        Some(uuid::Uuid::parse_str("01960000-0000-7000-8000-000000000099").expect("static uuid"));
    assert!(ensure_draft(&input).is_ok());
}
