use crate::{ActorId, ProfileId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPreferences {
    pub default_profile_id: Option<ProfileId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPreferencesRecord {
    pub revision: Option<u64>,
    pub value: UserPreferences,
    pub effective_default_profile_id: Option<ProfileId>,
    pub is_default_unavailable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyAccount {
    pub actor_id: ActorId,
    pub username: String,
    pub is_admin: bool,
    pub has_password: bool,
    pub is_local_login_enabled: bool,
}
