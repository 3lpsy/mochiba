//! `body_contains`-matched `POST /api/v1/sessions/{id}/filesystem` routes.

use gatehouse_wire::SessionId;

use crate::data::session_filesystem::{
    dir_entry, file_entry, filesystem_capabilities_record, filesystem_changes_record,
    filesystem_diff_record, filesystem_list_record, filesystem_read_record,
    filesystem_unavailable_record,
};
use crate::data::session_filesystem_samples::{
    SAMPLE_AUTH_DIFF, SAMPLE_AUTH_RS, SAMPLE_CARGO_TOML, SAMPLE_CLIENT_DIFF, SAMPLE_CLIENT_RS,
};
use crate::data::session_git::git_and_write_routes;
use crate::schema::Route;

/// Builds the full `body_contains`-matched filesystem route set for one session.
pub fn filesystem_routes(
    path: &str,
    session_id: SessionId,
    is_writable: bool,
    has_changes: bool,
) -> Result<Vec<Route>, serde_json::Error> {
    let mut routes = vec![
        Route::post_matching_ok(
            path,
            r#""kind":"capabilities""#,
            &filesystem_capabilities_record(session_id, is_writable),
        )?,
        Route::post_matching_ok(
            path,
            r#""kind":"changes""#,
            &filesystem_changes_record(session_id, has_changes),
        )?,
    ];
    routes.extend(git_and_write_routes(path, session_id)?);
    routes.extend(diff_routes(path, session_id)?);
    routes.extend(list_routes(path, session_id)?);
    routes.extend(read_routes(path, session_id)?);
    Ok(routes)
}

/// Builds a catch-all filesystem route returning `unavailable` for error-state previews.
pub fn filesystem_error_route(
    path: &str,
    session_id: SessionId,
) -> Result<Route, serde_json::Error> {
    Route::post_ok(path, &filesystem_unavailable_record(session_id))
}

fn diff_routes(path: &str, session_id: SessionId) -> Result<Vec<Route>, serde_json::Error> {
    Ok(vec![
        Route::post_matching_ok(
            path,
            r#""path":"webui/app/src/auth.rs","operation":{"kind":"diff""#,
            &filesystem_diff_record(session_id, "webui/app/src/auth.rs", false, SAMPLE_AUTH_DIFF),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"crates/apiclient/src/client.rs","operation":{"kind":"diff""#,
            &filesystem_diff_record(
                session_id,
                "crates/apiclient/src/client.rs",
                true,
                SAMPLE_CLIENT_DIFF,
            ),
        )?,
        Route::post_matching_ok(
            path,
            r#""kind":"diff""#,
            &filesystem_diff_record(session_id, "webui/app/src/auth.rs", false, SAMPLE_AUTH_DIFF),
        )?,
    ])
}

fn list_routes(path: &str, session_id: SessionId) -> Result<Vec<Route>, serde_json::Error> {
    let root_entries = vec![
        dir_entry("crates"),
        dir_entry("webui"),
        dir_entry("docs"),
        file_entry("Cargo.toml", SAMPLE_CARGO_TOML.len() as u64, "v2"),
        file_entry("README.md", 4_912, "v1"),
        file_entry("justfile", 9_481, "v3"),
    ];
    let crates_entries = vec![
        dir_entry("apiclient"),
        dir_entry("server"),
        dir_entry("wire"),
    ];
    let apiclient_entries = vec![dir_entry("src"), file_entry("Cargo.toml", 612, "v1")];
    let apiclient_src_entries = vec![
        file_entry("client.rs", SAMPLE_CLIENT_RS.len() as u64, "v4"),
        file_entry("lib.rs", 284, "v1"),
        file_entry("retry.rs", 1_190, "v2"),
    ];

    Ok(vec![
        Route::post_matching_ok(
            path,
            r#""path":"crates/apiclient/src","operation":{"kind":"list""#,
            &filesystem_list_record(session_id, "crates/apiclient/src", 7, apiclient_src_entries),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"crates/apiclient","operation":{"kind":"list""#,
            &filesystem_list_record(session_id, "crates/apiclient", 6, apiclient_entries),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"crates","operation":{"kind":"list""#,
            &filesystem_list_record(session_id, "crates", 5, crates_entries),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"docs","operation":{"kind":"list""#,
            &filesystem_list_record(session_id, "docs", 8, Vec::new()),
        )?,
        Route::post_matching_ok(
            path,
            r#""kind":"list""#,
            &filesystem_list_record(session_id, "", 4, root_entries),
        )?,
    ])
}

fn read_routes(path: &str, session_id: SessionId) -> Result<Vec<Route>, serde_json::Error> {
    Ok(vec![
        Route::post_matching_ok(
            path,
            r#""path":"crates/apiclient/src/client.rs","operation":{"kind":"read""#,
            &filesystem_read_record(
                session_id,
                "crates/apiclient/src/client.rs",
                SAMPLE_CLIENT_RS,
                "v4",
            ),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"webui/app/src/auth.rs","operation":{"kind":"read""#,
            &filesystem_read_record(session_id, "webui/app/src/auth.rs", SAMPLE_AUTH_RS, "v3"),
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"Cargo.toml","operation":{"kind":"read""#,
            &filesystem_read_record(session_id, "Cargo.toml", SAMPLE_CARGO_TOML, "v2"),
        )?,
        Route::post_matching_ok(
            path,
            r#""kind":"read""#,
            &filesystem_read_record(
                session_id,
                "crates/apiclient/src/client.rs",
                SAMPLE_CLIENT_RS,
                "v4",
            ),
        )?,
    ])
}
