use std::collections::{BTreeMap, BTreeSet};

use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery, Principal};
use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, NotificationAuthMode, NotificationDestinationKind,
    NotificationDestinationRecord, NotificationDestinationSource,
};

use super::destinations::is_manageable;
use super::model::{build_auth_mode, is_notification_credential, parse_headers};

#[test]
fn filters_only_active_notification_credentials() {
    let make = |purpose, is_active| CredentialRecord {
        source: None,
        revision: 1,
        version: 1,
        metadata: CredentialMetadata {
            id: "notif-1".into(),
            label: "Ntfy Token".into(),
            owner: CredentialOwner::User(ActorId::new()),
            is_active,
            allowed_profiles: vec![],
            allowed_harnesses: vec![],
            allowed_environment_names: vec!["NOTIFICATION_AUTH".into()],
            allowed_deliveries: vec![Delivery {
                purpose,
                recipient: "ops-alerts".into(),
            }],
            git: None,
            ai: None,
        },
    };
    assert!(is_notification_credential(&make(
        CredentialPurpose::Notification,
        true
    )));
    assert!(!is_notification_credential(&make(
        CredentialPurpose::Notification,
        false
    )));
    assert!(!is_notification_credential(&make(
        CredentialPurpose::GitHosting,
        true
    )));
}

#[test]
fn validates_custom_headers_and_auth_modes() {
    let parsed = parse_headers("X-Env: prod\nX-Team: core\n").unwrap();
    assert_eq!(parsed.get("X-Env").map(String::as_str), Some("prod"));
    assert_eq!(parsed.get("X-Team").map(String::as_str), Some("core"));
    assert!(parse_headers("Authorization: Bearer secret").is_err());
    assert!(parse_headers("missing-colon").is_err());

    assert_eq!(
        build_auth_mode("none", "").unwrap(),
        NotificationAuthMode::None
    );
    assert_eq!(
        build_auth_mode("bearer", "").unwrap(),
        NotificationAuthMode::Bearer
    );
    assert_eq!(
        build_auth_mode("hmac_sha256", "X-Mochiba-Signature-256").unwrap(),
        NotificationAuthMode::HmacSha256 {
            header: "X-Mochiba-Signature-256".into()
        }
    );
    assert!(build_auth_mode("custom_header", "Authorization").is_err());
}

#[test]
fn is_manageable_respects_read_only_owner_and_admin() {
    let owner_id = ActorId::new();
    let other_id = ActorId::new();
    let user = Principal {
        actor_id: owner_id,
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    let admin = Principal {
        actor_id: other_id,
        is_admin: true,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    let mut rec = NotificationDestinationRecord {
        id: "ops".into(),
        label: "Ops".into(),
        kind: NotificationDestinationKind::Webhook,
        url: "https://hooks.example.com/a".into(),
        owner_id: Some(owner_id),
        shared: false,
        users: BTreeSet::new(),
        enabled: true,
        credential_id: None,
        auth_mode: NotificationAuthMode::None,
        default_headers: BTreeMap::new(),
        revision: Some(1),
        source: NotificationDestinationSource::Dynamic,
        read_only: false,
        has_credential: false,
    };
    assert!(is_manageable(&rec, &user));
    assert!(is_manageable(&rec, &admin));

    rec.shared = true;
    assert!(!is_manageable(&rec, &user));
    assert!(is_manageable(&rec, &admin));

    rec.read_only = true;
    assert!(!is_manageable(&rec, &admin));
}
