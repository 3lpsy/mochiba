use super::linked_user;
use crate::CreateUser;
use crate::prelude::*;
use gatehouse_wire::ActorId;
use mochiba_state::{Principal, ServerError, SignInRefusal};

const ISSUER: &str = "https://identity.example";

#[tokio::test]
async fn a_refused_identity_names_its_reason_and_answers_like_any_other() {
    let (_directory, server, admin, _bootstrap) = crate::tests::fixture().await;
    let refusal = linked_user(&server, ISSUER, "subject-7")
        .await
        .err()
        .unwrap();
    assert!(matches!(
        &refusal,
        SignInRefusal::SubjectNotLinked { issuer, subject }
            if issuer == ISSUER && subject == "subject-7"
    ));
    assert_eq!(refusal.code(), "subject_not_linked");
    let logged = refusal.to_string();
    assert!(logged.contains(ISSUER) && logged.contains("subject-7"));
    assert!(matches!(refusal.response(), ServerError::Unauthenticated));

    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    let id = user.actor_id.to_string();
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "linked-user".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    server
        .link_oidc(&admin, ISSUER, "subject-7", user.actor_id)
        .await
        .unwrap();
    let linked = linked_user(&server, ISSUER, "subject-7").await.unwrap();
    assert_eq!(linked.principal.actor_id, user.actor_id);

    let (document, _): (_, crate::User) = server.document("users", &id).await.unwrap();
    server
        .set_user(&admin, &id, document.revision, user.clone(), false)
        .await
        .unwrap();
    let refusal = linked_user(&server, ISSUER, "subject-7")
        .await
        .err()
        .unwrap();
    assert!(matches!(&refusal, SignInRefusal::UserDisabled(actor) if *actor == user.actor_id));
    assert_eq!(refusal.code(), "user_disabled");
    assert!(matches!(refusal.response(), ServerError::Unauthenticated));

    // Every refusal before the user is read answers the same 401.
    for refusal in [
        SignInRefusal::MissingStateCookie,
        SignInRefusal::UnknownState,
        SignInRefusal::StateCookieMismatch,
        SignInRefusal::ExpiredState,
    ] {
        let response = refusal.response();
        assert!(matches!(response, ServerError::Unauthenticated));
        assert_eq!(response.to_string(), "authentication required");
    }
}
