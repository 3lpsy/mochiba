use crate::prelude::*;
use crate::{ChangePassword, CreateUser, IssueToken, Login};
use gatehouse_wire::ActorId;
use mochiba_state::{Gatehouse, Principal, ServerError};
async fn user(server: &Gatehouse, admin: &Principal) -> Principal {
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: user.clone(),
                username: "password-user".into(),
                password: Some("old-test-password".into()),
            },
        )
        .await
        .unwrap();
    user
}
#[tokio::test]
async fn own_password_change_invalidates_old_bearer_and_browser_tokens() {
    let (_directory, server, admin, _bootstrap) = crate::tests::fixture().await;
    let user = user(&server, &admin).await;
    let bearer = server
        .issue_token(
            &user,
            IssueToken {
                principal: user.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    let browser = crate::tokens::issue_browser_token(
        &server,
        &user,
        IssueToken {
            principal: user.clone(),
            expires_at: mochiba_state::now() + 60,
        },
    )
    .await
    .unwrap();
    server
        .change_password(
            &user,
            &user.actor_id.to_string(),
            ChangePassword {
                current_password: Some("old-test-password".into()),
                new_password: "new-test-password".into(),
            },
        )
        .await
        .unwrap();
    assert!(server.authenticate(&bearer).await.is_err());
    assert!(server.authenticate(&browser).await.is_err());
    assert!(server.api_tokens(&user, None, 100).await.unwrap().items[0].revoked);
    let fresh = server
        .login(Login {
            username: "password-user".into(),
            password: "new-test-password".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        server.authenticate(&fresh).await.unwrap().actor_id,
        user.actor_id
    );
}
#[tokio::test]
async fn admin_can_reset_other_users_but_own_change_requires_current_password() {
    let (_directory, server, admin, _bootstrap) = crate::tests::fixture().await;
    let user = user(&server, &admin).await;
    let change = || ChangePassword {
        current_password: None,
        new_password: "new-test-password".into(),
    };
    assert!(matches!(
        server
            .change_password(&user, &admin.actor_id.to_string(), change())
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server
            .change_password(
                &user,
                &user.actor_id.to_string(),
                ChangePassword {
                    current_password: Some("wrong-password".into()),
                    ..change()
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server
            .change_password(&admin, &admin.actor_id.to_string(), change())
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .change_password(&admin, &user.actor_id.to_string(), change())
        .await
        .unwrap();
    assert!(
        server
            .login(Login {
                username: "password-user".into(),
                password: "old-test-password".into()
            })
            .await
            .is_err()
    );
}
#[test]
fn legacy_auth_documents_default_to_epoch_zero() {
    let actor = ActorId::new();
    let principal =
        serde_json::json!({"actor_id":actor,"is_admin":false,"profiles":[],"targets":[]});
    let user:super::User=serde_json::from_value(serde_json::json!({"principal":principal,"username":"legacy","password_hash":null,"enabled":true})).unwrap();
    let token: crate::tokens::Token = serde_json::from_value(
        serde_json::json!({"principal":principal,"expires_at":123,"revoked":false}),
    )
    .unwrap();
    assert_eq!(user.auth_epoch, 0);
    assert_eq!(token.auth_epoch, 0);
}

#[tokio::test]
async fn password_verified_before_a_reset_cannot_issue_a_new_epoch_token() {
    let (_directory, server, admin, _bootstrap) = crate::tests::fixture().await;
    let user = user(&server, &admin).await;
    server
        .change_password(
            &admin,
            &user.actor_id.to_string(),
            ChangePassword {
                current_password: None,
                new_password: "new-test-password".into(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        crate::tokens::issue_browser_token_at_epoch(
            &server,
            &user,
            IssueToken {
                principal: user.clone(),
                expires_at: mochiba_state::now() + 60
            },
            0
        )
        .await,
        Err(ServerError::Unauthenticated)
    ));
}
