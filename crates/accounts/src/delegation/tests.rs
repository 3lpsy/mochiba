use crate::prelude::*;
use crate::{ChangePassword, CreateUser, IssueToken};
use gatehouse_wire::ActorId;
use mochiba_state::Principal;
use std::collections::BTreeSet;

#[tokio::test]
async fn issuer_reset_during_cross_user_delegation_revokes_unreturned_child() {
    let (_dir, server, bootstrap, _) = crate::tests::fixture().await;
    let issuer = Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    let target = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    for (principal, username) in [(issuer.clone(), "issuer"), (target.clone(), "target")] {
        server
            .create_user(
                &bootstrap,
                CreateUser {
                    principal,
                    username: username.into(),
                    password: Some("original-test-password".into()),
                },
            )
            .await
            .unwrap();
    }
    let parent = server
        .issue_token(
            &issuer,
            IssueToken {
                principal: issuer.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    let child = server
        .issue_token(
            &issuer,
            IssueToken {
                principal: target.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    server
        .change_password(
            &bootstrap,
            &issuer.actor_id.to_string(),
            ChangePassword {
                current_password: None,
                new_password: "replacement-test-password".into(),
            },
        )
        .await
        .unwrap();
    assert!(server.authenticate(&child).await.is_ok());
    assert!(
        super::ensure_delegation_parent(&server, &parent, &target, &child)
            .await
            .is_err()
    );
    assert!(server.authenticate(&child).await.is_err());
    let (_, child): (_, super::Token) = server
        .document("tokens", &mochiba_state::digest(child.as_bytes()))
        .await
        .unwrap();
    assert!(child.revoked);
}

#[test]
fn a_principal_can_receive_every_named_runtime_grant() {
    use gatehouse_wire::ExecutionTarget;
    let mut principal = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: ExecutionTarget::GRANT_NAMES
            .into_iter()
            .map(str::to_owned)
            .collect(),
    };
    principal.ensure_valid().unwrap();
    assert!(principal.is_target_allowed(&ExecutionTarget::Firemage));
    principal.targets.insert("unknown".into());
    assert!(principal.ensure_valid().is_err());
}
