use gatehouse_wire::{ActorId, CommandId, FollowupRequest};
use mochiba_conversations::ConversationRecords;
use mochiba_followups::{FollowupQueue, FollowupRemoval, FollowupScheduler};
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Principal, ServerError};

#[tokio::test]
async fn queue_survives_replay_until_the_worker_acknowledges() {
    let (_dir, server, actor, start, _) = super::fixture::fixture().await;
    let session = start.request.session_id;
    let request = FollowupRequest {
        id: CommandId::new(),
        text: "Review the release notes".into(),
        due_at: 0,
        repeat_seconds: None,
    };
    let one = server
        .enqueue_followup(&actor, session, request.clone())
        .await
        .unwrap();
    assert_eq!(
        one,
        server
            .enqueue_followup(&actor, session, request.clone())
            .await
            .unwrap()
    );
    let mut changed = request.clone();
    changed.text.push('!');
    assert!(matches!(
        server.enqueue_followup(&actor, session, changed).await,
        Err(ServerError::Conflict)
    ));
    let peer = Principal {
        actor_id: ActorId::new(),
        ..actor.clone()
    };
    assert!(matches!(
        server.enqueue_followup(&peer, session, request).await,
        Err(ServerError::Forbidden)
    ));
    let row = server
        .store
        .list("followups", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let key = row.id.clone();
    server.dispatch_followup(row.clone()).await.unwrap();
    server.dispatch_followup(row).await.unwrap();
    let pending = server.store.get("followups", &key).await.unwrap().unwrap();
    assert_eq!(pending.value["item"]["delivery"]["status"], "dispatched");
    server.dispatch_followup(pending.clone()).await.unwrap();
    let assigned = server
        .store
        .get("command_assignments", &one.command_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let sequence = assigned.value[2].as_u64().unwrap();
    let machine = assigned.value[1].as_str().unwrap();
    server
        .save(
            "assignment_results",
            &format!("{machine}-{sequence:020}"),
            None,
            &true,
        )
        .await
        .unwrap();
    server.dispatch_followup(pending).await.unwrap();
    assert!(server.store.get("followups", &key).await.unwrap().is_none());
    assert_eq!(
        server
            .store
            .list("session_messages", 5)
            .await
            .unwrap()
            .len(),
        1
    );
    let receipt = server
        .store
        .list("followup_receipts", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(!receipt.value.to_string().contains("release notes"));
}

#[tokio::test]
async fn queue_access_follows_the_current_execution_target() {
    use gatehouse_wire::{ExecutionTarget, SessionId};

    let (_dir, server, admin, start, _) = super::fixture::fixture().await;
    let root = start.request.session_id;
    let mut head = server.conversation(&admin, root).await.unwrap();
    let mut moved = server
        .session(&admin, &root.to_string())
        .await
        .unwrap()
        .value;
    moved.id = SessionId::new();
    moved.start.request.session_id = moved.id;
    moved.start.request.execution = ExecutionTarget::Firemage;
    head.active_session_id = moved.id;
    server
        .save("sessions", &moved.id.to_string(), None, &moved)
        .await
        .unwrap();
    server
        .save("conversations", &root.to_string(), None, &head)
        .await
        .unwrap();
    server
        .save("session_conversations", &root.to_string(), None, &root)
        .await
        .unwrap();
    let mut restricted = Principal {
        is_admin: false,
        targets: ["local".into()].into(),
        profiles: [start.request.profile_id].into(),
        ..admin
    };
    assert!(matches!(
        server.followup_thread(&restricted, root).await,
        Err(ServerError::Forbidden)
    ));
    restricted.targets = ["firemage".into()].into();
    assert_eq!(
        server
            .followup_thread(&restricted, root)
            .await
            .unwrap()
            .active_session_id,
        moved.id
    );
    let (row, mut profile): (_, mochiba_state::Profile) = server
        .document("profiles", &start.request.profile_id.to_string())
        .await
        .unwrap();
    profile
        .allowed_actions
        .remove(&gatehouse_wire::SessionAction::SendInput);
    server
        .save("profiles", &row.id, Some(row.revision), &profile)
        .await
        .unwrap();
    assert!(server.followup_thread(&restricted, root).await.is_ok());
}

#[tokio::test]
async fn cancellation_racing_dispatch_preserves_the_delivery_until_dismissal() {
    use mochiba_followups::Removal;
    let (_dir, server, actor, start, _) = super::fixture::fixture().await;
    let session = start.request.session_id;
    let request = FollowupRequest {
        id: CommandId::new(),
        text: "Check the release".into(),
        due_at: 0,
        repeat_seconds: Some(3600),
    };
    let item = server
        .enqueue_followup(&actor, session, request.clone())
        .await
        .unwrap();
    let row = server
        .store
        .list("followups", 1)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let key = row.id.clone();
    server.dispatch_followup(row).await.unwrap();
    let remove = |is_dispatched| Removal {
        expected: Some(item.command_id),
        is_dispatched,
    };
    assert!(matches!(
        server
            .remove_followup(&actor, session, request.id, remove(false))
            .await,
        Err(ServerError::Conflict)
    ));
    assert!(server.store.get("followups", &key).await.unwrap().is_some());
    server
        .remove_followup(&actor, session, request.id, remove(true))
        .await
        .unwrap();
    assert!(server.store.get("followups", &key).await.unwrap().is_none());
    assert!(
        server
            .store
            .get("command_assignments", &item.command_id.to_string())
            .await
            .unwrap()
            .is_some()
    );
    server
        .remove_followup(&actor, session, request.id, remove(true))
        .await
        .unwrap();
}
