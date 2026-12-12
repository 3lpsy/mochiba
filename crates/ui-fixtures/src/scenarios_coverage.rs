//! Session lifecycle, rich transcript, and setup-attention scenarios.

use crate::data::{
    SAMPLE_SESSION_ID, http_notification_settings, machines_catalog,
    machines_catalog_without_pty_or_isolation, multi_child_conversation,
    multimedia_filesystem_routes, multiple_provider_accounts, paused_session_goal,
    preview_list_unavailable, profiles_catalog, sample_scratch_workspace, session_checkpoints_at,
    session_failed_detail, session_multimedia_attachments, session_multimedia_events,
    session_multimedia_messages, session_rich_events, session_rich_messages,
    session_starting_detail, sessions_catalog_ending, sessions_catalog_with_ready_target,
    transitioning_conversation, unavailable_default_preferences, voice_capabilities_server,
    worker_templates,
};
use crate::scenarios::{populated, session_path};
use crate::scenarios_variants::{approval_scenario, replace_route};
use crate::schema::{Route, Scenario};

pub(crate) fn session_rich_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session with multi-input turn, rejected message, rich markdown, plan card, failed tool, previous agents, and paused goal"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(
            "/api/v1/catalog/sessions",
            &sessions_catalog_with_ready_target(),
        )?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/messages"), &session_rich_messages())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &session_rich_events())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/checkpoints"), &session_checkpoints_at(9))?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/conversation"), &multi_child_conversation())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/goal"), &paused_session_goal())?,
    );
    replace_route(
        &mut base.routes,
        Route::patch_error(
            session_path("/metadata"),
            409,
            "Session metadata was modified concurrently.",
        ),
    );
    replace_route(
        &mut base.routes,
        Route::post_error(
            "/api/v1/browser/logout",
            500,
            "Could not clear browser session.",
        ),
    );
    replace_route(
        &mut base.routes,
        Route::post_error(
            session_path("/editor"),
            503,
            "Workspace IDE backend is not configured on worker-alpha.",
        ),
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/preview"), &preview_list_unavailable())?,
    );
    replace_route(
        &mut base.routes,
        Route::post_error(
            session_path("/preview"),
            503,
            "Browser preview is unavailable on worker-alpha.",
        ),
    );
    Ok(base)
}

pub(crate) fn session_starting_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session waiting for its agent runtime to start".clone_into(&mut base.description);
    let empty_events: Vec<serde_json::Value> = Vec::new();
    let empty_messages = serde_json::json!({ "items": [], "next": null });
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path(""), &session_starting_detail())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &empty_events)?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/messages"), &empty_messages)?,
    );
    Ok(base)
}

pub(crate) fn session_failed_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session whose agent runtime failed during startup".clone_into(&mut base.description);
    let empty_events: Vec<serde_json::Value> = Vec::new();
    let empty_messages = serde_json::json!({ "items": [], "next": null });
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path(""), &session_failed_detail())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &empty_events)?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/messages"), &empty_messages)?,
    );
    Ok(base)
}

pub(crate) fn session_ending_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Sessions in ending and retry-required shutdown states with a scratch workspace"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/catalog/sessions", &sessions_catalog_ending())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(
            session_path("/workspace"),
            &Some(sample_scratch_workspace()),
        )?,
    );
    Ok(base)
}

pub(crate) fn session_switching_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session in agent-switch recovery state with workspace header error"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/conversation"), &transitioning_conversation())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_error(
            session_path("/workspace"),
            503,
            "workspace registry temporarily unavailable",
        ),
    );
    Ok(base)
}

pub(crate) fn approval_error_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = approval_scenario()?;
    "Approval prompt whose command submission returns 503".clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::post_error(
            session_path("/commands"),
            503,
            "Orchestrator unreachable; approval could not be delivered.",
        ),
    );
    Ok(base)
}

pub(crate) fn setup_attention_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Workbench with unavailable default profile, no runtimes, multiple accounts, HTTP notifications, server voice, and disabled workflows"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/me/preferences", &unavailable_default_preferences())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/me/notifications", &http_notification_settings())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/catalog/machines", &machines_catalog(false))?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/worker-templates", &worker_templates(false))?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/provider-accounts", &multiple_provider_accounts())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/browser/voice", &voice_capabilities_server())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/workflows/enabled", &false)?,
    );
    Ok(base)
}

pub(crate) fn session_multimedia_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session with rich Markdown, Mermaid diagram, MathML, typed message attachments, and multimedia workspace viewers"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/messages"), &session_multimedia_messages())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &session_multimedia_events())?,
    );
    base.routes.push(Route::get_ok(
        session_path("/attachments"),
        &serde_json::json!({ "items": session_multimedia_attachments() }),
    )?);
    let primary_id = SAMPLE_SESSION_ID
        .parse::<gatehouse_wire::SessionId>()
        .expect("static session id");
    let fs_path = session_path("/filesystem");
    let mut extra_fs = multimedia_filesystem_routes(&fs_path, primary_id)?;
    // Prepend specialized multimedia workspace routes ahead of default catch-all read/list routes.
    extra_fs.append(&mut base.routes);
    base.routes = extra_fs;
    Ok(base)
}

pub(crate) fn terminal_unsupported_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session on an orchestrator without Pty or verified NetworkIsolation capabilities"
        .clone_into(&mut base.description);
    let mut profiles = profiles_catalog(true);
    for profile in &mut profiles.items {
        profile
            .value
            .runtime
            .required
            .insert(gatehouse_wire::RuntimeCapability::NetworkIsolation);
    }
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/catalog/profiles", &profiles)?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(
            "/api/v1/catalog/machines",
            &machines_catalog_without_pty_or_isolation(),
        )?,
    );
    replace_route(
        &mut base.routes,
        Route::post_error(
            session_path("/terminals"),
            501,
            "Terminal unavailable on this runtime.",
        ),
    );
    Ok(base)
}
