use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    ForgeKind, ForgePermission, GitConnectionRecord, GitConnectionSource, NotificationAuthMode,
    NotificationDestinationKind, NotificationDestinationRecord, NotificationDestinationSource,
    NotificationTestResult, RequestId,
};
use wire_workflows::{
    WorkflowPage, WorkflowWebhookConfig, WorkflowWebhookDelivery, WorkflowWebhookSecretResponse,
};

use crate::data::common::{
    CLOCK_EPOCH_SECS, SAMPLE_GIT_SECRET_ID, actor_id, profile_id, workflow_run_id,
};

pub fn git_connections(populated: bool) -> Vec<GitConnectionRecord> {
    if !populated {
        return Vec::new();
    }
    vec![
        GitConnectionRecord {
            id: "conn-github-main".to_owned(),
            label: "Mochiba main repository".to_owned(),
            kind: ForgeKind::Github,
            repository: "https://github.com/example-org/mochiba.git".to_owned(),
            api: Some("https://api.github.com/repos/example-org/mochiba".to_owned()),
            actor: actor_id(),
            profile: profile_id(),
            permissions: BTreeSet::from([
                ForgePermission::Read,
                ForgePermission::Open,
                ForgePermission::Review,
                ForgePermission::Push,
            ]),
            api_credential_id: Some(SAMPLE_GIT_SECRET_ID.to_owned()),
            push_credential_id: None,
            push_username: Some("git".to_owned()),
            api_username: None,
            reviewer_id: None,
            enabled: true,
            revision: Some(2),
            source: GitConnectionSource::Dynamic,
            read_only: false,
            has_api_credential: true,
            has_push_credential: true,
        },
        GitConnectionRecord {
            id: "static-0123456789abcdef".to_owned(),
            label: "Internal Forgejo mirror".to_owned(),
            kind: ForgeKind::Forgejo,
            repository: "https://git.example.invalid/team/demo-api.git".to_owned(),
            api: Some("https://git.example.invalid/api/v1/repos/team/demo-api".to_owned()),
            actor: actor_id(),
            profile: profile_id(),
            permissions: BTreeSet::from([ForgePermission::Read, ForgePermission::Push]),
            api_credential_id: None,
            push_credential_id: None,
            push_username: None,
            api_username: None,
            reviewer_id: None,
            enabled: true,
            revision: None,
            source: GitConnectionSource::Static,
            read_only: true,
            has_api_credential: true,
            has_push_credential: true,
        },
    ]
}

pub fn notification_destinations(populated: bool) -> Vec<NotificationDestinationRecord> {
    if !populated {
        return Vec::new();
    }
    vec![
        NotificationDestinationRecord {
            id: "ops-ntfy".to_owned(),
            label: "Ops ntfy alerts".to_owned(),
            kind: NotificationDestinationKind::Ntfy,
            url: "https://ntfy.example.invalid/ops-alerts".to_owned(),
            owner_id: None,
            shared: true,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: Some("sec-demo-notif".to_owned()),
            auth_mode: NotificationAuthMode::Bearer,
            default_headers: BTreeMap::new(),
            revision: Some(1),
            source: NotificationDestinationSource::Dynamic,
            read_only: false,
            has_credential: true,
        },
        NotificationDestinationRecord {
            id: "ci-webhook".to_owned(),
            label: "CI signed webhook".to_owned(),
            kind: NotificationDestinationKind::Webhook,
            url: "https://hooks.example.invalid/mochiba".to_owned(),
            owner_id: Some(actor_id()),
            shared: false,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: Some("sec-demo-notif".to_owned()),
            auth_mode: NotificationAuthMode::HmacSha256 {
                header: "X-Mochiba-Signature-256".to_owned(),
            },
            default_headers: BTreeMap::from([("X-Source".to_owned(), "mochiba".to_owned())]),
            revision: Some(2),
            source: NotificationDestinationSource::Dynamic,
            read_only: false,
            has_credential: true,
        },
        NotificationDestinationRecord {
            id: "static-ops".to_owned(),
            label: "Static escalation topic".to_owned(),
            kind: NotificationDestinationKind::Ntfy,
            url: "https://ntfy.example.invalid/***".to_owned(),
            owner_id: None,
            shared: true,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: None,
            auth_mode: NotificationAuthMode::Bearer,
            default_headers: BTreeMap::new(),
            revision: None,
            source: NotificationDestinationSource::Static,
            read_only: true,
            has_credential: true,
        },
    ]
}

pub fn notification_test_result() -> NotificationTestResult {
    NotificationTestResult {
        delivered: true,
        status_code: Some(200),
        error: None,
    }
}

pub fn workflow_webhook_config(populated: bool) -> WorkflowWebhookConfig {
    if !populated {
        return WorkflowWebhookConfig {
            enabled: false,
            secret_prefix: None,
            created_at: None,
            rotated_at: None,
        };
    }
    WorkflowWebhookConfig {
        enabled: true,
        secret_prefix: Some("mch_whsec_9a".to_owned()),
        created_at: Some(CLOCK_EPOCH_SECS.saturating_sub(86_400)),
        rotated_at: Some(CLOCK_EPOCH_SECS.saturating_sub(3_600)),
    }
}

pub fn workflow_webhook_secret() -> WorkflowWebhookSecretResponse {
    WorkflowWebhookSecretResponse {
        secret: "mch_whsec_fixture_synthetic_secret_value_0001".to_owned(),
        secret_prefix: "mch_whsec_fi".to_owned(),
        rotated_at: CLOCK_EPOCH_SECS,
    }
}

pub fn workflow_webhook_deliveries(populated: bool) -> WorkflowPage<WorkflowWebhookDelivery> {
    let items = if populated {
        vec![
            WorkflowWebhookDelivery {
                id: "01960000-0000-7000-8000-000000000601"
                    .parse::<RequestId>()
                    .expect("static delivery id 1"),
                received_at: CLOCK_EPOCH_SECS.saturating_sub(900),
                event: Some("push".to_owned()),
                delivery_id: Some("gh-deliv-001".to_owned()),
                status: "accepted".to_owned(),
                run_id: Some(workflow_run_id()),
                detail: None,
            },
            WorkflowWebhookDelivery {
                id: "01960000-0000-7000-8000-000000000602"
                    .parse::<RequestId>()
                    .expect("static delivery id 2"),
                received_at: CLOCK_EPOCH_SECS.saturating_sub(1_800),
                event: Some("push".to_owned()),
                delivery_id: Some("gh-deliv-001".to_owned()),
                status: "deduplicated".to_owned(),
                run_id: Some(workflow_run_id()),
                detail: Some("duplicate delivery id".to_owned()),
            },
        ]
    } else {
        Vec::new()
    };
    WorkflowPage { items, next: None }
}
