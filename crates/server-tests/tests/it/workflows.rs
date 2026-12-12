use crate::conversation::{workflow_event, workflow_fixture};
use gatehouse_wire::{ActorId, HarnessEvent, RequestId, SessionId, TurnId};
use mochiba_sessions::SessionAdmission;
use mochiba_state::now;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workflows::Job;
use mochiba_workflows::{WorkflowDefinitions, WorkflowRuns, WorkflowScheduler};
use wire_workflows::{SaveWorkflow, Schedule, WorkflowDefinition, WorkflowStatus, WorkflowTarget};

fn definition(source_session: SessionId) -> WorkflowDefinition {
    WorkflowDefinition {
        name: "Weekly changelog".into(),
        source_session,
        target: WorkflowTarget::Thread,
        steps: vec!["Draft the changelog".into(), "Proofread the draft".into()],
        schedule: None,
    }
}
#[tokio::test]
async fn completed_turn_advances_once_after_a_gateway_restart() {
    let (_dir, server, actor, start, connection) = workflow_fixture().await;
    let source = start.request.session_id;
    let id = RequestId::new();
    let request = SaveWorkflow {
        revision: None,
        definition: definition(source),
    };
    server
        .save_workflow(&actor, id, request.clone())
        .await
        .unwrap();
    let job = Job {
        owner: actor.actor_id,
        workflow: id,
    };
    let run = RequestId::new();
    let queued = server.manual_workflow_run(&actor, id, run).await.unwrap();
    assert_eq!(
        server.manual_workflow_run(&actor, id, run).await.unwrap(),
        queued
    );
    server.advance_workflow(job.clone()).await.unwrap();
    let resumed = Gatehouse::new(server.store.clone(), server.authority.clone());
    resumed.advance_workflow(job.clone()).await.unwrap();
    let read = || async {
        resumed
            .workflow_runs(&actor, id, None)
            .await
            .unwrap()
            .items
            .remove(0)
    };
    let current = read().await;
    assert_eq!(current.evidence.len(), 1);
    let event = |turn_id| HarnessEvent::TurnCompleted {
        turn_id,
        is_success: true,
        summary: None,
    };
    workflow_event(&resumed, connection, source, event(TurnId::new())).await;
    resumed.advance_workflow(job.clone()).await.unwrap();
    assert!(read().await.evidence[0].finished_at.is_none());
    workflow_event(
        &resumed,
        connection,
        source,
        event(current.evidence[0].turn),
    )
    .await;
    resumed.advance_workflow(job.clone()).await.unwrap();
    resumed.pause_workflow(&actor, id, true).await.unwrap();
    resumed.advance_workflow(job.clone()).await.unwrap();
    assert_eq!(read().await.evidence.len(), 1);
    resumed.pause_workflow(&actor, id, false).await.unwrap();
    resumed.advance_workflow(job.clone()).await.unwrap();
    let current = read().await;
    assert_eq!(current.evidence.len(), 2);
    workflow_event(
        &resumed,
        connection,
        source,
        event(current.evidence[1].turn),
    )
    .await;
    resumed.advance_workflow(job.clone()).await.unwrap();
    assert_eq!(read().await.status, WorkflowStatus::Completed);
    assert_eq!(
        resumed
            .store
            .list("session_messages", 5)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        resumed.store.list("workflow_jobs", 5).await.unwrap().len(),
        0
    );
    verify_archiving(&resumed, &actor, id).await;
}
async fn verify_archiving(resumed: &Gatehouse, actor: &Principal, id: RequestId) {
    resumed.archive_workflow(actor, id, true).await.unwrap();
    assert_eq!(
        resumed
            .list_workflows(actor, None, false)
            .await
            .unwrap()
            .items
            .len(),
        0
    );
    assert_eq!(
        resumed
            .list_workflows(actor, None, true)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        resumed.workflow_runs(actor, id, None).await.unwrap().items[0].status,
        WorkflowStatus::Completed
    );
}
#[tokio::test]
async fn scheduling_coalesces_missed_runs_and_rechecks_owner_and_grants() {
    let (_dir, server, actor, start, _) = workflow_fixture().await;
    let id = RequestId::new();
    let mut def = definition(start.request.session_id);
    def.schedule = Some(Schedule {
        start_at: now() - 180,
        interval_seconds: Some(60),
        cron: None,
        timezone: None,
    });
    server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: def.clone(),
            },
        )
        .await
        .unwrap();
    let other = Principal {
        actor_id: ActorId::new(),
        ..actor.clone()
    };
    assert!(matches!(
        server
            .manual_workflow_run(&other, id, RequestId::new())
            .await,
        Err(ServerError::NotFound)
    ));
    let restricted = Principal {
        is_admin: false,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
        ..actor.clone()
    };
    assert!(matches!(
        server
            .manual_workflow_run(&restricted, id, RequestId::new())
            .await,
        Err(ServerError::Forbidden)
    ));
    let job = Job {
        owner: actor.actor_id,
        workflow: id,
    };
    server.advance_workflow(job.clone()).await.unwrap();
    let record = server
        .list_workflows(&actor, None, false)
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|workflow| workflow.id == id)
        .unwrap();
    assert!(record.next_at.unwrap() > now());
    let (doc, mut user): (_, mochiba_accounts::User) = server
        .document("users", &actor.actor_id.to_string())
        .await
        .unwrap();
    user.enabled = false;
    server
        .save("users", &doc.id, Some(doc.revision), &user)
        .await
        .unwrap();
    server.advance_workflow(job).await.unwrap();
    let run = server
        .workflow_runs(&actor, id, None)
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(run.status, WorkflowStatus::Failed);
    assert_eq!(run.evidence.len(), 0);
    assert_eq!(
        server
            .store
            .list("command_assignments", 5)
            .await
            .unwrap()
            .len(),
        0
    );
}
#[tokio::test]
async fn template_admission_and_cancellation_precede_dispatch() {
    let (_dir, server, actor, start, _) = workflow_fixture().await;
    let mut def = definition(start.request.session_id);
    def.target = WorkflowTarget::WorkerTemplate {
        template_id: "absent".into(),
    };
    let id = RequestId::new();
    assert!(
        server
            .save_workflow(
                &actor,
                id,
                SaveWorkflow {
                    revision: None,
                    definition: def.clone()
                }
            )
            .await
            .is_err()
    );
    def.target = WorkflowTarget::FreshSession;
    server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: def,
            },
        )
        .await
        .unwrap();
    let run = server
        .manual_workflow_run(&actor, id, RequestId::new())
        .await
        .unwrap();
    assert_ne!(run.session, start.request.session_id);
    let stopped = server
        .cancel_workflow_run(&actor, id, run.id)
        .await
        .unwrap();
    assert_eq!(stopped.status, WorkflowStatus::Canceled);
    assert_eq!(
        stopped,
        server
            .cancel_workflow_run(&actor, id, run.id)
            .await
            .unwrap()
    );
    assert_eq!(
        server
            .store
            .list("workflow_cleanup", 5)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        server.store.list("workflow_jobs", 5).await.unwrap().len(),
        0
    );
}

#[tokio::test]
async fn fresh_session_completes_on_its_own_worker_workspace() {
    let (_dir, server, actor, start, connection) = workflow_fixture().await;
    let runtime = crate::conversation::WorkflowRuntime::launch(server.clone(), connection, None);
    let mut def = definition(start.request.session_id);
    def.target = WorkflowTarget::FreshSession;
    let id = RequestId::new();
    server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: def,
            },
        )
        .await
        .unwrap();
    let run = server
        .manual_workflow_run(&actor, id, RequestId::new())
        .await
        .unwrap();
    let job = Job {
        owner: actor.actor_id,
        workflow: id,
    };
    let completed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let _ = server.advance_workflow(job.clone()).await;
            let run = server
                .workflow_runs(&actor, id, None)
                .await
                .unwrap()
                .items
                .remove(0);
            if run.status.is_terminal() {
                break run;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        completed.status,
        WorkflowStatus::Completed,
        "{:?}",
        completed.detail
    );
    assert!(
        completed
            .evidence
            .iter()
            .all(|e| e.session == run.session && e.success == Some(true))
    );
    let child = server
        .session(&actor, &run.session.to_string())
        .await
        .unwrap()
        .value;
    assert_ne!(child.start.request.workspace, start.request.workspace);
    runtime.close().await;
}

#[tokio::test]
async fn named_template_reserves_one_deployable_worker_across_ticks() {
    let (_dir, mut server, actor, start, _) = workflow_fixture().await;
    crate::workers::install_workflow_template(&mut server, start.request.profile_id);
    let mut def = definition(start.request.session_id);
    def.target = WorkflowTarget::WorkerTemplate {
        template_id: "small".into(),
    };
    let id = RequestId::new();
    server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: def,
            },
        )
        .await
        .unwrap();
    let run = server
        .manual_workflow_run(&actor, id, RequestId::new())
        .await
        .unwrap();
    let job = Job {
        owner: actor.actor_id,
        workflow: id,
    };
    server.advance_workflow(job.clone()).await.unwrap();
    server.advance_workflow(job).await.unwrap();
    let leases = server.store.list("worker_leases", 2).await.unwrap();
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].id, run.session.to_string());
    assert_eq!(
        leases[0].value["lease"]["owner"],
        actor.actor_id.to_string()
    );
    assert_eq!(leases[0].value["lease"]["template_id"], "small");
    assert_eq!(
        leases[0].value["lease"]["session_id"],
        run.session.to_string()
    );
    server
        .cancel_workflow_run(&actor, id, run.id)
        .await
        .unwrap();
    assert_eq!(
        server
            .store
            .list("workflow_cleanup", 2)
            .await
            .unwrap()
            .len(),
        1
    );
}
