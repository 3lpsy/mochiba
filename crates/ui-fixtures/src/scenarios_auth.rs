//! Auth, member, and appearance scenarios for full UI state coverage.

use std::collections::BTreeMap;

use gatehouse_wire::SessionId;

use crate::data::{
    BrowserConfig, CLOCK_EPOCH_MS, SAMPLE_SESSION_ID, diverse_followups, edge_filesystem_routes,
    member_api_tokens, member_auth_state, member_my_account, provider_accounts, request_id,
    terminal_exited_output, usage_edge_summary, usage_empty_summary,
};
use crate::scenarios::{populated, session_path};
use crate::scenarios_routes::protected_errors;
use crate::scenarios_variants::{replace_route, signed_out_scenario};
use crate::schema::{Route, Scenario};

pub(crate) fn signed_out_oidc_scenario() -> Result<Scenario, serde_json::Error> {
    signed_out_with_config(
        "Unauthenticated browser session with OIDC sign-in only",
        &BrowserConfig {
            local_login: false,
            oidc: true,
        },
    )
}

pub(crate) fn signed_out_local_scenario() -> Result<Scenario, serde_json::Error> {
    signed_out_with_config(
        "Unauthenticated browser session with local username/password sign-in only",
        &BrowserConfig {
            local_login: true,
            oidc: false,
        },
    )
}

pub(crate) fn signed_out_none_scenario() -> Result<Scenario, serde_json::Error> {
    signed_out_with_config(
        "Unauthenticated browser session with no configured sign-in methods",
        &BrowserConfig {
            local_login: false,
            oidc: false,
        },
    )
}

pub(crate) fn signed_out_config_error_scenario() -> Scenario {
    let mut routes = vec![
        Route::get_error("/api/v1/browser/config", 503, "config service unavailable"),
        Route::get_error("/api/v1/browser/me", 401, "authentication required"),
    ];
    routes.extend(protected_errors(401, "authentication required"));
    Scenario {
        description: "Unauthenticated browser session whose /api/v1/browser/config returns 503"
            .to_owned(),
        cookies: BTreeMap::new(),
        local_storage: BTreeMap::new(),
        clock_epoch_ms: CLOCK_EPOCH_MS,
        routes,
        sse: Vec::new(),
    }
}

pub(crate) fn reauth_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Authenticated workbench whose session expired, triggering the re-authentication modal"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_error("/api/v1/catalog/sessions", 401, "session expired"),
    );
    Ok(base)
}

pub(crate) fn member_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Signed-in non-administrator member with OIDC-only account and scoped API tokens"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/browser/me", &member_auth_state())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/me/account", &member_my_account())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/tokens", &member_api_tokens())?,
    );
    Ok(base)
}

pub(crate) fn imported_theme_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Populated workbench with an imported custom theme palette in local storage"
        .clone_into(&mut base.description);
    base.local_storage.insert(
        "mochiba.appearance".to_owned(),
        r##"{"mode":"dark","colors":{"canvas":"#0b0f14","panel":"#131a22","raised":"#1a232e","border":"#2c3a4b","text":"#e6edf3","muted":"#8b949e","accent":"#38bdf8"}}"##
            .to_owned(),
    );
    Ok(base)
}

fn signed_out_with_config(
    description: &str,
    config: &BrowserConfig,
) -> Result<Scenario, serde_json::Error> {
    let mut base = signed_out_scenario()?;
    description.clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/browser/config", config)?,
    );
    Ok(base)
}

pub(crate) fn files_edge_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Edge filesystem states (truncated changes/diff, conflict save, partial/binary reads) and terminal launch error"
        .clone_into(&mut base.description);
    let path = session_path("/filesystem");
    let primary_id: SessionId = SAMPLE_SESSION_ID.parse().expect("static session id");
    let mut edge = edge_filesystem_routes(&path, primary_id)?;
    edge.append(&mut base.routes);
    base.routes = edge;
    replace_route(
        &mut base.routes,
        Route::post_error(
            session_path("/terminals"),
            503,
            "PTY allocation failed on worker-alpha.",
        ),
    );
    Ok(base)
}

pub(crate) fn usage_edge_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Usage panel with applied ratecard, caveats, basis-points quota, and exited terminal with history gap"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/usage/summary"), &usage_edge_summary())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/terminals"), &vec![request_id()])?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/terminals/*"), &terminal_exited_output())?,
    );
    Ok(base)
}

pub(crate) fn usage_empty_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Session with zero token usage reports, no subscription allowance, and diverse follow-up statuses"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/usage/summary"), &usage_empty_summary())?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/followups"), &diverse_followups())?,
    );
    Ok(base)
}

pub(crate) fn credentials_only_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Workbench with no provider accounts so the runtime-default credential picker is active"
        .clone_into(&mut base.description);
    replace_route(
        &mut base.routes,
        Route::get_ok("/api/v1/provider-accounts", &provider_accounts(false))?,
    );
    Ok(base)
}
