use mochiba_conversations::ConversationEndAccess;
#[tokio::test]
async fn lifecycle_fence_rejects_competing_coordinators_without_partial_commit() {
    let (_directory, server, _, _) = mochiba_testkit::fixture().await;
    let other = mochiba_state::Gatehouse::new(server.store.clone(), server.authority.clone());
    let root = gatehouse_wire::SessionId::new();
    let switch_fence = server.conversation_lifecycle_fence(root).await.unwrap();
    let end_fence = other.conversation_lifecycle_fence(root).await.unwrap();
    other
        .store
        .apply(vec![
            end_fence,
            mochiba_state::change("test_lifecycle_state", &root.to_string(), None, &"ending")
                .unwrap(),
        ])
        .await
        .unwrap();
    assert!(
        server
            .store
            .apply(vec![
                switch_fence,
                mochiba_state::change(
                    "test_switch_dispatch",
                    &root.to_string(),
                    None,
                    &"must-not-commit"
                )
                .unwrap()
            ])
            .await
            .is_err()
    );
    assert!(
        server
            .store
            .get("test_switch_dispatch", &root.to_string())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        server
            .store
            .get("test_lifecycle_state", &root.to_string())
            .await
            .unwrap()
            .unwrap()
            .value,
        "ending"
    );
}
