//! Extra interactive, mutation, and error routes shared across preview scenarios.

use gatehouse_wire::{HarnessKind, SessionId};
use serde_json::json;

use crate::data::{
    SAMPLE_ASSET_SECRET_ID, SAMPLE_ENV_SECRET_ID, SAMPLE_PREVIEW_ID, SAMPLE_SCRATCH_WORKSPACE_ID,
    SAMPLE_SECOND_PREVIEW_ID, SAMPLE_SECOND_SESSION_ID, SAMPLE_SESSION_ID, SAMPLE_THIRD_SESSION_ID,
    actor_id, checkpoint_files_result, credential_grants, delegation_child_output,
    delegation_run_id, editor_launch, egress_presets, egress_simulate_result, ended_session_detail,
    ended_session_events, ended_session_messages, enrollment_token, filesystem_routes,
    issued_api_token, mcp_servers, network_policies, notification_test_result,
    policy_preview_allowed, policy_preview_prompt, preview_create_response, preview_list_active,
    preview_list_unavailable, refetch_org_standards, refetch_security_audit,
    sample_agent_tool_policy, sample_scratch_workspace, secondary_actor_id,
    session_agent_tool_audit, session_agent_tool_children, session_agent_tool_grants,
    session_agent_tools_view, session_conversation, session_delegations, session_followups,
    session_goal, session_pull_review, session_pulls, session_restored_history,
    session_usage_summary, ssh_host_key_probe_result, switch_preview, terminal_accepted,
    user_preferences, web_push_subscriptions, web_push_test_response, workflow_webhook_secret,
    workspace_git_support, workspaces,
};
use crate::scenarios::{second_session_path, session_path, workflow_webhook_path, workspace_path};
use crate::schema::Route;

/// Routes for the secondary ended session in the populated scenario.
pub(crate) fn second_session_routes() -> Result<Vec<Route>, serde_json::Error> {
    let sample_ws = workspaces(true).into_iter().next();
    let ended_id: SessionId = SAMPLE_SECOND_SESSION_ID
        .parse()
        .expect("static second session id");
    let mut routes = vec![
        Route::get_ok(second_session_path(""), &ended_session_detail())?,
        Route::get_ok(second_session_path("/messages"), &ended_session_messages())?,
        Route::get_ok(second_session_path("/events"), &ended_session_events())?,
        Route::get_ok(
            second_session_path("/conversation"),
            &session_conversation(ended_id, HarnessKind::Codex),
        )?,
        Route::get_ok(
            second_session_path("/restored-history"),
            &session_restored_history(false),
        )?,
        Route::get_ok(
            second_session_path("/delegations"),
            &session_delegations(false),
        )?,
        Route::get_ok(second_session_path("/followups"), &session_followups())?,
        Route::get_ok(second_session_path("/workspace"), &sample_ws)?,
        Route::get_ok(second_session_path("/goal"), &session_goal(false))?,
        Route::get_ok(
            second_session_path("/usage/summary"),
            &session_usage_summary(),
        )?,
        Route::get_ok(
            second_session_path("/agent-tools"),
            &session_agent_tools_view(false),
        )?,
        Route::get_ok(
            second_session_path("/agent-tools/grants"),
            &session_agent_tool_grants(false),
        )?,
        Route::get_ok(
            second_session_path("/agent-tools/children"),
            &session_agent_tool_children(false),
        )?,
        Route::get_ok(
            second_session_path("/agent-tools/audit"),
            &session_agent_tool_audit(false),
        )?,
        Route::get_ok(second_session_path("/git/pulls"), &session_pulls())?,
        Route::get_ok(second_session_path("/preview"), &preview_list_unavailable())?,
    ];
    routes.extend(filesystem_routes(
        &second_session_path("/filesystem"),
        ended_id,
        false,
        false,
    )?);
    Ok(routes)
}

/// Interactive GET/POST/PUT/PATCH routes appended to the `default` populated scenario.
pub(crate) fn interactive_routes() -> Result<Vec<Route>, serde_json::Error> {
    let run = delegation_run_id();
    let scratch_path = format!("/api/v1/workspaces/{SAMPLE_SCRATCH_WORKSPACE_ID}");
    let null_val: Option<serde_json::Value> = None;
    let servers = mcp_servers(true);

    let mut routes = vec![
        Route::post_ok(session_path("/commands"), &terminal_accepted())?,
        Route::post_ok(session_path("/editor"), &editor_launch())?,
        Route::get_ok(session_path("/preview"), &preview_list_active())?,
        Route::post_ok(session_path("/preview"), &preview_create_response())?,
        Route::delete_ok(
            session_path(&format!("/preview/{SAMPLE_PREVIEW_ID}")),
            &null_val,
        )?,
        Route::delete_ok(
            session_path(&format!("/preview/{SAMPLE_SECOND_PREVIEW_ID}")),
            &null_val,
        )?,
        Route::get_ok(session_path("/git/pulls/42"), &session_pull_review())?,
        Route::post_ok(session_path("/git/actions"), &json!({}))?,
        Route::post_ok(
            "/api/v1/notification-destinations/ops-ntfy/test",
            &notification_test_result(),
        )?,
        Route::post_ok(workflow_webhook_path(""), &workflow_webhook_secret())?,
        Route::post_ok(workflow_webhook_path("/rotate"), &workflow_webhook_secret())?,
        Route::delete_ok(workflow_webhook_path(""), &json!({ "disabled": true }))?,
        Route::post_ok("/api/v1/workspaces/clone", &workspaces(true)[0])?,
        Route::get_ok(
            session_path(&format!(
                "/delegations/{run}/children/{SAMPLE_SECOND_SESSION_ID}/output"
            )),
            &delegation_child_output("Codex"),
        )?,
        Route::get_ok(
            session_path(&format!(
                "/delegations/{run}/children/{SAMPLE_THIRD_SESSION_ID}/output"
            )),
            &delegation_child_output("Claude"),
        )?,
        Route::post_ok(session_path("/switch/preview"), &switch_preview())?,
        Route::get_ok(
            session_path("/checkpoints/6/changes"),
            &checkpoint_files_result(),
        )?,
        Route::patch_ok(session_path("/metadata"), &json!({}))?,
        Route::patch_ok(session_path("/agent-tools"), &sample_agent_tool_policy())?,
        Route::post_ok(
            session_path("/agent-tools/grants"),
            &session_agent_tool_grants(true)[0],
        )?,
        Route::delete_ok(
            session_path(&format!("/agent-tools/grants/{SAMPLE_SECOND_SESSION_ID}")),
            &json!({ "revoked": true }),
        )?,
        Route::post_ok(
            session_path("/end"),
            &json!({ "session_id": SAMPLE_SESSION_ID, "status": "ending" }),
        )?,
        Route::get_ok(
            session_path("/end"),
            &json!({ "session_id": SAMPLE_SESSION_ID, "status": "ending" }),
        )?,
        Route::post_ok("/api/v1/browser/logout", &json!({ "ok": true }))?,
        Route::post_ok(
            "/api/v1/browser/push/subscriptions",
            &web_push_subscriptions(true).subscriptions[0],
        )?,
        Route::delete_ok(
            "/api/v1/browser/push/subscriptions/*",
            &json!({ "deleted": true }),
        )?,
        Route::post_ok("/api/v1/browser/push/test", &web_push_test_response())?,
        Route::put_ok("/api/v1/me/preferences", &user_preferences(true))?,
        Route::post_ok("/api/v1/tokens", &issued_api_token())?,
        Route::post_ok(
            format!("/api/v1/users/{}/password", actor_id()),
            &json!({ "requires_login": true }),
        )?,
        Route::post_ok(
            format!("/api/v1/users/{}/password", secondary_actor_id()),
            &json!({ "requires_login": false }),
        )?,
        Route::post_ok("/api/v1/enrollment-tokens", &enrollment_token())?,
        Route::post_ok(
            "/api/v1/network/policies/policy-egress-api/preview",
            &policy_preview_allowed(),
        )?,
        Route::post_ok(
            "/api/v1/network/policies/policy-egress-prompt/preview",
            &policy_preview_prompt(),
        )?,
        Route::get_ok("/api/v1/network/presets", &egress_presets())?,
        Route::post_ok(
            "/api/v1/network/policies/simulate",
            &egress_simulate_result(),
        )?,
        Route::post_ok("/api/v1/network/ssh/probe", &ssh_host_key_probe_result())?,
        Route::post_ok(
            "/api/v1/network/policies/policy-egress-api/rules/from-event",
            &network_policies(true)[0],
        )?,
        Route::post_ok(session_path("/network/quick-rule"), &json!({ "ok": true }))?,
        Route::get_ok(scratch_path.clone(), &Some(sample_scratch_workspace()))?,
        Route::get_ok(format!("{scratch_path}/placement"), &null_val)?,
        Route::get_ok(format!("{scratch_path}/support"), &workspace_git_support())?,
        Route::get_ok(
            format!("/api/v1/credentials/{SAMPLE_ENV_SECRET_ID}/grants"),
            &credential_grants(),
        )?,
        Route::get_ok(
            format!("/api/v1/credentials/{SAMPLE_ASSET_SECRET_ID}/grants"),
            &credential_grants(),
        )?,
        Route::post_ok(
            "/api/v1/skills/org-coding-standards/refetch",
            &refetch_org_standards(),
        )?,
        Route::post_ok(
            "/api/v1/skills/security-audit-skill/refetch",
            &refetch_security_audit(),
        )?,
        Route::post_error(
            "/api/v1/skills/broken-remote-cmd/refetch",
            502,
            "Upstream asset request timed out.",
        ),
    ];
    for server in &servers {
        let base = format!("/api/v1/mcp-servers/{}", server.value.id);
        routes.push(Route::get_ok(base.clone(), server)?);
        routes.push(Route::put_ok(base.clone(), server)?);
        routes.push(Route::delete_ok(base.clone(), &json!({ "deleted": true }))?);
        let mut approved = server.clone();
        approved.revision += 1;
        approved.value.approved = !approved.value.approved;
        routes.push(Route::post_ok(format!("{base}/approve"), &approved)?);
    }
    Ok(routes)
}

/// Protected GET endpoints that fail uniformly in `signed-out` and `error` scenarios.
pub(crate) fn protected_errors(status: u16, message: &str) -> Vec<Route> {
    let dynamic = [
        session_path(""),
        session_path("/events"),
        session_path("/messages"),
        session_path("/conversation"),
        session_path("/checkpoints"),
        session_path("/restored-history"),
        session_path("/delegations"),
        session_path("/followups"),
        session_path("/workspace"),
        session_path("/terminals"),
        session_path("/goal"),
        session_path("/usage"),
        session_path("/usage/summary"),
        session_path("/agent-tools"),
        session_path("/agent-tools/grants"),
        session_path("/agent-tools/children"),
        session_path("/agent-tools/audit"),
        session_path("/git/pulls"),
        session_path("/preview"),
        workspace_path(""),
    ];
    let static_paths = [
        "/api/v1/browser/voice",
        "/api/v1/browser/push/config",
        "/api/v1/browser/push/subscriptions",
        "/api/v1/me/account",
        "/api/v1/me/preferences",
        "/api/v1/me/notifications",
        "/api/v1/notification-destinations",
        "/api/v1/git-connections",
        "/api/v1/me/thread-search",
        "/api/v1/catalog/profiles",
        "/api/v1/catalog/machines",
        "/api/v1/catalog/sessions",
        "/api/v1/catalog/users",
        "/api/v1/workspaces",
        "/api/v1/providers",
        "/api/v1/provider-accounts",
        "/api/v1/secret-sources",
        "/api/v1/credentials",
        "/api/v1/teams",
        "/api/v1/tokens",
        "/api/v1/skills",
        "/api/v1/workflows/enabled",
        "/api/v1/workflows",
        "/api/v1/worker-templates",
        "/api/v1/worker-leases",
        "/api/v1/agent-tools/grants",
        "/api/v1/network/policies",
        "/api/v1/network/tunnels",
        "/api/v1/mcp-servers",
        "/api/v1/ratecards",
        "/api/v1/usage/report",
    ];
    static_paths
        .into_iter()
        .map(|path| Route::get_error(path, status, message))
        .chain(
            dynamic
                .into_iter()
                .map(|path| Route::get_error(path, status, message)),
        )
        .chain(std::iter::once(Route::post_error(
            session_path("/filesystem"),
            status,
            message,
        )))
        .collect()
}
