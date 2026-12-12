//! Edge-case filesystem routes (truncated changes/diff, conflict write, partial & binary reads).

use gatehouse_wire::{FilesystemOperation, FilesystemResponse, SessionId};

use crate::data::session_filesystem::{
    FilesystemFailure, FilesystemRecord, changed_file, failed_record,
    filesystem_capabilities_record, success_record,
};
use crate::data::session_filesystem_samples::{SAMPLE_AUTH_DIFF, SAMPLE_CARGO_TOML};
use crate::schema::Route;

/// Builds edge-case filesystem routes for the `files-edge` scenario.
pub fn edge_filesystem_routes(
    path: &str,
    session_id: SessionId,
) -> Result<Vec<Route>, serde_json::Error> {
    let changes = success_record(
        session_id,
        "",
        FilesystemOperation::Changes,
        2,
        FilesystemResponse::ChangedFiles {
            is_repository: true,
            branch: Some("feat-api-transport".to_owned()),
            files: vec![
                changed_file(
                    "crates/apiclient/src/transport.rs",
                    Some("crates/apiclient/src/http.rs"),
                    "R",
                    " ",
                ),
                changed_file("webui/app/src/auth.rs", None, " ", "M"),
                changed_file("docs/legacy.md", None, " ", "D"),
                changed_file("Cargo.toml", None, "U", "U"),
            ],
            is_truncated: true,
        },
    );
    let truncated_diff = success_record(
        session_id,
        "webui/app/src/auth.rs",
        FilesystemOperation::Diff { is_staged: false },
        3,
        FilesystemResponse::Diff {
            patch: SAMPLE_AUTH_DIFF.to_owned(),
            is_truncated: true,
        },
    );
    let partial = read_record(
        session_id,
        "Cargo.toml",
        SAMPLE_CARGO_TOML.as_bytes(),
        "v2",
        false,
        14,
    );
    let binary = read_record(
        session_id,
        "README.md",
        &[0x89, 0x50, 0x4e, 0x47, 0xff, 0xfe, 0x00, 0x01],
        "v1",
        true,
        15,
    );
    let write_conflict = failed_record(
        session_id,
        "webui/app/src/auth.rs",
        FilesystemOperation::Write {
            bytes: b"// edit\n".to_vec(),
            expected_version: "v3".to_owned(),
        },
        FilesystemFailure::Conflict,
    );

    Ok(vec![
        Route::post_matching_ok(
            path,
            r#""kind":"capabilities""#,
            &filesystem_capabilities_record(session_id, true),
        )?,
        Route::post_matching_ok(path, r#""kind":"changes""#, &changes)?,
        Route::post_matching_ok(path, r#""kind":"diff""#, &truncated_diff)?,
        Route::post_matching_ok(
            path,
            r#""path":"Cargo.toml","operation":{"kind":"read""#,
            &partial,
        )?,
        Route::post_matching_ok(
            path,
            r#""path":"README.md","operation":{"kind":"read""#,
            &binary,
        )?,
        Route::post_matching_ok(path, r#""kind":"write""#, &write_conflict)?,
    ])
}

fn read_record(
    session_id: SessionId,
    path: &str,
    bytes: &[u8],
    version: &str,
    is_eof: bool,
    sequence: u64,
) -> FilesystemRecord {
    success_record(
        session_id,
        path,
        FilesystemOperation::Read {
            offset: 0,
            length: 65_536,
        },
        sequence,
        FilesystemResponse::Read {
            bytes: bytes.to_vec(),
            version: version.to_owned(),
            is_eof,
        },
    )
}
