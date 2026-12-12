use gatehouse_store::Change;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, service::ensure_name};
use std::future::Future;

pub trait SkillRemoval {
    /// Deletes a skill no profile names; content-addressed blobs stay for other skills to reuse.
    fn delete_skill(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SkillRemoval for Gatehouse {
    async fn delete_skill(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        let document = self
            .store
            .get("skills", id)
            .await?
            .ok_or(ServerError::NotFound)?;
        if document.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        if is_named_by_a_profile(self, id).await? {
            return Err(ServerError::Conflict);
        }
        self.store
            .apply(vec![Change {
                kind: "skills".into(),
                id: id.into(),
                expected_revision: Some(expected_revision),
                value: None,
            }])
            .await?;
        self.changed.notify_waiters();
        tracing::info!(
            target: "gatehouse_server::skills::service",
            skill_id = id,
            actor_id = %actor.actor_id,
            "skill deleted"
        );
        Ok(())
    }
}

async fn is_named_by_a_profile(server: &Gatehouse, id: &str) -> Result<bool, ServerError> {
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("profiles", after.as_deref(), 100)
            .await?;
        for document in page.documents {
            let profile: Profile =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if profile.skill_ids.contains(id) {
                return Ok(true);
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(false);
        }
    }
}
