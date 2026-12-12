use gatehouse_wire::{
    AgentToolPolicy, CrossSessionAccessGrant, CrossSessionPermission, CrossSessionScope,
};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, service::now};

use crate::grants::{GRANTS_KIND, grant_key};
use crate::lineage::AgentToolLineage as _;

pub(crate) async fn check_cross_session_authorized(
    server: &Gatehouse,
    owner: &Principal,
    caller: &SessionRecord,
    target: &SessionRecord,
    effective_policy: &AgentToolPolicy,
    permission: CrossSessionPermission,
) -> Result<bool, ServerError> {
    // Strict single-owner invariant across all scopes, static allowlists, and explicit grants.
    if caller.owner_id != target.owner_id || owner.actor_id != target.owner_id {
        return Ok(false);
    }
    if caller.id == target.id {
        return Ok(permission != CrossSessionPermission::SendMessage);
    }
    if effective_policy.allowed_session_ids.contains(&target.id) {
        return Ok(true);
    }
    if effective_policy.allow_explicit_grants {
        let key = grant_key(caller.id, target.id);
        if let Some(doc) = server.store.get(GRANTS_KIND, &key).await? {
            let grant: CrossSessionAccessGrant =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if grant.is_active(now())
                && grant.owner_id == caller.owner_id
                && grant.permissions.contains(&permission)
            {
                return Ok(true);
            }
        }
    }
    match effective_policy.cross_session_scope {
        CrossSessionScope::None => Ok(false),
        CrossSessionScope::ChildrenOnly => server.is_descendant_of(caller.id, target.id).await,
        CrossSessionScope::SameOwnerSameProfile => {
            if target.start.request.profile_id == caller.start.request.profile_id {
                Ok(true)
            } else {
                server.is_descendant_of(caller.id, target.id).await
            }
        }
        CrossSessionScope::SameOwnerAnyProfile => {
            let target_profile = target.start.request.profile_id;
            let profile_ok = target_profile == caller.start.request.profile_id
                || effective_policy
                    .allowed_target_profiles
                    .contains(&target_profile)
                || (effective_policy.allowed_target_profiles.is_empty()
                    && owner.is_profile_allowed(target_profile));
            if profile_ok {
                Ok(true)
            } else {
                server.is_descendant_of(caller.id, target.id).await
            }
        }
    }
}
