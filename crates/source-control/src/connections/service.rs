use super::validate::{static_to_record, validate_connection_input};
use gatehouse_wire::{GitConnectionInput, GitConnectionRecord};
use mochiba_state::{
    Gatehouse, Principal, ServerError, StoredGitConnection,
    service::{ensure_name, now},
};
use std::future::Future;

pub trait GitConnectionsService {
    fn list_git_connections(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<GitConnectionRecord>, ServerError>> + Send;
    fn get_git_connection(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<GitConnectionRecord, ServerError>> + Send;
    fn put_git_connection(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        input: GitConnectionInput,
    ) -> impl Future<Output = Result<GitConnectionRecord, ServerError>> + Send;
    fn delete_git_connection(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl GitConnectionsService for Gatehouse {
    async fn list_git_connections(
        &self,
        actor: &Principal,
    ) -> Result<Vec<GitConnectionRecord>, ServerError> {
        let mut records = Vec::new();
        for (revision, stored) in list_dynamic_connections(self).await? {
            if actor.is_admin || stored.actor == actor.actor_id {
                records.push(stored.to_record(revision));
            }
        }
        for (id, conn) in self.forges.entries() {
            if actor.is_admin || conn.actor == actor.actor_id {
                records.push(static_to_record(id, conn));
            }
        }
        records.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(records)
    }

    async fn get_git_connection(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<GitConnectionRecord, ServerError> {
        ensure_name(id)?;
        if let Some(doc) = self.store.get("git_connections", id).await? {
            let stored: StoredGitConnection =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if !actor.is_admin && stored.actor != actor.actor_id {
                return Err(ServerError::NotFound);
            }
            return Ok(stored.to_record(doc.revision));
        }
        if let Some(conn) = self.forges.find_by_id(id) {
            if !actor.is_admin && conn.actor != actor.actor_id {
                return Err(ServerError::NotFound);
            }
            return Ok(static_to_record(id.to_owned(), conn));
        }
        Err(ServerError::NotFound)
    }

    async fn put_git_connection(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        input: GitConnectionInput,
    ) -> Result<GitConnectionRecord, ServerError> {
        ensure_name(&input.id)?;
        // A file connection is read-only through the API, like its delete.
        if self.forges.find_by_id(&input.id).is_some() {
            return Err(ServerError::Forbidden);
        }
        if !actor.is_admin && input.actor != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        let validated = validate_connection_input(self, actor, input).await?;
        let _guard = self.mutation.lock().await;
        let current = self.store.get("git_connections", &validated.id).await?;
        let created_at = if let Some(doc) = &current {
            let previous: StoredGitConnection =
                serde_json::from_value(doc.value.clone()).map_err(|_| ServerError::Unavailable)?;
            // Enforce ownership before revision check to avoid leaking foreign IDs or revisions.
            if !actor.is_admin && previous.actor != actor.actor_id {
                return Err(ServerError::NotFound);
            }
            if expected_revision != Some(doc.revision) {
                return Err(ServerError::Conflict);
            }
            previous.created_at
        } else {
            if expected_revision.is_some() {
                return Err(ServerError::Conflict);
            }
            now()
        };
        if self
            .forges
            .connection(validated.actor, validated.profile, &validated.repository)
            .is_some()
        {
            return Err(ServerError::Conflict);
        }
        for (_, other) in list_dynamic_connections(self).await? {
            if other.id != validated.id
                && other.actor == validated.actor
                && other.profile == validated.profile
                && other.repository == validated.repository
            {
                return Err(ServerError::Conflict);
            }
        }
        let stored = StoredGitConnection {
            created_at,
            updated_at: now(),
            ..validated
        };
        self.save("git_connections", &stored.id, expected_revision, &stored)
            .await?;
        let doc = self
            .store
            .get("git_connections", &stored.id)
            .await?
            .ok_or(ServerError::Unavailable)?;
        Ok(stored.to_record(doc.revision))
    }

    async fn delete_git_connection(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        ensure_name(id)?;
        if self.forges.find_by_id(id).is_some() {
            return Err(ServerError::Forbidden);
        }
        let _guard = self.mutation.lock().await;
        let doc = self
            .store
            .get("git_connections", id)
            .await?
            .ok_or(ServerError::NotFound)?;
        let stored: StoredGitConnection =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if !actor.is_admin && stored.actor != actor.actor_id {
            return Err(ServerError::NotFound);
        }
        if doc.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        self.store
            .apply(vec![gatehouse_store::Change {
                kind: "git_connections".into(),
                id: id.to_owned(),
                expected_revision: Some(expected_revision),
                value: None,
            }])
            .await?;
        self.changed.notify_waiters();
        Ok(())
    }
}

pub(crate) async fn list_dynamic_connections(
    server: &Gatehouse,
) -> Result<Vec<(u64, StoredGitConnection)>, ServerError> {
    let mut after = None;
    let mut out = Vec::new();
    loop {
        let page = server
            .store
            .list_page("git_connections", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let stored: StoredGitConnection =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            out.push((doc.revision, stored));
            if out.len() > 4096 {
                return Err(ServerError::Unavailable);
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(out);
        }
    }
}
