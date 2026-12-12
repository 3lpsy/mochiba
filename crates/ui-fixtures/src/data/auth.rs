use std::collections::BTreeSet;

use gatehouse_wire::{
    ActorId, MyAccount, NotificationEvent, NotificationRequest, NotificationRule,
    NotificationSettings, ProfileId, ThreadSearchHit, ThreadSearchPage, UserPreferences,
    UserPreferencesRecord,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::data::common::{
    Catalog, Document, actor_id, profile_id, secondary_actor_id, session_id,
};

#[derive(Debug, Clone, Serialize)]
pub struct BrowserConfig {
    pub local_login: bool,
    pub oidc: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Principal {
    pub actor_id: ActorId,
    pub is_admin: bool,
    pub profiles: BTreeSet<ProfileId>,
    pub targets: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthState {
    pub principal: Principal,
    pub csrf_token: String,
    pub rum: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserSummary {
    pub principal: Principal,
    pub username: String,
    pub enabled: bool,
    pub has_password: bool,
}

pub fn browser_config() -> BrowserConfig {
    BrowserConfig {
        local_login: true,
        oidc: true,
    }
}

pub fn principal(admin: bool) -> Principal {
    Principal {
        actor_id: if admin {
            actor_id()
        } else {
            secondary_actor_id()
        },
        is_admin: admin,
        profiles: BTreeSet::from([profile_id()]),
        targets: BTreeSet::from([
            "local".to_owned(),
            "podman".to_owned(),
            "kubernetes".to_owned(),
        ]),
    }
}

pub fn auth_state() -> AuthState {
    AuthState {
        principal: principal(true),
        csrf_token: "fixture-csrf-token-01".to_owned(),
        rum: json!({ "enabled": false }),
    }
}

pub fn member_auth_state() -> AuthState {
    AuthState {
        principal: principal(false),
        csrf_token: "fixture-csrf-token-member".to_owned(),
        rum: json!({ "enabled": false }),
    }
}

pub fn my_account() -> MyAccount {
    MyAccount {
        actor_id: actor_id(),
        username: "operator".to_owned(),
        is_admin: true,
        has_password: true,
        is_local_login_enabled: true,
    }
}

pub fn member_my_account() -> MyAccount {
    MyAccount {
        actor_id: secondary_actor_id(),
        username: "reviewer".to_owned(),
        is_admin: false,
        has_password: false,
        is_local_login_enabled: false,
    }
}

pub fn user_preferences(populated: bool) -> UserPreferencesRecord {
    let default_profile = populated.then(profile_id);
    UserPreferencesRecord {
        revision: populated.then_some(2),
        value: UserPreferences {
            default_profile_id: default_profile,
        },
        effective_default_profile_id: default_profile,
        is_default_unavailable: false,
    }
}

pub fn unavailable_default_preferences() -> UserPreferencesRecord {
    let missing: ProfileId = "01960000-0000-7000-8000-000000000099"
        .parse()
        .expect("static missing profile id");
    UserPreferencesRecord {
        revision: Some(2),
        value: UserPreferences {
            default_profile_id: Some(missing),
        },
        effective_default_profile_id: None,
        is_default_unavailable: true,
    }
}

pub fn notification_settings(populated: bool) -> NotificationSettings {
    let rules = if populated {
        vec![NotificationRule {
            destination: "ntfy-alerts".to_owned(),
            events: BTreeSet::from([
                NotificationEvent::Approval,
                NotificationEvent::TurnCompleted,
                NotificationEvent::TurnFailed,
            ]),
            request: NotificationRequest::Ntfy,
        }]
    } else {
        Vec::new()
    };
    NotificationSettings {
        revision: populated.then_some(3),
        destinations: if populated {
            vec!["ntfy-alerts".to_owned()]
        } else {
            Vec::new()
        },
        rules,
    }
}

pub fn http_notification_settings() -> NotificationSettings {
    NotificationSettings {
        revision: Some(4),
        destinations: vec!["webhook-ops".to_owned()],
        rules: vec![NotificationRule {
            destination: "webhook-ops".to_owned(),
            events: BTreeSet::from([NotificationEvent::Approval, NotificationEvent::TurnFailed]),
            request: NotificationRequest::Http {
                method: gatehouse_wire::NotificationMethod::Post,
                content_type: "application/json".to_owned(),
                headers: std::collections::BTreeMap::from([(
                    "X-Mochiba-Source".to_owned(),
                    "gatehouse".to_owned(),
                )]),
                body: r#"{"event":"{{event}}","session":"{{session_id}}"}"#.to_owned(),
            },
        }],
    }
}

pub fn users_catalog(populated: bool) -> Catalog<UserSummary> {
    let mut items = vec![Document {
        id: actor_id().to_string(),
        revision: 4,
        value: UserSummary {
            principal: principal(true),
            username: "operator".to_owned(),
            enabled: true,
            has_password: true,
        },
    }];
    if populated {
        items.push(Document {
            id: secondary_actor_id().to_string(),
            revision: 2,
            value: UserSummary {
                principal: principal(false),
                username: "reviewer".to_owned(),
                enabled: true,
                has_password: false,
            },
        });
    }
    Catalog { items, next: None }
}

pub fn thread_search_page(populated: bool) -> ThreadSearchPage {
    let hits = if populated {
        vec![ThreadSearchHit {
            cursor: "hit-1".to_owned(),
            session_id: session_id(),
            source: "title".to_owned(),
            snippet: "Align browser API transport".to_owned(),
        }]
    } else {
        Vec::new()
    };
    ThreadSearchPage { hits, next: None }
}
