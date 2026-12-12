use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, AgentToolAuditOutcome, AgentToolAuditPage, AgentToolAuditRecord, AgentToolKind,
    EnsureValid, MAX_AGENT_TOOL_AUDIT_CODE, MAX_AGENT_TOOL_AUDIT_PATH, SessionId,
    is_valid_template_segment,
};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, service::now};

use crate::policy::ensure_owner_or_admin;

pub(crate) const AUDIT_KIND: &str = "agent_tool_audit";
const MAX_AUDIT_PER_SESSION: usize = 500;
const DEFAULT_AUDIT_LIMIT: u64 = 50;
const MAX_AUDIT_LIMIT: u64 = 200;

static AUDIT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct AgentToolAuditEntry {
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub tool: AgentToolKind,
    pub target_session_id: Option<SessionId>,
    pub target_template_id: Option<String>,
    pub target_path: Option<String>,
    pub outcome: AgentToolAuditOutcome,
    pub latency_ms: u64,
}

pub trait AgentToolAudit {
    fn record_agent_tool_audit(
        &self,
        entry: AgentToolAuditEntry,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn list_agent_tool_audit(
        &self,
        actor: &Principal,
        session_id: SessionId,
        after: Option<&str>,
        limit: Option<u64>,
    ) -> impl Future<Output = Result<AgentToolAuditPage, ServerError>> + Send;
}

impl AgentToolAudit for Gatehouse {
    async fn record_agent_tool_audit(&self, entry: AgentToolAuditEntry) -> Result<(), ServerError> {
        let recorded_at = now();
        let millis = now_millis();
        let seq = AUDIT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut nonce = [0u8; 2];
        getrandom::fill(&mut nonce).map_err(|_| ServerError::Unavailable)?;
        let id = format!(
            "{}:{millis:020}-{:08}-{}",
            entry.session_id,
            seq % 100_000_000,
            hex::encode(nonce)
        );
        let outcome = match entry.outcome {
            AgentToolAuditOutcome::Allowed => AgentToolAuditOutcome::Allowed,
            AgentToolAuditOutcome::Denied { code } => AgentToolAuditOutcome::Denied {
                code: sanitize(&code, MAX_AGENT_TOOL_AUDIT_CODE),
            },
            AgentToolAuditOutcome::Failed { code } => AgentToolAuditOutcome::Failed {
                code: sanitize(&code, MAX_AGENT_TOOL_AUDIT_CODE),
            },
        };
        let record = AgentToolAuditRecord {
            id: id.clone(),
            recorded_at_unix_seconds: recorded_at,
            session_id: entry.session_id,
            actor_id: entry.actor_id,
            tool: entry.tool,
            target_session_id: entry.target_session_id,
            target_template_id: entry
                .target_template_id
                .filter(|tpl| is_valid_template_segment(tpl)),
            target_path: entry
                .target_path
                .as_deref()
                .map(|path| sanitize(path, MAX_AGENT_TOOL_AUDIT_PATH)),
            outcome,
            latency_ms: entry.latency_ms,
        };
        record.ensure_valid().map_err(|_| ServerError::Invalid)?;
        self.store
            .apply(vec![Change {
                kind: AUDIT_KIND.into(),
                id,
                expected_revision: None,
                value: Some(serde_json::to_value(&record).map_err(|_| ServerError::Invalid)?),
            }])
            .await?;
        if seq.is_multiple_of(32) {
            let _ = trim_session_audit(self, entry.session_id).await;
        }
        Ok(())
    }

    async fn list_agent_tool_audit(
        &self,
        actor: &Principal,
        session_id: SessionId,
        after: Option<&str>,
        limit: Option<u64>,
    ) -> Result<AgentToolAuditPage, ServerError> {
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        ensure_owner_or_admin(actor, &session)?;
        let limit = limit.unwrap_or(DEFAULT_AUDIT_LIMIT);
        if !(1..=MAX_AUDIT_LIMIT).contains(&limit) {
            return Err(ServerError::Invalid);
        }
        let prefix = format!("{session_id}:");
        let page = self
            .store
            .list_prefix_before(AUDIT_KIND, &prefix, after, limit)
            .await?;
        let mut items = Vec::with_capacity(page.documents.len());
        for doc in page.documents {
            let record: AgentToolAuditRecord =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            items.push(record);
        }
        Ok(AgentToolAuditPage {
            items,
            next: page.next,
        })
    }
}

async fn trim_session_audit(server: &Gatehouse, session_id: SessionId) -> Result<(), ServerError> {
    let prefix = format!("{session_id}:");
    let mut rows = Vec::new();
    let mut after = None;
    loop {
        let page = server
            .store
            .list_prefix(AUDIT_KIND, &prefix, after.as_deref(), 500)
            .await?;
        for doc in page.documents {
            rows.push((doc.id, doc.revision));
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    if rows.len() <= MAX_AUDIT_PER_SESSION {
        return Ok(());
    }
    let excess = rows.len() - MAX_AUDIT_PER_SESSION;
    for chunk in rows[..excess].chunks(50) {
        let changes = chunk
            .iter()
            .map(|(id, revision)| Change {
                kind: AUDIT_KIND.into(),
                id: id.clone(),
                expected_revision: Some(*revision),
                value: None,
            })
            .collect();
        server.store.apply(changes).await?;
    }
    let _ = server.store.purge_deleted(AUDIT_KIND, 500).await;
    Ok(())
}

fn sanitize(value: &str, max_bytes: usize) -> String {
    let mut output = String::with_capacity(value.len().min(max_bytes));
    for ch in value.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if output.len() + ch.len_utf8() > max_bytes {
            break;
        }
        output.push(ch);
    }
    output
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
