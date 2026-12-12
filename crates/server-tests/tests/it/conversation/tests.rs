use super::{fixture::fixture, runtime::MockRuntime};
use gatehouse_conversation::*;
use gatehouse_wire::*;
use mochiba_conversations::{
    ConversationCheckpointsFork, ConversationCheckpointsRestore, ConversationCheckpointsRevert,
    ConversationCommands, ConversationCoordinator, ConversationHistory, ConversationIdle,
    ConversationLifecycle, ConversationPreview, ConversationRecords, ConversationRecovery,
};
use mochiba_delegations::{DelegationJobs, DelegationOutput, DelegationRecords};
use mochiba_gateway::MachineStream;
use mochiba_goals::{GoalDispatch, GoalRecords};
use mochiba_providers::ProviderService;
use mochiba_session_commands::SessionCommands;
use mochiba_session_events::SessionIngest;
use mochiba_sessions::{
    SessionAdmission, SessionCommandDelivery, SessionMessages, SessionPolicy, SessionProviderLaunch,
};
use mochiba_state::{Gatehouse, Principal, ServerError};

fn request(harness: HarnessKind) -> SwitchRequest {
    SwitchRequest {
        target: AgentTarget {
            harness,
            acp_agent_id: None,
            account_id: Some("gateway-account".into()),
            model: Some("test-model".into()),
        },
        transfer: TransferOptions {
            mode: TransferMode::Recent,
            max_input_tokens: 16384,
            reserve_tokens: 4096,
            handoff_note: String::new(),
        },
    }
}
async fn settled(server: &Gatehouse, actor: &Principal, root: SessionId) -> Conversation {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let conversation = server.conversation(actor, root).await.unwrap();
            if conversation.transition.is_none() {
                return conversation;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
async fn send(server: &Gatehouse, actor: &Principal, session: SessionId, text: &str) {
    let command = CommandEnvelope {
        actor_id: actor.actor_id,
        session_id: session,
        command_id: CommandId::new(),
        command: HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: text.into(),
        },
    };
    server.command(actor, command.clone()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if server
                .command_delivery(actor, session, command.command_id)
                .await
                .unwrap()
                == CommandDelivery::Accepted
                && server.ensure_turns_settled(actor, session).await.is_ok()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
async fn switch(
    server: &Gatehouse,
    actor: &Principal,
    root: SessionId,
    harness: HarnessKind,
) -> Conversation {
    let request = request(harness);
    let preview = server.preview_switch(actor, root, &request).await.unwrap();
    server
        .begin_switch(
            actor,
            root,
            ConfirmSwitch {
                request,
                preview_id: preview.preview_id,
            },
        )
        .await
        .unwrap();
    settled(server, actor, root).await
}
#[tokio::test]
async fn three_harnesses_keep_native_children_and_acknowledge_only_real_prompts() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    server
        .await_session_ready(start.request.session_id)
        .await
        .unwrap();
    let root = start.request.session_id;
    send(&server, &actor, root, "First task").await;
    let codex = switch(&server, &actor, root, HarnessKind::Codex).await;
    assert!(codex.last_switch_error.is_none());
    assert_ne!(codex.active_session_id, root);
    assert_eq!(codex.children.last().unwrap().acknowledged_cursor, 0);
    assert!(matches!(
        server
            .command(
                &actor,
                CommandEnvelope {
                    actor_id: actor.actor_id,
                    session_id: root,
                    command_id: CommandId::new(),
                    command: HarnessCommand::Interrupt
                }
            )
            .await,
        Err(ServerError::Conflict)
    ));
    send(&server, &actor, codex.active_session_id, "Second task").await;
    let after = server.conversation(&actor, root).await.unwrap();
    assert!(after.children.last().unwrap().acknowledged_cursor > 0);
    let messages = server
        .session_messages(&actor, codex.active_session_id, None)
        .await
        .unwrap();
    assert_eq!(messages.items[0].text, "Second task");
    let open = switch(&server, &actor, root, HarnessKind::OpenCode).await;
    assert!(open.last_switch_error.is_none());
    send(&server, &actor, open.active_session_id, "Third task").await;
    let back = switch(&server, &actor, root, HarnessKind::Claude).await;
    assert_eq!(back.active_session_id, root);
    assert_eq!(back.children.len(), 3);
    let pending = server
        .store
        .get("conversation_transfers", &root.to_string())
        .await
        .unwrap()
        .unwrap();
    let pending: mochiba_conversations::PendingTransfer =
        serde_json::from_value(pending.value).unwrap();
    assert!(!pending.plan.context.contains("First task"));
    assert!(pending.plan.context.contains("Second task"));
    assert!(pending.plan.context.contains("Third task"));
    let history = server.canonical_history(&back).await.unwrap();
    assert!(
        history
            .iter()
            .all(|row| !row.text.contains("Historical conversation context"))
    );
    assert_eq!(
        runtime
            .suspended
            .lock()
            .await
            .values()
            .filter(|paused| !**paused)
            .count(),
        1
    );
    assert!(
        runtime
            .files
            .lock()
            .await
            .values()
            .any(|bytes| String::from_utf8_lossy(bytes).contains("First task"))
    );
    runtime.close().await;
}
#[tokio::test]
async fn failed_destination_restores_source_and_stale_confirmation_is_rejected() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, Some(HarnessKind::Codex));
    server
        .await_session_ready(start.request.session_id)
        .await
        .unwrap();
    let root = start.request.session_id;
    let request = request(HarnessKind::Codex);
    let preview = server.preview_switch(&actor, root, &request).await.unwrap();
    send(&server, &actor, root, "New message invalidates preview").await;
    assert!(matches!(
        server
            .begin_switch(
                &actor,
                root,
                ConfirmSwitch {
                    request,
                    preview_id: preview.preview_id
                }
            )
            .await,
        Err(ServerError::Conflict)
    ));
    let failed = switch(&server, &actor, root, HarnessKind::Codex).await;
    assert_eq!(failed.active_session_id, root);
    assert!(failed.last_switch_error.is_some());
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    let original_archive = runtime.files.lock().await.clone();
    let retry = switch(&server, &actor, root, HarnessKind::Codex).await;
    assert_eq!(retry.active_session_id, root);
    assert!(retry.last_switch_error.is_some());
    assert_eq!(*runtime.files.lock().await, original_archive);
    let starts = server.store.list("assignments", 100).await.unwrap().into_iter()
        .filter_map(|row| serde_json::from_value::<orch_control::ServerMessage>(row.value).ok())
        .filter(|message| matches!(message, orch_control::ServerMessage::Start { envelope, .. } if envelope.request.harness == HarnessKind::Codex))
        .count();
    assert_eq!(
        starts, 2,
        "archive conflict retry must reach destination startup"
    );
    runtime.close().await;
}

#[tokio::test]
async fn live_model_changes_update_retained_identity_and_switches_recheck_access() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    super::runtime::event(
        &server,
        connection,
        root,
        HarnessEvent::ModelChanged {
            model: "test-model-2".into(),
        },
    )
    .await;
    let preview = server
        .preview_switch(&actor, root, &request(HarnessKind::Codex))
        .await
        .unwrap();
    let conversation = server.conversation(&actor, root).await.unwrap();
    assert_eq!(
        conversation.children[0].target.model.as_deref(),
        Some("test-model-2")
    );
    let foreign = Principal {
        actor_id: ActorId::new(),
        ..actor.clone()
    };
    assert!(matches!(
        server.conversation(&foreign, root).await,
        Err(ServerError::Forbidden)
    ));
    let mut missing_account = request(HarnessKind::Codex);
    missing_account.target.account_id = None;
    assert!(matches!(
        server.preview_switch(&actor, root, &missing_account).await,
        Err(ServerError::Forbidden)
    ));
    let (doc, mut profile): (_, mochiba_state::Profile) = server
        .document("profiles", &start.request.profile_id.to_string())
        .await
        .unwrap();
    profile.harnesses = [HarnessKind::Claude].into();
    server
        .put_profile(&actor, Some(doc.revision), profile)
        .await
        .unwrap();
    assert!(matches!(
        server
            .begin_switch(
                &actor,
                root,
                ConfirmSwitch {
                    request: request(HarnessKind::Codex),
                    preview_id: preview.preview_id
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    runtime.close().await;
}

#[tokio::test]
async fn acknowledged_model_change_blocks_switch_until_confirmation_or_rejection() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    runtime.close().await;
    let select = || CommandEnvelope {
        actor_id: actor.actor_id,
        session_id: root,
        command_id: CommandId::new(),
        command: HarnessCommand::SelectModel {
            model: "test-model-2".into(),
        },
    };
    server.command(&actor, select()).await.unwrap();
    acknowledge_last(&server, connection, true).await;
    assert!(matches!(
        server
            .preview_switch(&actor, root, &request(HarnessKind::Codex))
            .await,
        Err(ServerError::Conflict)
    ));
    super::runtime::event(
        &server,
        connection,
        root,
        HarnessEvent::ModelChanged {
            model: "test-model".into(),
        },
    )
    .await;
    assert!(matches!(
        server
            .preview_switch(&actor, root, &request(HarnessKind::Codex))
            .await,
        Err(ServerError::Conflict)
    ));
    super::runtime::event(
        &server,
        connection,
        root,
        HarnessEvent::ModelChanged {
            model: "test-model-2".into(),
        },
    )
    .await;
    server
        .preview_switch(&actor, root, &request(HarnessKind::Codex))
        .await
        .unwrap();
    server.command(&actor, select()).await.unwrap();
    acknowledge_last(&server, connection, false).await;
    server
        .preview_switch(&actor, root, &request(HarnessKind::Codex))
        .await
        .unwrap();
    for code in ["model_rejected", "controls_rejected"] {
        server.command(&actor, select()).await.unwrap();
        acknowledge_last(&server, connection, true).await;
        super::runtime::event(
            &server,
            connection,
            root,
            HarnessEvent::Error {
                code: code.into(),
                message: "Rejected test setting".into(),
                is_retryable: false,
            },
        )
        .await;
        server
            .preview_switch(&actor, root, &request(HarnessKind::Codex))
            .await
            .unwrap();
    }
    super::runtime::event(
        &server,
        connection,
        root,
        HarnessEvent::ApprovalPolicyChanged {
            policy: ApprovalPolicy::OnRequest,
        },
    )
    .await;
    let conversation = server.conversation(&actor, root).await.unwrap();
    let (target, _) = server
        .switch_start(&actor, &conversation, &request(HarnessKind::Codex))
        .await
        .unwrap();
    assert_eq!(
        target.request.options.approval_policy,
        ApprovalPolicy::OnRequest
    );
}

async fn acknowledge_last(server: &Gatehouse, connection: RequestId, is_success: bool) {
    let (_, machine): (_, mochiba_state::Machine) =
        server.document("machines", "switch-machine").await.unwrap();
    server
        .assignment_result(
            "switch-machine",
            connection,
            machine.next_assignment,
            is_success,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn preparing_child_without_runtime_assignment_does_not_block_source_recovery() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    server
        .preview_switch(&actor, root, &request(HarnessKind::Codex))
        .await
        .unwrap();
    let (doc, mut conversation): (_, Conversation) = server
        .document("conversations", &root.to_string())
        .await
        .unwrap();
    let destination = SessionId::new();
    conversation.transition = Some(SwitchTransition {
        coordinator_id: server.instance_id,
        id: RequestId::new(),
        source: root,
        destination,
        phase: "starting_target".into(),
        failure: None,
    });
    server
        .save(
            "conversations",
            &root.to_string(),
            Some(doc.revision),
            &conversation,
        )
        .await
        .unwrap();
    let mut child = server
        .session(&actor, &root.to_string())
        .await
        .unwrap()
        .value;
    child.id = destination;
    child.start.request.session_id = destination;
    child.start.idempotency_key = CommandId::new();
    child.status = "preparing".into();
    child.last_sequence = 0;
    server
        .save("sessions", &destination.to_string(), None, &child)
        .await
        .unwrap();
    let sequence = server
        .dispatch_lifecycle("switch-machine", actor.actor_id, root, true)
        .await
        .unwrap();
    server
        .await_assignment("switch-machine", sequence)
        .await
        .unwrap();
    server.rollback_switch(&actor, &conversation).await;
    assert!(
        server
            .conversation(&actor, root)
            .await
            .unwrap()
            .transition
            .is_none()
    );
    assert_eq!(
        server
            .session(&actor, &destination.to_string())
            .await
            .unwrap()
            .value
            .status,
        "failed"
    );
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    assert!(!runtime.suspended.lock().await.contains_key(&destination));
    runtime.close().await;
}

#[tokio::test]
async fn managing_shared_credential_without_use_grant_cannot_preview_switch() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    let access = gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: true,
    };
    let credential = server
        .vault()
        .unwrap()
        .get(access, "gateway-key")
        .await
        .unwrap();
    let mut metadata = credential.metadata;
    metadata.id = "shared-switch-key".into();
    metadata.owner = CredentialOwner::Server;
    server
        .vault()
        .unwrap()
        .put(
            access,
            metadata,
            orch_runtime::SecretString::new("shared-mock-key"),
            None,
        )
        .await
        .unwrap();
    server
        .put_provider_account(
            &actor,
            None,
            mochiba_providers::ProviderAccount {
                id: "shared-switch-account".into(),
                label: "Shared account".into(),
                provider_id: "gateway".into(),
                owner: CredentialOwner::Server,
                enabled: true,
                credential_id: "shared-switch-key".into(),
                allowed_profiles: vec![start.request.profile_id],
            },
        )
        .await
        .unwrap();
    assert!(
        server
            .vault()
            .unwrap()
            .get(access, "shared-switch-key")
            .await
            .is_ok()
    );
    let mut request = request(HarnessKind::Codex);
    request.target.account_id = Some("shared-switch-account".into());
    assert!(matches!(
        server.preview_switch(&actor, root, &request).await,
        Err(ServerError::Forbidden)
    ));
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    runtime.close().await;
}

#[tokio::test]
async fn retained_child_cannot_resume_with_revoked_original_profile_secret_grant() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    add_shared_profile_secret(&server, &actor, start.request.profile_id).await;
    let codex = switch(&server, &actor, root, HarnessKind::Codex).await;
    assert!(codex.last_switch_error.is_none());
    let child = codex.active_session_id;
    assert_eq!(
        server
            .session(&actor, &child.to_string())
            .await
            .unwrap()
            .value
            .profile_credential_requests
            .len(),
        1
    );
    let returned = switch(&server, &actor, root, HarnessKind::Claude).await;
    assert_eq!(returned.active_session_id, root);
    // Removing the current binding must not erase the retained process's secret snapshot.
    let (document, mut profile): (_, mochiba_state::Profile) = server
        .document("profiles", &start.request.profile_id.to_string())
        .await
        .unwrap();
    profile.secret_bindings.clear();
    server
        .put_profile(&actor, Some(document.revision), profile)
        .await
        .unwrap();
    set_shared_use_grant(&server, &actor, false).await;
    assert!(matches!(
        server
            .preview_switch(&actor, root, &request(HarnessKind::Codex))
            .await,
        Err(ServerError::Forbidden)
    ));
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    assert_eq!(runtime.suspended.lock().await.get(&child), Some(&true));
    runtime.close().await;
}

async fn add_shared_profile_secret(server: &Gatehouse, actor: &Principal, profile_id: ProfileId) {
    server
        .vault()
        .unwrap()
        .put(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: true,
            },
            gatehouse_vault::CredentialMetadata {
                git: None,
                ai: None,
                id: "shared-build-token".into(),
                label: "Shared build token".into(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile_id],
                allowed_harnesses: vec![HarnessKind::Codex],
                allowed_environment_names: vec!["BUILD_TOKEN".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "harness".into(),
                }],
            },
            orch_runtime::SecretString::new("mock-build-token"),
            None,
        )
        .await
        .unwrap();
    set_shared_use_grant(server, actor, true).await;
    let (document, mut profile): (_, mochiba_state::Profile) = server
        .document("profiles", &profile_id.to_string())
        .await
        .unwrap();
    profile.secret_bindings.push(ProfileSecretBinding {
        credential_id: "shared-build-token".into(),
        environment_name: "BUILD_TOKEN".into(),
        harnesses: [HarnessKind::Codex].into(),
        delivery: gatehouse_wire::CredentialDeliveryMode::default(),
        credential_slot: None,
    });
    server
        .put_profile(actor, Some(document.revision), profile)
        .await
        .unwrap();
}

async fn set_shared_use_grant(server: &Gatehouse, actor: &Principal, is_active: bool) {
    let access = gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: true,
    };
    let vault = server.vault().unwrap();
    let record = vault.get(access, "shared-build-token").await.unwrap();
    vault
        .grant(
            access,
            "shared-build-token",
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(actor.actor_id),
                is_active,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn archive_failure_preserves_source_and_reports_history_publication_stage() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    let preview = server
        .preview_switch(&actor, root, &request(HarnessKind::Codex))
        .await
        .unwrap();
    runtime.files.lock().await.insert(
        preview.transfer.archive_path,
        b"unrelated existing file".to_vec(),
    );
    let failed = switch(&server, &actor, root, HarnessKind::Codex).await;
    assert_eq!(failed.active_session_id, root);
    assert!(
        failed
            .last_switch_error
            .unwrap()
            .starts_with("Conversation history could not be saved")
    );
    assert_eq!(runtime.suspended.lock().await.len(), 1);
    assert_eq!(runtime.suspended.lock().await.get(&root), Some(&false));
    runtime.close().await;
}

#[tokio::test]
async fn restored_turn_replays_only_its_prefix_into_a_fresh_worker() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let source = start.request.session_id;
    server.await_session_ready(source).await.unwrap();
    send(&server, &actor, source, "Remember the first result").await;
    let page = server
        .store
        .list_prefix("turn_checkpoints", &format!("{source}-"), None, 1)
        .await
        .unwrap();
    let checkpoint: TurnCheckpoint =
        serde_json::from_value(page.documents[0].value.clone()).unwrap();
    send(&server, &actor, source, "This belongs to a later turn").await;
    runtime.close().await;
    let (machine, connection) = replacement_worker(&server).await;
    let mut next = start;
    next.request.session_id = SessionId::new();
    next.idempotency_key = CommandId::new();
    let destination = next.request.session_id;
    server
        .start_with_provider(&actor, &machine.id, next, "gateway-account")
        .await
        .unwrap();
    server
        .assignment_result(&machine.id, connection, 1, true, None)
        .await
        .unwrap();
    server
        .ingest(
            &machine.id,
            connection,
            1,
            EventEnvelope {
                session_id: destination,
                sequence: 1,
                emitted_at_unix_ms: 1,
                event: HarnessEvent::Status {
                    status: SessionStatus::Ready,
                },
            },
        )
        .await
        .unwrap();
    let request = RestoreCheckpoint {
        destination,
        scope: RestoreScope::Conversation,
    };
    let mut stranger = actor.clone();
    stranger.actor_id = ActorId::new();
    assert!(matches!(
        server
            .restore_checkpoint(&stranger, source, checkpoint.sequence, request.clone())
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .restore_checkpoint(&actor, source, checkpoint.sequence, request.clone())
        .await
        .unwrap();
    server
        .restore_checkpoint(&actor, source, checkpoint.sequence, request)
        .await
        .unwrap();
    server
        .command(
            &actor,
            CommandEnvelope {
                session_id: destination,
                actor_id: actor.actor_id,
                command_id: CommandId::new(),
                command: HarnessCommand::SendMessage {
                    turn_id: TurnId::new(),
                    text: "Continue here.".into(),
                },
            },
        )
        .await
        .unwrap();
    let (_, assignment): (_, orch_control::ServerMessage) = server
        .document("assignments", &format!("{}-{:020}", machine.id, 2))
        .await
        .unwrap();
    let orch_control::ServerMessage::Command {
        envelope:
            CommandEnvelope {
                command: HarnessCommand::SendMessage { text, .. },
                ..
            },
        ..
    } = assignment
    else {
        panic!("expected a restored turn")
    };
    assert!(
        text.contains("Remember the first result")
            && text.contains("Mock answer")
            && text.ends_with("Continue here.")
    );
    assert!(!text.contains("This belongs to a later turn"));
}

async fn replacement_worker(server: &Gatehouse) -> (mochiba_state::Machine, RequestId) {
    let (_, mut machine): (_, mochiba_state::Machine) =
        server.document("machines", "switch-machine").await.unwrap();
    machine.id = "replacement-worker".into();
    machine.next_assignment = 0;
    machine.acknowledged_assignment = 0;
    machine.received_events = 0;
    let connection = RequestId::new();
    machine.connection_id = Some(connection);
    server
        .save("machines", &machine.id, None, &machine)
        .await
        .unwrap();
    (machine, connection)
}

#[tokio::test]
async fn checkpoint_fork_admits_a_new_worker_without_suspending_the_original() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    send(&server, &actor, root, "Keep this context").await;
    let (_, checkpoint): (_, TurnCheckpoint) = {
        let page = server
            .store
            .list_prefix("turn_checkpoints", &format!("{root}-"), None, 1)
            .await
            .unwrap();
        server
            .document("turn_checkpoints", &page.documents[0].id)
            .await
            .unwrap()
    };
    let fork = ForkCheckpoint {
        is_review: false,
        destination: SessionId::new(),
        launch_id: CommandId::new(),
        machine_id: "switch-machine".into(),
        target: None,
        scope: RestoreScope::Conversation,
        workspace_path: Some("/workspace/other".into()),
        workspace_id: None,
    };
    server
        .fork_checkpoint(&actor, root, checkpoint.sequence, &fork)
        .await
        .unwrap();
    server
        .fork_checkpoint(&actor, root, checkpoint.sequence, &fork)
        .await
        .unwrap();
    let current = runtime.suspended.lock().await;
    assert_eq!(current.get(&root), Some(&false));
    assert_eq!(current.get(&fork.destination), Some(&false));
    drop(current);
    let changed = ForkCheckpoint {
        workspace_path: Some("/workspace/again".into()),
        ..fork
    };
    assert!(matches!(
        server
            .fork_checkpoint(&actor, root, checkpoint.sequence, &changed)
            .await,
        Err(ServerError::Conflict)
    ));
    runtime.close().await;
}

#[tokio::test]
async fn durable_goal_pauses_without_dispatch_and_stops_at_its_turn_limit() {
    use gatehouse_goal::{GoalAction, GoalControl, GoalStatus, StartGoal};
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let session = start.request.session_id;
    server.await_session_ready(session).await.unwrap();
    let spec = StartGoal {
        id: RequestId::new(),
        objective: "Review the design".into(),
        condition: "All recommendations are documented".into(),
        max_turns: 2,
        max_minutes: 3,
    };
    server
        .start_goal(&actor, session, spec.clone())
        .await
        .unwrap();
    server.advance_goal(session).await.unwrap();
    server
        .control_goal(
            &actor,
            session,
            GoalControl {
                id: spec.id,
                action: GoalAction::Pause,
            },
        )
        .await
        .unwrap();
    server.advance_goal(session).await.unwrap();
    assert_eq!(
        server
            .session_messages(&actor, session, None)
            .await
            .unwrap()
            .items
            .len(),
        0
    );
    server
        .control_goal(
            &actor,
            session,
            GoalControl {
                id: spec.id,
                action: GoalAction::Resume,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            server.advance_goal(session).await.unwrap();
            let current = server.thread_goal(&actor, session).await.unwrap().unwrap();
            if current.status == GoalStatus::TurnLimit {
                assert_eq!(current.turns, 2);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        server
            .session_messages(&actor, session, None)
            .await
            .unwrap()
            .items
            .len(),
        2
    );
    assert!(
        server
            .store
            .get("goal_jobs", &session.to_string())
            .await
            .unwrap()
            .is_none()
    );
    runtime.close().await;
}

#[tokio::test]
async fn delegated_task_is_owned_idempotent_and_uses_reviewer_approvals() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let source = start.request.session_id;
    server.await_session_ready(source).await.unwrap();
    send(&server, &actor, source, "Design context").await;
    let row = server
        .store
        .list_prefix("turn_checkpoints", &format!("{source}-"), None, 1)
        .await
        .unwrap()
        .documents
        .remove(0);
    let checkpoint: TurnCheckpoint = serde_json::from_value(row.value).unwrap();
    let task = DelegateTask {
        id: RequestId::new(),
        sequence: checkpoint.sequence,
        prompt: "Review the proposed data model".into(),
        scope: RestoreScope::Conversation,
        is_review: true,
        targets: vec![ChildTarget {
            agent: None,
            machine_id: Some("switch-machine".into()),
            worker_template_id: None,
            workspace_path: Some("/workspace/review".into()),
            workspace_id: None,
        }],
    };
    let mut stranger = actor.clone();
    stranger.actor_id = ActorId::new();
    assert!(matches!(
        server.delegate_task(&stranger, source, task.clone()).await,
        Err(ServerError::Forbidden)
    ));
    let run = server
        .delegate_task(&actor, source, task.clone())
        .await
        .unwrap();
    let child = run.children[0].session_id;
    assert_eq!(
        server
            .delegate_task(&actor, source, task)
            .await
            .unwrap()
            .children[0]
            .session_id,
        child
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if server
                .store
                .get("delegation_jobs", &child.to_string())
                .await
                .unwrap()
                .is_some()
            {
                server.advance_delegated_child(child).await.unwrap();
            }
            let rows = server.delegated_runs(&actor, source, None).await.unwrap();
            if rows.items[0].children[0].status == ChildStatus::Completed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let spawned = server
        .session(&actor, &child.to_string())
        .await
        .unwrap()
        .value;
    assert_eq!(
        spawned.start.request.options.approval_policy,
        ApprovalPolicy::Untrusted
    );
    assert_eq!(
        server
            .session_messages(&actor, child, None)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    runtime.close().await;
}

#[tokio::test]
async fn two_models_receive_the_same_task_and_return_separate_answers() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let source = start.request.session_id;
    server.await_session_ready(source).await.unwrap();
    send(&server, &actor, source, "Source context").await;
    let row = server
        .store
        .list_prefix("turn_checkpoints", &format!("{source}-"), None, 1)
        .await
        .unwrap()
        .documents
        .remove(0);
    let checkpoint: TurnCheckpoint = serde_json::from_value(row.value).unwrap();
    let targets = [HarnessKind::Claude, HarnessKind::Codex]
        .into_iter()
        .map(|h| ChildTarget {
            agent: Some(AgentTarget {
                harness: h,
                acp_agent_id: None,
                account_id: Some("gateway-account".into()),
                model: Some("test-model".into()),
            }),
            machine_id: Some("switch-machine".into()),
            worker_template_id: None,
            workspace_path: Some(format!("/workspace/{h}-compare")),
            workspace_id: None,
        })
        .collect();
    let run = server
        .delegate_task(
            &actor,
            source,
            DelegateTask {
                id: RequestId::new(),
                sequence: checkpoint.sequence,
                prompt: "Compare the alternatives".into(),
                scope: RestoreScope::Conversation,
                is_review: true,
                targets,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            for entry in &run.children {
                if server
                    .store
                    .get("delegation_jobs", &entry.session_id.to_string())
                    .await
                    .unwrap()
                    .is_some()
                {
                    server
                        .advance_delegated_child(entry.session_id)
                        .await
                        .unwrap();
                }
            }
            let rows = server.delegated_runs(&actor, source, None).await.unwrap();
            if rows.items[0]
                .children
                .iter()
                .all(|child| child.status == ChildStatus::Completed)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_ne!(run.children[0].session_id, run.children[1].session_id);
    for entry in &run.children {
        let output = server
            .child_output(&actor, source, run.id, entry.session_id, 0)
            .await
            .unwrap();
        assert_eq!(output.text, "Mock answer");
        assert!(output.next.is_none());
        assert_eq!(
            server
                .session_messages(&actor, entry.session_id, None)
                .await
                .unwrap()
                .items[0]
                .text,
            "Compare the alternatives"
        );
    }
    runtime.close().await;
}

#[tokio::test]
async fn reverting_a_thread_preserves_its_root_and_excludes_superseded_history() {
    let (_directory, server, actor, start, connection) = fixture().await;
    let runtime = MockRuntime::launch(server.clone(), connection, None);
    let root = start.request.session_id;
    server.await_session_ready(root).await.unwrap();
    send(&server, &actor, root, "Keep the original plan").await;
    let row = server
        .store
        .list_prefix("turn_checkpoints", &format!("{root}-"), None, 1)
        .await
        .unwrap()
        .documents
        .remove(0);
    let checkpoint: TurnCheckpoint = serde_json::from_value(row.value).unwrap();
    send(&server, &actor, root, "Superseded direction").await;
    let latest = server
        .session(&actor, &root.to_string())
        .await
        .unwrap()
        .value
        .last_sequence;
    let child = SessionId::new();
    let request = RevertThread {
        expected_active: root,
        expected_sequence: latest,
        replacement: ForkCheckpoint {
            destination: child,
            launch_id: CommandId::new(),
            is_review: false,
            machine_id: "switch-machine".into(),
            scope: RestoreScope::Conversation,
            target: None,
            workspace_id: None,
            workspace_path: Some("/workspace/reverted".into()),
        },
    };
    let head = server
        .revert_thread(&actor, root, checkpoint.sequence, &request)
        .await
        .unwrap();
    assert_eq!((head.id, head.active_session_id), (root, child));
    assert_eq!(
        server
            .revert_thread(&actor, root, checkpoint.sequence, &request)
            .await
            .unwrap()
            .active_session_id,
        child
    );
    assert_eq!(
        server
            .conversation(&actor, root)
            .await
            .unwrap()
            .active_session_id,
        child
    );
    assert!(matches!(
        server.ensure_active_child(root).await,
        Err(ServerError::Conflict)
    ));
    let branch = server.canonical_history(&head).await.unwrap();
    assert!(
        branch
            .iter()
            .any(|row| row.text.contains("Keep the original plan"))
    );
    assert!(
        !branch
            .iter()
            .any(|row| row.text.contains("Superseded direction"))
    );
    send(&server, &actor, child, "A new direction").await;
    let row = server
        .store
        .list_prefix("turn_checkpoints", &format!("{child}-"), None, 1)
        .await
        .unwrap()
        .documents
        .remove(0);
    let checkpoint: TurnCheckpoint = serde_json::from_value(row.value).unwrap();
    assert_eq!(checkpoint.prior.unwrap().root, child);
    assert!(
        server
            .store
            .get("reverted_workers", &root.to_string())
            .await
            .unwrap()
            .is_some()
    );
    runtime.close().await;
}
