use std::future::Future;

use gatehouse_wire::{
    ActorId, AgentToolPolicy, MAX_SPAWN_DEPTH_CEILING, SessionId, SessionSpawnLineage,
};
use mochiba_state::{Gatehouse, ServerError};
use uuid::Uuid;

use crate::lineage_queries::{
    collect_ancestors_inner, collect_descendants_inner, commit_child_lineage,
    count_active_children_inner, count_owner_active_spawned_inner, rollback_child_spawn_inner,
};
use crate::policy::AgentToolPolicyService as _;

pub(crate) const LINEAGE_KIND: &str = "agent_tool_lineage";
pub const MAX_OWNER_ACTIVE_SPAWNED: usize = 32;

#[derive(Debug)]
pub enum SpawnReserveError {
    Quota {
        code: &'static str,
        message: &'static str,
    },
    Server(ServerError),
}

impl From<ServerError> for SpawnReserveError {
    fn from(value: ServerError) -> Self {
        Self::Server(value)
    }
}

pub struct ReserveChildSpawn<'a> {
    pub parent_id: SessionId,
    pub child_id: SessionId,
    pub owner_id: ActorId,
    pub parent_effective: &'a AgentToolPolicy,
    pub target_profile_max_depth: u8,
    pub worker_lease_id: Option<Uuid>,
    pub template_id: Option<String>,
}

pub trait AgentToolLineage {
    fn session_lineage(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<SessionSpawnLineage, ServerError>> + Send;

    fn reserve_child_spawn(
        &self,
        request: ReserveChildSpawn<'_>,
    ) -> impl Future<Output = Result<SessionSpawnLineage, SpawnReserveError>> + Send;

    fn rollback_child_spawn(
        &self,
        parent_id: SessionId,
        child_id: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn record_child_lineage(
        &self,
        parent_id: SessionId,
        child_id: SessionId,
        child_max_depth: u8,
        worker_lease_id: Option<Uuid>,
        template_id: Option<String>,
    ) -> impl Future<Output = Result<SessionSpawnLineage, ServerError>> + Send;

    fn is_descendant_of(
        &self,
        ancestor: SessionId,
        candidate: SessionId,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;

    fn collect_ancestors(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Vec<SessionId>, ServerError>> + Send;

    fn collect_descendants(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Vec<SessionId>, ServerError>> + Send;

    fn count_active_children(
        &self,
        parent_id: SessionId,
    ) -> impl Future<Output = Result<u16, ServerError>> + Send;

    fn count_owner_active_spawned(
        &self,
        owner_id: ActorId,
    ) -> impl Future<Output = Result<usize, ServerError>> + Send;
}

impl AgentToolLineage for Gatehouse {
    async fn session_lineage(
        &self,
        session_id: SessionId,
    ) -> Result<SessionSpawnLineage, ServerError> {
        if let Some(doc) = self
            .store
            .get(LINEAGE_KIND, &session_id.to_string())
            .await?
        {
            let value: SessionSpawnLineage =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            return Ok(value);
        }
        let (_, _, effective) = self.effective_agent_tool_policy(session_id).await?;
        Ok(SessionSpawnLineage::root(
            session_id,
            effective.limits.max_spawn_depth,
        ))
    }

    async fn reserve_child_spawn(
        &self,
        request: ReserveChildSpawn<'_>,
    ) -> Result<SessionSpawnLineage, SpawnReserveError> {
        let _guard = self.mutation.lock().await;
        let existing_parent = self
            .store
            .get(LINEAGE_KIND, &request.parent_id.to_string())
            .await
            .map_err(ServerError::from)?;
        let parent = match &existing_parent {
            Some(doc) => serde_json::from_value::<SessionSpawnLineage>(doc.value.clone())
                .map_err(|_| ServerError::Unavailable)?,
            None => SessionSpawnLineage::root(
                request.parent_id,
                request.parent_effective.limits.max_spawn_depth,
            ),
        };
        let max_depth = parent
            .inherited_max_spawn_depth
            .min(request.parent_effective.limits.max_spawn_depth)
            .min(MAX_SPAWN_DEPTH_CEILING);
        if parent.spawn_depth >= max_depth {
            return Err(SpawnReserveError::Quota {
                code: "max_spawn_depth",
                message: "maximum spawn depth reached",
            });
        }
        let active_children = count_active_children_inner(self, request.parent_id).await?;
        if active_children >= request.parent_effective.limits.max_active_children {
            return Err(SpawnReserveError::Quota {
                code: "max_active_children",
                message: "maximum active child sessions reached",
            });
        }
        if parent.total_spawns >= request.parent_effective.limits.max_total_spawns_per_session {
            return Err(SpawnReserveError::Quota {
                code: "max_total_spawns",
                message: "maximum total spawns for this session reached",
            });
        }
        let owner_active = count_owner_active_spawned_inner(self, request.owner_id).await?;
        if owner_active >= MAX_OWNER_ACTIVE_SPAWNED {
            return Err(SpawnReserveError::Quota {
                code: "owner_spawn_cap",
                message: "per-owner active spawned session limit reached",
            });
        }
        commit_child_lineage(
            self,
            parent,
            existing_parent.map(|doc| doc.revision),
            request.child_id,
            max_depth.min(request.target_profile_max_depth),
            request.worker_lease_id,
            request.template_id,
        )
        .await
        .map_err(SpawnReserveError::from)
    }

    async fn rollback_child_spawn(
        &self,
        parent_id: SessionId,
        child_id: SessionId,
    ) -> Result<(), ServerError> {
        rollback_child_spawn_inner(self, parent_id, child_id).await
    }

    async fn record_child_lineage(
        &self,
        parent_id: SessionId,
        child_id: SessionId,
        child_max_depth: u8,
        worker_lease_id: Option<Uuid>,
        template_id: Option<String>,
    ) -> Result<SessionSpawnLineage, ServerError> {
        let _guard = self.mutation.lock().await;
        let existing_parent = self.store.get(LINEAGE_KIND, &parent_id.to_string()).await?;
        let parent = match &existing_parent {
            Some(doc) => serde_json::from_value::<SessionSpawnLineage>(doc.value.clone())
                .map_err(|_| ServerError::Unavailable)?,
            None => self.session_lineage(parent_id).await?,
        };
        let max_depth = parent.inherited_max_spawn_depth.min(child_max_depth);
        commit_child_lineage(
            self,
            parent,
            existing_parent.map(|doc| doc.revision),
            child_id,
            max_depth,
            worker_lease_id,
            template_id,
        )
        .await
    }

    async fn is_descendant_of(
        &self,
        ancestor: SessionId,
        candidate: SessionId,
    ) -> Result<bool, ServerError> {
        if ancestor == candidate {
            return Ok(false);
        }
        Ok(collect_ancestors_inner(self, candidate)
            .await?
            .contains(&ancestor))
    }

    async fn collect_ancestors(
        &self,
        session_id: SessionId,
    ) -> Result<Vec<SessionId>, ServerError> {
        collect_ancestors_inner(self, session_id).await
    }

    async fn collect_descendants(
        &self,
        session_id: SessionId,
    ) -> Result<Vec<SessionId>, ServerError> {
        collect_descendants_inner(self, session_id).await
    }

    async fn count_active_children(&self, parent_id: SessionId) -> Result<u16, ServerError> {
        count_active_children_inner(self, parent_id).await
    }

    async fn count_owner_active_spawned(&self, owner_id: ActorId) -> Result<usize, ServerError> {
        count_owner_active_spawned_inner(self, owner_id).await
    }
}

pub(crate) fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "stopped" | "reconciliation_required"
    )
}
