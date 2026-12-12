use gatehouse_wire::{EnsureValid, MyAccount, ProfileId, UserPreferences, UserPreferencesRecord};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError};

pub trait AccountPreferences {
    fn my_account(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<MyAccount, ServerError>> + Send;
    fn user_preferences(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<UserPreferencesRecord, ServerError>> + Send;
    fn set_user_preferences(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: UserPreferences,
    ) -> impl Future<Output = Result<UserPreferencesRecord, ServerError>> + Send;
}

impl AccountPreferences for Gatehouse {
    async fn my_account(&self, actor: &Principal) -> Result<MyAccount, ServerError> {
        let (_, user): (_, super::accounts::User) =
            self.document("users", &actor.actor_id.to_string()).await?;
        Ok(MyAccount {
            actor_id: actor.actor_id,
            username: user.username,
            is_admin: actor.is_admin,
            has_password: user.password_hash.is_some(),
            is_local_login_enabled: self.is_local_login_enabled,
        })
    }

    async fn user_preferences(
        &self,
        actor: &Principal,
    ) -> Result<UserPreferencesRecord, ServerError> {
        let document = self
            .store
            .get("user_preferences", &actor.actor_id.to_string())
            .await?;
        let value: UserPreferences = document
            .as_ref()
            .map(|record| serde_json::from_value(record.value.clone()))
            .transpose()
            .map_err(|_| ServerError::Unavailable)?
            .unwrap_or_default();
        let saved = match value.default_profile_id {
            Some(id) if is_profile_available(self, actor, id).await? => Some(id),
            _ => None,
        };
        let effective_default_profile_id = match saved {
            Some(id) => Some(id),
            None => first_available_profile(self, actor).await?,
        };
        Ok(UserPreferencesRecord {
            revision: document.map(|record| record.revision),
            is_default_unavailable: value.default_profile_id.is_some() && saved.is_none(),
            value,
            effective_default_profile_id,
        })
    }

    async fn set_user_preferences(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: UserPreferences,
    ) -> Result<UserPreferencesRecord, ServerError> {
        if let Some(id) = value.default_profile_id {
            id.ensure_valid().map_err(|_| ServerError::Invalid)?;
            if !is_profile_available(self, actor, id).await? {
                return Err(ServerError::Forbidden);
            }
        }
        self.save(
            "user_preferences",
            &actor.actor_id.to_string(),
            revision,
            &value,
        )
        .await?;
        self.user_preferences(actor).await
    }
}

async fn is_profile_available(
    server: &Gatehouse,
    actor: &Principal,
    id: ProfileId,
) -> Result<bool, ServerError> {
    if !actor.is_profile_allowed(id) {
        return Ok(false);
    }
    let Some(document) = server.store.get("profiles", &id.to_string()).await? else {
        return Ok(false);
    };
    let profile: Profile =
        serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
    Ok(profile.enabled && actor.is_target_allowed(&profile.execution))
}

async fn first_available_profile(
    server: &Gatehouse,
    actor: &Principal,
) -> Result<Option<ProfileId>, ServerError> {
    let mut after = None;
    for _ in 0..100 {
        let page = server
            .store
            .list_page("profiles", after.as_deref(), 100)
            .await?;
        for document in page.documents {
            let profile: Profile =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if profile.enabled
                && actor.is_profile_allowed(profile.id)
                && actor.is_target_allowed(&profile.execution)
            {
                return Ok(Some(profile.id));
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(None);
        }
    }
    Err(ServerError::Unavailable)
}
