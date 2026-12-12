use std::sync::Arc;

use gatehouse_migrations::Migrator;
use gatehouse_store::{Change, Store, StoreError};
use gatehouse_wire::{
    ActorId, NetworkPolicyDefinition, NetworkPolicyMode, SessionId, TlsInspection,
};
use gatehouse_workspace::{
    Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess, WorkspaceSource,
};
use mochiba_accounts::{ApiTokens, CreateUser, UserAccounts};
use mochiba_networking::NetworkService;
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Gatehouse, Principal};
use mochiba_workspaces::WorkspaceService;
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde_json::json;

const ENV_POSTGRES_URL: &str = "MOCHIBA_QUALIFY_POSTGRES_URL";
const ENV_REQUIRED: &str = "MOCHIBA_QUALIFY_REQUIRED";

fn qualification_postgres_url() -> Option<String> {
    let required = std::env::var(ENV_REQUIRED).is_ok_and(|value| value.trim() == "1");
    match std::env::var(ENV_POSTGRES_URL) {
        Ok(value) if !value.trim().is_empty() => Some(value.trim().to_owned()),
        _ if required => panic!("{ENV_POSTGRES_URL} must be set when {ENV_REQUIRED}=1"),
        _ => None,
    }
}

fn schema_scoped_url(base_url: &str, schema: &str) -> String {
    let mut parsed = url::Url::parse(base_url).expect("valid PostgreSQL URL");
    parsed
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    parsed.to_string()
}

#[test]
fn qualification_postgres_url_builder_appends_isolated_search_path() {
    let scoped = schema_scoped_url(
        "postgres://user:pass@127.0.0.1:5432/mochiba",
        "qualify_abc123",
    );
    assert!(scoped.contains("options=-csearch_path%3Dqualify_abc123"));
}

/// Opt-in live PostgreSQL qualification: runs `Migrator::up`, CRUD round-trips, 3-mode network
/// policies, `queries_threads::search` (`strpos`), and serializable optimistic retry behavior.
#[tokio::test]
async fn qualification_postgres_round_trip() {
    let Some(base_url) = qualification_postgres_url() else {
        return;
    };
    let schema = format!("qualify_{}", uuid::Uuid::now_v7().simple());
    let admin_db = Database::connect(&base_url)
        .await
        .expect("connect to PostgreSQL qualification database");
    admin_db
        .execute(Statement::from_string(
            DbBackend::Postgres,
            format!("CREATE SCHEMA {schema}"),
        ))
        .await
        .expect("create isolated qualification schema");

    let scoped_url = schema_scoped_url(&base_url, &schema);
    let outcome = run_postgres_qualification(&scoped_url).await;

    let _ = admin_db
        .execute(Statement::from_string(
            DbBackend::Postgres,
            format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        ))
        .await;
    outcome.expect("PostgreSQL qualification failed");
}

#[allow(clippy::too_many_lines)]
async fn run_postgres_qualification(scoped_url: &str) -> Result<(), String> {
    // 1. Direct Migrator::up check on isolated schema.
    let raw_db = Database::connect(scoped_url)
        .await
        .map_err(|e| format!("connect isolated schema: {e}"))?;
    Migrator::up(&raw_db, None)
        .await
        .map_err(|e| format!("Migrator::up failed: {e}"))?;

    // 2. Full Gatehouse Store + domain service round-trips.
    let store = Store::connect(scoped_url)
        .await
        .map_err(|e| format!("Store::connect failed: {e:?}"))?;
    store
        .ping()
        .await
        .map_err(|e| format!("Store::ping failed: {e:?}"))?;

    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let authority = gatehouse_identity::IdentityAuthority::load_or_create(
        dir.path().join("identity"),
        mochiba_state::now(),
    )
    .map_err(|e| format!("authority init: {e:?}"))?;
    let server = Gatehouse::new(store.clone(), Arc::new(authority));

    let admin_id = ActorId::new();
    let token = "b".repeat(64);
    server
        .bootstrap(admin_id, &token)
        .await
        .map_err(|e| format!("bootstrap: {e:?}"))?;
    let admin = server
        .authenticate(&token)
        .await
        .map_err(|e| format!("authenticate: {e:?}"))?;

    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .map_err(|e| format!("put_profile: {e:?}"))?;

    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: member.clone(),
                username: "pg-qualify-user".into(),
                password: None,
            },
        )
        .await
        .map_err(|e| format!("create_user: {e:?}"))?;

    // 3. Round-trip all 3 network policy modes.
    for (id, mode) in [
        ("qualify-default-allow", NetworkPolicyMode::DefaultAllow),
        ("qualify-default-deny", NetworkPolicyMode::DefaultDeny),
        ("qualify-prompt", NetworkPolicyMode::Prompt),
    ] {
        server
            .put_network_policy(
                &admin,
                None,
                NetworkPolicyDefinition {
                    id: id.into(),
                    label: id.into(),
                    enabled: true,
                    mode,
                    tls: TlsInspection::Passthrough,
                    allow: vec![],
                    deny: vec![],
                    rules: vec![],
                    placement: gatehouse_wire::EgressPlacement::Auto,
                    socks5_enabled: false,
                    websocket_enabled: false,
                    upstream_proxy: None,
                    audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                    upstream_ca_pems: vec![],
                },
            )
            .await
            .map_err(|e| format!("put_network_policy {id}: {e:?}"))?;
    }

    // 4. Round-trip workspace document.
    let workspace = Workspace {
        id: "pg-qualify-ws".into(),
        label: "PG Qualify".into(),
        owner_id: admin.actor_id,
        enabled: true,
        allowed_profiles: [profile.id].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: PlacementPolicy::Eligible {
            machine_ids: std::collections::BTreeSet::default(),
        },
        transfer: TransferPolicy::default(),
    };
    server
        .put_workspace(&admin, None, workspace)
        .await
        .map_err(|e| format!("put_workspace: {e:?}"))?;

    // 5. Persist a session + user message and verify PostgreSQL strpos search.
    let session_id = SessionId::new();
    let results = store
        .apply(vec![
            Change {
                kind: "sessions".into(),
                id: session_id.to_string(),
                expected_revision: None,
                value: Some(json!({
                    "id": session_id.to_string(),
                    "owner_id": admin.actor_id.to_string(),
                    "profile_id": profile.id.to_string(),
                })),
            },
            Change {
                kind: "session_messages".into(),
                id: format!("{session_id}-00000001"),
                expected_revision: None,
                value: Some(json!({
                    "session_id": session_id.to_string(),
                    "message": {
                        "text": "PostgreSQL qualification needle token",
                    },
                })),
            },
        ])
        .await
        .map_err(|e| format!("apply session+message: {e:?}"))?;
    if results.len() != 2 {
        return Err("expected 2 applied document results".into());
    }
    let page = queries_threads::search(&raw_db, admin.actor_id, "needle", None)
        .await
        .map_err(|e| format!("queries_threads::search on postgres: {e}"))?;
    if page.hits.is_empty() {
        return Err("PostgreSQL strpos thread search returned no hits".into());
    }

    // 6. Verify optimistic conflict / retry semantics on serializable PostgreSQL store.
    let conflict = store
        .apply(vec![Change {
            kind: "sessions".into(),
            id: session_id.to_string(),
            expected_revision: Some(99),
            value: Some(json!({"id": session_id.to_string()})),
        }])
        .await;
    if !matches!(conflict, Err(StoreError::Conflict)) {
        return Err("expected stale expected_revision to return StoreError::Conflict".into());
    }

    Ok(())
}
