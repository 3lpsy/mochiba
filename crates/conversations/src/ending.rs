use crate::{
    ConversationEndAccess as _, ConversationLifecycle as _,
    end_access::{ending_children, ensure_end_access},
    end_dispatch::dispatch_end_child,
};
use gatehouse_wire::{RequestId, SessionId};
use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::SessionPreparation as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord,
    streams::{CatalogSignal, SessionSignal},
};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionEnding {
    pub session_id: SessionId,
    pub status: String,
    owner: gatehouse_wire::ActorId,
    coordinator: RequestId,
    children: Vec<SessionId>,
}
pub trait ConversationEnding {
    fn session_ending(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<SessionEnding, ServerError>> + Send;
    fn end_session(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<SessionEnding, ServerError>> + Send;
}

impl ConversationEnding for Gatehouse {
    async fn session_ending(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<SessionEnding, ServerError> {
        ensure_end_access(self, actor, session).await?;
        let root = self.conversation_id(session).await?.unwrap_or(session);
        let (_, ending): (_, SessionEnding) =
            self.document("session_endings", &root.to_string()).await?;
        if ending.owner != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        Ok(ending)
    }
    async fn end_session(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<SessionEnding, ServerError> {
        let (ending, record_status, record_failure, record_seq) = {
            let _guard = self.mutation.lock().await;
            let root = self.conversation_id(session).await?.unwrap_or(session);
            let lifecycle_fence = self.conversation_lifecycle_fence(root).await?;
            let record = ensure_end_access(self, actor, session).await?;
            let prior = self.store.get("session_endings", &root.to_string()).await?;
            let mut ending = if let Some(row) = &prior {
                let existing: SessionEnding = serde_json::from_value(row.value.clone())
                    .map_err(|_| ServerError::Unavailable)?;
                if existing.owner != actor.actor_id {
                    return Err(ServerError::Forbidden);
                }
                if existing.status == "ended"
                    || (existing.status == "ending" && existing.coordinator == self.instance_id)
                {
                    return Ok(existing);
                }
                existing
            } else {
                let children =
                    ending_children(self, actor, root, record.start.request.profile_id).await?;
                SessionEnding {
                    session_id: root,
                    status: "ending".into(),
                    owner: actor.actor_id,
                    coordinator: self.instance_id,
                    children,
                }
            };
            ending.children =
                ending_children(self, actor, root, record.start.request.profile_id).await?;
            ending.status = "ending".into();
            ending.coordinator = self.instance_id;
            self.store
                .apply(vec![
                    mochiba_state::service::change(
                        "session_endings",
                        &root.to_string(),
                        prior.map(|row| row.revision),
                        &ending,
                    )?,
                    lifecycle_fence,
                ])
                .await?;
            (
                ending,
                record.status,
                record.failure_reason,
                record.last_sequence,
            )
        };
        publish_ending_signals(
            self,
            &ending,
            session,
            &record_status,
            record_failure.as_deref(),
            record_seq,
        );
        let _ = self.revoke_session_tool_tokens(session).await;
        self.revoke_session_previews(session).await;
        for child_id in &ending.children {
            let _ = self.revoke_session_tool_tokens(*child_id).await;
            self.revoke_session_previews(*child_id).await;
        }
        let server = self.clone();
        let task = ending.clone();
        // Confirming the cleanup outlives the request but stays in its trace.
        tokio::spawn(gatehouse_trace_context::in_current_context(async move {
            finish_ending(&server, task).await;
        }));
        Ok(ending)
    }
}
async fn finish_ending(server_state: &Gatehouse, ending: SessionEnding) {
    let session_id = ending.session_id.to_string();
    let confirm = async {
        for id in &ending.children {
            if server_state
                .store
                .get("session_releases", &id.to_string())
                .await?
                .is_some()
            {
                continue;
            }
            let (doc, session): (_, SessionRecord) =
                server_state.document("sessions", &id.to_string()).await?;
            if session.status == "preparing" {
                let _guard = server_state.mutation.lock().await;
                server_state
                    .fail_prepared_session(&session, doc.revision)
                    .await?;
                continue;
            }
            let sequence = dispatch_end_child(server_state, &session).await?;
            server_state
                .await_assignment(&session.machine_id, sequence)
                .await?;
        }
        Ok::<(), ServerError>(())
    };
    let result =
        gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionEndConfirm)
            .with_session(&session_id)
            .run_result(confirm)
            .await;
    if let Err(error) = &result {
        tracing::warn!(target: "gatehouse_server::conversations::ending", session_id=%ending.session_id,reason=%error,"session end could not confirm runtime cleanup; workspace remains reserved");
    }
    let finished = {
        let _guard = server_state.mutation.lock().await;
        if let Ok((doc, mut current)) = server_state
            .document::<SessionEnding>("session_endings", &ending.session_id.to_string())
            .await
        {
            if current.coordinator != ending.coordinator || current.status != "ending" {
                return;
            }
            current.status = if result.is_ok() {
                "ended"
            } else {
                "retry_required"
            }
            .into();
            if let Err(error) = server_state
                .save(
                    "session_endings",
                    &ending.session_id.to_string(),
                    Some(doc.revision),
                    &current,
                )
                .await
            {
                tracing::error!(target: "gatehouse_server::conversations::ending", session_id=%ending.session_id,reason=%error,"could not persist session end status");
                None
            } else {
                let root_record = server_state
                    .document::<SessionRecord>("sessions", &ending.session_id.to_string())
                    .await
                    .ok()
                    .map(|(_, record)| record);
                Some((current, root_record))
            }
        } else {
            None
        }
    };
    if let Some((current, root_record)) = finished {
        let (status, failure_reason, last_sequence) = root_record.map_or_else(
            || ("stopped".to_owned(), None, 0),
            |record| (record.status, record.failure_reason, record.last_sequence),
        );
        publish_ending_signals(
            server_state,
            &current,
            current.session_id,
            &status,
            failure_reason.as_deref(),
            last_sequence,
        );
    }
}

fn publish_ending_signals(
    server: &Gatehouse,
    ending: &SessionEnding,
    requested_session: SessionId,
    status: &str,
    failure_reason: Option<&str>,
    last_sequence: u64,
) {
    server.streams.publish_catalog(
        ending.owner,
        CatalogSignal::Upsert {
            session_id: ending.session_id,
        },
    );
    let mut targets = std::collections::BTreeSet::new();
    targets.insert(ending.session_id);
    targets.insert(requested_session);
    targets.extend(ending.children.iter().copied());
    for target in targets {
        server.streams.publish_session(
            target,
            SessionSignal::Status {
                status: status.to_owned(),
                failure_reason: failure_reason.map(str::to_owned),
                last_sequence,
                end_status: Some(ending.status.clone()),
            },
        );
    }
}
