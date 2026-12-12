use gatehouse_store::Document;
use gatehouse_wire::{ActorId, CommandId, RequestId, SessionId};
use mochiba_state::{Principal, ServerError};
use serde::{Deserialize, Serialize};
use wire_workflows::{
    Workflow, WorkflowDefinition, WorkflowRun, WorkflowStatus, WorkflowTarget, WorkflowTrigger,
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub id: RequestId,
    pub grant: Principal,
    pub definition: WorkflowDefinition,
    #[serde(default)]
    pub is_archived: bool,
    pub is_paused: bool,
    pub next_at: Option<u64>,
    pub active: Option<RequestId>,
    #[serde(default)]
    pub has_webhook: bool,
}

impl Record {
    pub fn key(&self) -> String {
        format!("{}-{}", self.grant.actor_id, self.id)
    }

    pub fn view(self, revision: u64) -> Workflow {
        Workflow {
            id: self.id,
            revision,
            definition: self.definition,
            is_archived: self.is_archived,
            is_paused: self.is_paused,
            next_at: self.next_at,
            active_run: self.active,
            has_webhook: self.has_webhook,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Run {
    pub view: WorkflowRun,
    pub grant: Principal,
    pub launch: CommandId,
    pub command: Option<CommandId>,
    pub cursor: u64,
    pub is_prepared: bool,
}

impl Run {
    pub fn start(
        record: &Record,
        id: RequestId,
        grant: Principal,
        now: u64,
        steps: Vec<String>,
        trigger: WorkflowTrigger,
    ) -> Self {
        let existing = record.definition.target == WorkflowTarget::Thread;
        Self {
            grant,
            launch: CommandId::new(),
            command: None,
            cursor: 0,
            is_prepared: existing,
            view: WorkflowRun {
                id,
                workflow: record.id,
                name: record.definition.name.clone(),
                steps,
                status: WorkflowStatus::Queued,
                started_at: now,
                finished_at: None,
                session: if existing {
                    record.definition.source_session
                } else {
                    SessionId::new()
                },
                evidence: vec![],
                detail: None,
                trigger,
            },
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub owner: ActorId,
    pub workflow: RequestId,
}

pub(super) fn run_key(record: &Record, id: RequestId) -> String {
    format!("{}-{id}", record.key())
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(doc: Document) -> Result<T, ServerError> {
    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)
}

pub(super) async fn write_workflow(
    server_state: &mochiba_state::Gatehouse,
    record: &Record,
    revision: Option<u64>,
    mut changes: Vec<gatehouse_store::Change>,
) -> Result<(), ServerError> {
    let key = record.key();
    changes.push(mochiba_state::service::change(
        "workflows",
        &key,
        revision,
        record,
    )?);
    let active = record.active.is_some() || (!record.is_paused && record.next_at.is_some());
    match (active, server_state.store.get("workflow_jobs", &key).await?) {
        (true, None) => changes.push(mochiba_state::service::change(
            "workflow_jobs",
            &key,
            None,
            &Job {
                owner: record.grant.actor_id,
                workflow: record.id,
            },
        )?),
        (false, Some(row)) => changes.push(remove(row)),
        _ => {}
    }
    server_state.store.apply(changes).await?;
    server_state.changed.notify_waiters();
    Ok(())
}

pub(super) fn remove(row: Document) -> gatehouse_store::Change {
    gatehouse_store::Change {
        kind: row.kind,
        id: row.id,
        expected_revision: Some(row.revision),
        value: None,
    }
}

pub(super) async fn workflow_record(
    server: &mochiba_state::Gatehouse,
    actor: &Principal,
    id: RequestId,
) -> Result<(Document, Record), ServerError> {
    server
        .document("workflows", &format!("{}-{id}", actor.actor_id))
        .await
}
