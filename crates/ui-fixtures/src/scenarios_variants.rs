//! Derived scenarios for empty, auth, error, theme, streaming, approval, and file-browser states.

use std::collections::BTreeMap;

use gatehouse_wire::SessionId;

use crate::data::{
    CLOCK_EPOCH_MS, SAMPLE_SESSION_ID, active_agent_tool_grants, api_tokens,
    approval_session_events, auth_state, browser_config, credentials, filesystem_error_route,
    filesystem_routes, git_connections, machines_catalog, mcp_servers, my_account,
    network_policies, notification_destinations, notification_settings, preview_list_empty,
    profiles_catalog, provider_accounts, providers, ratecards, running_session_events,
    running_session_followups, secret_sources, session_restored_history, sessions_catalog,
    sessions_catalog_with_agent_child, skills_catalog, teams, thread_search_page, tunnels,
    user_preferences, users_catalog, voice_capabilities, web_push_config, web_push_subscriptions,
    worker_leases, worker_templates, workflow_runs, workflow_webhook_config,
    workflow_webhook_deliveries, workflows_page, workspaces,
};
use crate::scenarios::{
    account_models_path, populated, session_path, workflow_runs_path, workflow_webhook_path,
    workspace_path,
};
use crate::scenarios_routes::protected_errors;
use crate::scenarios_streaming::empty_sse_routes;
use crate::schema::{Route, Scenario};

pub(crate) fn empty_scenario() -> Result<Scenario, serde_json::Error> {
    Ok(Scenario {
        description: "Signed-in operator with no sessions, workspaces, accounts, credentials, skills, or workflows"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes: vec![
            Route::get_ok("/api/v1/browser/config", &browser_config())?,
            Route::get_ok("/api/v1/browser/me", &auth_state())?,
            Route::get_ok("/api/v1/browser/voice", &voice_capabilities())?,
            Route::get_ok("/api/v1/browser/push/config", &web_push_config())?,
            Route::get_ok(
                "/api/v1/browser/push/subscriptions",
                &web_push_subscriptions(false),
            )?,
            Route::get_ok("/api/v1/me/account", &my_account())?,
            Route::get_ok("/api/v1/me/preferences", &user_preferences(false))?,
            Route::get_ok("/api/v1/me/notifications", &notification_settings(false))?,
            Route::get_ok(
                "/api/v1/notification-destinations",
                &notification_destinations(false),
            )?,
            Route::get_ok("/api/v1/git-connections", &git_connections(false))?,
            Route::get_ok("/api/v1/me/thread-search", &thread_search_page(false))?,
            Route::get_ok("/api/v1/catalog/profiles", &profiles_catalog(false))?,
            Route::get_ok("/api/v1/catalog/machines", &machines_catalog(false))?,
            Route::get_ok("/api/v1/catalog/sessions", &sessions_catalog(false))?,
            Route::get_ok("/api/v1/catalog/users", &users_catalog(false))?,
            Route::get_error(session_path(""), 404, "session not found"),
            Route::get_ok("/api/v1/workspaces", &workspaces(false))?,
            Route::get_error(workspace_path(""), 404, "workspace not found"),
            Route::get_ok("/api/v1/providers", &providers(false))?,
            Route::get_ok("/api/v1/provider-accounts", &provider_accounts(false))?,
            Route::get_error(account_models_path(), 404, "account not found"),
            Route::get_ok("/api/v1/secret-sources", &secret_sources())?,
            Route::get_ok("/api/v1/credentials", &credentials(false))?,
            Route::get_ok("/api/v1/teams", &teams(false))?,
            Route::get_ok("/api/v1/tokens", &api_tokens(false))?,
            Route::get_ok("/api/v1/skills", &skills_catalog(false))?,
            Route::get_ok("/api/v1/workflows/enabled", &true)?,
            Route::get_ok("/api/v1/workflows", &workflows_page(false))?,
            Route::get_ok(workflow_runs_path(), &workflow_runs(false))?,
            Route::get_ok(workflow_webhook_path(""), &workflow_webhook_config(false))?,
            Route::get_ok(
                workflow_webhook_path("/deliveries"),
                &workflow_webhook_deliveries(false),
            )?,
            Route::get_ok("/api/v1/worker-templates", &worker_templates(false))?,
            Route::get_ok("/api/v1/worker-leases", &worker_leases(false))?,
            Route::get_ok("/api/v1/agent-tools/grants", &active_agent_tool_grants(false))?,
            Route::get_ok("/api/v1/network/policies", &network_policies(false))?,
            Route::get_ok("/api/v1/network/tunnels", &tunnels(false))?,
            Route::get_ok("/api/v1/mcp-servers", &mcp_servers(false))?,
            Route::get_ok("/api/v1/ratecards", &ratecards(false))?,
        ],
        sse: empty_sse_routes(),
    })
}

pub(crate) fn signed_out_scenario() -> Result<Scenario, serde_json::Error> {
    let mut routes = vec![
        Route::get_ok("/api/v1/browser/config", &browser_config())?,
        Route::get_error("/api/v1/browser/me", 401, "authentication required"),
        Route::post_error(
            "/api/v1/browser/login",
            401,
            "Invalid username or password.",
        ),
    ];
    routes.extend(protected_errors(401, "authentication required"));
    Ok(Scenario {
        description: "Unauthenticated browser session showing local and OIDC sign-in options"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes,
        sse: Vec::new(),
    })
}

pub(crate) fn auth_error_scenario() -> Result<Scenario, serde_json::Error> {
    Ok(Scenario {
        description: "Initial /api/v1/browser/me check failing with 503 connection error banner"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes: vec![
            Route::get_ok("/api/v1/browser/config", &browser_config())?,
            Route::get_error("/api/v1/browser/me", 503, "server temporarily unavailable"),
        ],
        sse: Vec::new(),
    })
}

pub(crate) fn error_scenario() -> Result<Scenario, serde_json::Error> {
    let mut routes = vec![
        Route::get_ok("/api/v1/browser/config", &browser_config())?,
        Route::get_ok("/api/v1/browser/me", &auth_state())?,
    ];
    routes.extend(protected_errors(
        503,
        "server backend temporarily unavailable",
    ));
    Ok(Scenario {
        description: "Signed-in operator while Gatehouse data endpoints return 503 unavailable"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes,
        sse: Vec::new(),
    })
}

pub(crate) fn light_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Populated workbench rendered in light appearance mode".clone_into(&mut base.description);
    base.local_storage.insert(
        "mochiba.appearance".to_owned(),
        r#"{"mode":"light","colors":{}}"#.to_owned(),
    );
    Ok(base)
}

pub(crate) fn running_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Active streaming session with reasoning, running tool, stop button, and queued followup"
        .clone_into(&mut base.description);
    let mut detail = crate::data::session_detail();
    "running".clone_into(&mut detail.value.status);
    detail.value.last_sequence = 6;
    replace_route(&mut base.routes, Route::get_ok(session_path(""), &detail)?);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &running_session_events())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/followups"), &running_session_followups())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/preview"), &preview_list_empty())?,
    );
    Ok(base)
}

pub(crate) fn approval_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session awaiting approval and user input with restored checkpoint history"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &approval_session_events())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(
            session_path("/restored-history"),
            &session_restored_history(true),
        )?,
    );
    Ok(base)
}

pub(crate) fn files_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Populated session with workspace filesystem browser, editor, and diff routes"
        .clone_into(&mut base.description);
    Ok(base)
}

pub(crate) fn files_readonly_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Read-only session runtime with clean working tree and disabled file editing"
        .clone_into(&mut base.description);
    let path = session_path("/filesystem");
    let primary_id: SessionId = SAMPLE_SESSION_ID.parse().expect("static session id");
    base.routes
        .retain(|route| !(route.method == "POST" && route.path == path));
    base.routes
        .extend(filesystem_routes(&path, primary_id, false, false)?);
    Ok(base)
}

pub(crate) fn files_error_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session whose runtime reports filesystem operations as unavailable"
        .clone_into(&mut base.description);
    let path = session_path("/filesystem");
    let primary_id: SessionId = SAMPLE_SESSION_ID.parse().expect("static session id");
    base.routes
        .retain(|route| !(route.method == "POST" && route.path == path));
    base.routes.push(filesystem_error_route(&path, primary_id)?);
    Ok(base)
}

pub(crate) fn agent_tools_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session with active MCP agent tools, live cross-session grant, spawned JIT child, and audit records"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(
            "/api/v1/catalog/sessions",
            &sessions_catalog_with_agent_child(),
        )?,
    );
    Ok(base)
}

pub(crate) fn replace_route(routes: &mut Vec<Route>, replacement: Route) {
    if let Some(existing) = routes.iter_mut().find(|route| {
        route.method == replacement.method
            && route.path == replacement.path
            && route.body_contains == replacement.body_contains
    }) {
        *existing = replacement;
    } else {
        routes.push(replacement);
    }
}
