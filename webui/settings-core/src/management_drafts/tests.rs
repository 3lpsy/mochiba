use super::{AccountDraft, ConnectionKind, ConnectionReturn, ManagementDrafts, finish_connection};
use crate::navigation::Route;
use gatehouse_webui_api::{ProviderAccount, Versioned};
use gatehouse_wire::{ActorId, CredentialOwner, ProfileId};

#[test]
fn account_connection_setup_returns_to_its_draft_with_saved_ids() {
    let profile = ProfileId::new();
    let account = ProviderAccount {
        is_credential_usable: false,
        id: "account-one".into(),
        label: "Development".into(),
        provider_id: "old-provider".into(),
        owner: CredentialOwner::User(ActorId::new()),
        enabled: true,
        credential_id: "old-key".into(),
        allowed_profiles: vec![profile],
    };
    let mut drafts = ManagementDrafts::default();
    drafts.accounts.insert(
        "new".into(),
        AccountDraft {
            record: Versioned {
                revision: 0,
                value: account.clone(),
            },
            baseline: account,
        },
    );
    drafts.connection_return = Some(ConnectionReturn {
        key: "new".into(),
        kind: ConnectionKind::Provider,
    });
    assert_eq!(
        finish_connection(
            &mut drafts,
            ConnectionKind::Credential,
            Some("unrelated".into())
        ),
        None
    );
    assert!(drafts.connection_return.is_some());
    assert_eq!(
        finish_connection(
            &mut drafts,
            ConnectionKind::Provider,
            Some("saved-provider".into())
        ),
        Some(Route::Record {
            page: "accounts".into(),
            id: "new".into()
        })
    );
    let restored = &drafts.accounts["new"].record.value;
    assert_eq!(restored.provider_id, "saved-provider");
    assert!(
        restored.credential_id.is_empty(),
        "not empty: {:?}",
        restored.credential_id
    );
    assert_eq!(restored.label, "Development");
    assert_eq!(restored.allowed_profiles, vec![profile]);
    drafts.connection_return = Some(ConnectionReturn {
        key: "new".into(),
        kind: ConnectionKind::Credential,
    });
    finish_connection(
        &mut drafts,
        ConnectionKind::Credential,
        Some("saved-key".into()),
    );
    assert_eq!(
        drafts.accounts["new"].record.value.credential_id,
        "saved-key"
    );
    assert!(drafts.connection_return.is_none());
}

#[test]
fn cancelled_connection_setup_preserves_the_account() {
    let mut drafts = ManagementDrafts {
        connection_return: Some(ConnectionReturn {
            key: "existing".into(),
            kind: ConnectionKind::Credential,
        }),
        ..ManagementDrafts::default()
    };
    assert_eq!(
        finish_connection(&mut drafts, ConnectionKind::Credential, None),
        Some(Route::EditRecord {
            page: "accounts".into(),
            id: "existing".into()
        })
    );
    assert!(drafts.connection_return.is_none());
    assert!(drafts.accounts.is_empty());
}
