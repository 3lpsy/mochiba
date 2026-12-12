//! Named preview scenarios for `mochiba-ui-fixtures`.

use std::collections::BTreeMap;

use gatehouse_wire::{HarnessKind, RequestId, SessionId};

pub use crate::data::{
    CLOCK_EPOCH_MS, SAMPLE_ACCOUNT_ID, SAMPLE_SESSION_ID, SAMPLE_WORKFLOW_ID, SAMPLE_WORKSPACE_ID,
};
use crate::data::{
    SAMPLE_CREDENTIAL_ID, SAMPLE_GIT_SECRET_ID, SAMPLE_SECOND_SESSION_ID, account_models,
    active_agent_tool_grants, api_tokens, auth_state, browser_config, credential_grants,
    credentials, filesystem_routes, git_connections, machines_catalog, mcp_servers, my_account,
    network_policies, notification_destinations, notification_settings, profiles_catalog,
    provider_accounts, providers, ratecards, secret_sources, session_agent_tool_audit,
    session_agent_tool_children, session_agent_tool_grants, session_agent_tools_view,
    session_checkpoints, session_conversation, session_delegations, session_detail, session_events,
    session_followups, session_goal, session_messages, session_pulls, session_restored_history,
    session_usage_page, session_usage_summary, sessions_catalog, skills_catalog, teams,
    terminal_accepted, terminal_output, thread_search_page, tunnels, user_preferences,
    users_catalog, voice_capabilities, web_push_config, web_push_subscriptions, worker_leases,
    worker_templates, workflow_runs, workflow_webhook_config, workflow_webhook_deliveries,
    workflows_page, workspace_git_support, workspace_placement, workspaces,
};
use crate::scenarios_auth::{
    credentials_only_scenario, files_edge_scenario, imported_theme_scenario, member_scenario,
    reauth_scenario, signed_out_config_error_scenario, signed_out_local_scenario,
    signed_out_none_scenario, signed_out_oidc_scenario, usage_edge_scenario, usage_empty_scenario,
};
use crate::scenarios_coverage::{
    approval_error_scenario, session_ending_scenario, session_failed_scenario,
    session_multimedia_scenario, session_rich_scenario, session_starting_scenario,
    session_switching_scenario, setup_attention_scenario, terminal_unsupported_scenario,
};
use crate::scenarios_routes::{interactive_routes, second_session_routes};
use crate::scenarios_streaming::{authenticated_sse_routes, session_virtualized_scenario};
use crate::scenarios_variants::{
    agent_tools_scenario, approval_scenario, auth_error_scenario, empty_scenario, error_scenario,
    files_error_scenario, files_readonly_scenario, files_scenario, light_scenario,
    running_scenario, signed_out_scenario,
};
use crate::schema::{FixtureBundle, Route, SCHEMA_VERSION, Scenario};

const NAMES: &[&str] = &[
    "default",
    "empty",
    "signed-out",
    "signed-out-oidc",
    "signed-out-local",
    "signed-out-none",
    "signed-out-config-error",
    "reauth",
    "member",
    "imported-theme",
    "error",
    "auth-error",
    "light",
    "running",
    "approval",
    "approval-error",
    "session-rich",
    "session-multimedia",
    "session-virtualized",
    "session-starting",
    "session-failed",
    "session-ending",
    "session-switching",
    "setup-attention",
    "credentials-only",
    "files",
    "files-readonly",
    "files-error",
    "files-edge",
    "usage-edge",
    "usage-empty",
    "agent-tools",
    "terminal-unsupported",
];
const BASE_PATH: &str = "/";

/// Returns all available scenario names in stable order.
pub fn scenario_names() -> &'static [&'static str] {
    NAMES
}

/// Builds a single named scenario, or `Ok(None)` when `name` is unknown.
pub fn scenario(name: &str) -> Result<Option<Scenario>, serde_json::Error> {
    match name {
        "default" => populated().map(Some),
        "empty" => empty_scenario().map(Some),
        "signed-out" => signed_out_scenario().map(Some),
        "signed-out-oidc" => signed_out_oidc_scenario().map(Some),
        "signed-out-local" => signed_out_local_scenario().map(Some),
        "signed-out-none" => signed_out_none_scenario().map(Some),
        "signed-out-config-error" => Ok(Some(signed_out_config_error_scenario())),
        "reauth" => reauth_scenario().map(Some),
        "member" => member_scenario().map(Some),
        "imported-theme" => imported_theme_scenario().map(Some),
        "error" => error_scenario().map(Some),
        "auth-error" => auth_error_scenario().map(Some),
        "light" => light_scenario().map(Some),
        "running" => running_scenario().map(Some),
        "approval" => approval_scenario().map(Some),
        "approval-error" => approval_error_scenario().map(Some),
        "session-rich" => session_rich_scenario().map(Some),
        "session-multimedia" => session_multimedia_scenario().map(Some),
        "session-virtualized" => session_virtualized_scenario().map(Some),
        "session-starting" => session_starting_scenario().map(Some),
        "session-failed" => session_failed_scenario().map(Some),
        "session-ending" => session_ending_scenario().map(Some),
        "session-switching" => session_switching_scenario().map(Some),
        "setup-attention" => setup_attention_scenario().map(Some),
        "credentials-only" => credentials_only_scenario().map(Some),
        "files" => files_scenario().map(Some),
        "files-readonly" => files_readonly_scenario().map(Some),
        "files-error" => files_error_scenario().map(Some),
        "files-edge" => files_edge_scenario().map(Some),
        "usage-edge" => usage_edge_scenario().map(Some),
        "usage-empty" => usage_empty_scenario().map(Some),
        "agent-tools" => agent_tools_scenario().map(Some),
        "terminal-unsupported" => terminal_unsupported_scenario().map(Some),
        _ => Ok(None),
    }
}

/// Builds the full schema v1 fixture bundle containing every scenario.
pub fn bundle() -> Result<FixtureBundle, serde_json::Error> {
    let mut scenarios = BTreeMap::new();
    for name in NAMES {
        if let Some(entry) = scenario(name)? {
            scenarios.insert((*name).to_owned(), entry);
        }
    }
    Ok(FixtureBundle {
        schema_version: SCHEMA_VERSION,
        base_path: BASE_PATH.to_owned(),
        scenarios,
    })
}

pub(crate) fn session_path(suffix: &str) -> String {
    format!("/api/v1/sessions/{SAMPLE_SESSION_ID}{suffix}")
}

pub(crate) fn second_session_path(suffix: &str) -> String {
    format!("/api/v1/sessions/{SAMPLE_SECOND_SESSION_ID}{suffix}")
}

pub(crate) fn workspace_path(suffix: &str) -> String {
    format!("/api/v1/workspaces/{SAMPLE_WORKSPACE_ID}{suffix}")
}

pub(crate) fn account_models_path() -> String {
    format!("/api/v1/provider-accounts/{SAMPLE_ACCOUNT_ID}/models")
}

pub(crate) fn workflow_runs_path() -> String {
    format!("/api/v1/workflows/{SAMPLE_WORKFLOW_ID}/runs")
}

pub(crate) fn workflow_webhook_path(suffix: &str) -> String {
    format!("/api/v1/workflows/{SAMPLE_WORKFLOW_ID}/webhook{suffix}")
}

pub(crate) fn populated() -> Result<Scenario, serde_json::Error> {
    let sample_ws = workspaces(true).into_iter().next();
    let empty_terminals: Vec<RequestId> = Vec::new();
    let primary_id: SessionId = SAMPLE_SESSION_ID.parse().expect("static session id");

    let mut routes = vec![
        Route::get_ok("/api/v1/browser/config", &browser_config())?,
        Route::get_ok("/api/v1/browser/me", &auth_state())?,
        Route::get_ok("/api/v1/browser/voice", &voice_capabilities())?,
        Route::get_ok("/api/v1/browser/push/config", &web_push_config())?,
        Route::get_ok(
            "/api/v1/browser/push/subscriptions",
            &web_push_subscriptions(true),
        )?,
        Route::get_ok("/api/v1/me/account", &my_account())?,
        Route::get_ok("/api/v1/me/preferences", &user_preferences(true))?,
        Route::get_ok("/api/v1/me/notifications", &notification_settings(true))?,
        Route::get_ok(
            "/api/v1/notification-destinations",
            &notification_destinations(true),
        )?,
        Route::get_ok("/api/v1/git-connections", &git_connections(true))?,
        Route::get_ok("/api/v1/me/thread-search", &thread_search_page(true))?,
        Route::get_ok("/api/v1/catalog/profiles", &profiles_catalog(true))?,
        Route::get_ok("/api/v1/catalog/machines", &machines_catalog(true))?,
        Route::get_ok("/api/v1/catalog/sessions", &sessions_catalog(true))?,
        Route::get_ok("/api/v1/catalog/users", &users_catalog(true))?,
        Route::get_ok(session_path(""), &session_detail())?,
        Route::get_ok(session_path("/messages"), &session_messages())?,
        Route::get_ok(
            session_path("/attachments"),
            &serde_json::json!({ "items": [] }),
        )?,
        Route::get_ok(session_path("/events"), &session_events())?,
        Route::get_ok(
            session_path("/conversation"),
            &session_conversation(primary_id, HarnessKind::Claude),
        )?,
        Route::get_ok(session_path("/checkpoints"), &session_checkpoints())?,
        Route::get_ok(
            session_path("/restored-history"),
            &session_restored_history(false),
        )?,
        Route::get_ok(session_path("/delegations"), &session_delegations(true))?,
        Route::get_ok(session_path("/followups"), &session_followups())?,
        Route::get_ok(session_path("/workspace"), &sample_ws)?,
        Route::get_ok(session_path("/terminals"), &empty_terminals)?,
        Route::post_ok(session_path("/terminals"), &terminal_accepted())?,
        Route::get_ok(session_path("/terminals/*"), &terminal_output())?,
        Route::post_ok(session_path("/terminals/*"), &terminal_accepted())?,
        Route::get_ok(session_path("/goal"), &session_goal(true))?,
        Route::get_ok(session_path("/usage"), &session_usage_page())?,
        Route::get_ok(session_path("/usage/summary"), &session_usage_summary())?,
        Route::get_ok(
            session_path("/agent-tools"),
            &session_agent_tools_view(true),
        )?,
        Route::get_ok(
            session_path("/agent-tools/grants"),
            &session_agent_tool_grants(true),
        )?,
        Route::get_ok(
            session_path("/agent-tools/children"),
            &session_agent_tool_children(true),
        )?,
        Route::get_ok(
            session_path("/agent-tools/audit"),
            &session_agent_tool_audit(true),
        )?,
        Route::get_ok(
            "/api/v1/agent-tools/grants",
            &active_agent_tool_grants(true),
        )?,
        Route::get_ok(session_path("/git/pulls"), &session_pulls())?,
        Route::get_ok("/api/v1/workspaces", &workspaces(true))?,
        Route::get_ok(workspace_path(""), &sample_ws)?,
        Route::get_ok(workspace_path("/placement"), &workspace_placement())?,
        Route::get_ok(workspace_path("/support"), &workspace_git_support())?,
        Route::get_ok("/api/v1/providers", &providers(true))?,
        Route::get_ok("/api/v1/provider-accounts", &provider_accounts(true))?,
        Route::get_ok(account_models_path(), &account_models())?,
        Route::get_ok("/api/v1/secret-sources", &secret_sources())?,
        Route::get_ok("/api/v1/credentials", &credentials(true))?,
        Route::get_ok(
            format!("/api/v1/credentials/{SAMPLE_CREDENTIAL_ID}/grants"),
            &credential_grants(),
        )?,
        Route::get_ok(
            format!("/api/v1/credentials/{SAMPLE_GIT_SECRET_ID}/grants"),
            &credential_grants(),
        )?,
        Route::get_ok("/api/v1/teams", &teams(true))?,
        Route::get_ok("/api/v1/tokens", &api_tokens(true))?,
        Route::get_ok("/api/v1/skills", &skills_catalog(true))?,
        Route::get_ok("/api/v1/workflows/enabled", &true)?,
        Route::get_ok("/api/v1/workflows", &workflows_page(true))?,
        Route::get_ok(workflow_runs_path(), &workflow_runs(true))?,
        Route::get_ok(workflow_webhook_path(""), &workflow_webhook_config(true))?,
        Route::get_ok(
            workflow_webhook_path("/deliveries"),
            &workflow_webhook_deliveries(true),
        )?,
        Route::get_ok("/api/v1/worker-templates", &worker_templates(true))?,
        Route::get_ok("/api/v1/worker-leases", &worker_leases(true))?,
        Route::get_ok("/api/v1/network/policies", &network_policies(true))?,
        Route::get_ok("/api/v1/network/tunnels", &tunnels(true))?,
        Route::get_ok("/api/v1/mcp-servers", &mcp_servers(true))?,
        Route::get_ok("/api/v1/ratecards", &ratecards(true))?,
    ];
    routes.extend(interactive_routes()?);
    routes.extend(second_session_routes()?);
    routes.extend(filesystem_routes(
        &session_path("/filesystem"),
        primary_id,
        true,
        true,
    )?);

    Ok(Scenario {
        description: "Signed-in operator with active sessions, workspaces, providers, credentials, skills, workflows, notifications, and usage"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes,
        sse: authenticated_sse_routes()?,
    })
}
