use mochiba_state::{Principal, ServerError};
use mochiba_terminal::TerminalService;

#[tokio::test]
async fn terminal_listing_rechecks_target_access_even_for_the_session_owner() {
    let (_directory, server, actor, start, _) = super::fixture::fixture().await;
    let id = start.request.session_id.to_string();
    let profile_id = start.request.profile_id.to_string();
    let (row, mut profile): (_, mochiba_state::Profile) =
        server.document("profiles", &profile_id).await.unwrap();
    profile
        .allowed_actions
        .insert(gatehouse_wire::SessionAction::Terminal);
    server
        .save("profiles", &profile_id, Some(row.revision), &profile)
        .await
        .unwrap();
    let (row, mut session): (_, mochiba_state::SessionRecord) =
        server.document("sessions", &id).await.unwrap();
    session
        .start
        .request
        .allowed_actions
        .insert(gatehouse_wire::SessionAction::Terminal);
    server
        .save("sessions", &id, Some(row.revision), &session)
        .await
        .unwrap();
    let mut owner = Principal {
        is_admin: false,
        profiles: [start.request.profile_id].into(),
        targets: ["local".to_owned()].into(),
        ..actor
    };
    assert_eq!(server.list_terminals(&owner, &id).await.unwrap(), vec![]);
    owner.targets.clear();
    assert!(matches!(
        server.list_terminals(&owner, &id).await,
        Err(ServerError::Forbidden)
    ));
}
