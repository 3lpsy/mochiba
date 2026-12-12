//! Git and write filesystem routes for `POST /api/v1/sessions/{id}/filesystem`.

use gatehouse_wire::{
    FilesystemOperation, FilesystemResponse, GitCommit, GitFileStat, GitOperation, GitRange,
    GitResult, SessionId,
};

use crate::data::session_filesystem::{FilesystemRecord, file_entry, success_record};
use crate::data::session_filesystem_samples::SAMPLE_AUTH_DIFF;
use crate::schema::Route;

const SAMPLE_HEAD_OID: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const SAMPLE_PARENT_OID: &str = "b2c3d4e5f60718293a4b5c6d7e8f901234567890";

/// Builds `body_contains`-matched git, create, and write filesystem routes.
pub fn git_and_write_routes(
    endpoint: &str,
    session_id: SessionId,
) -> Result<Vec<Route>, serde_json::Error> {
    let head = git_record(
        session_id,
        "",
        GitOperation::Head,
        GitResult::Head {
            head: SAMPLE_HEAD_OID.to_owned(),
            branch: Some("feat-api-transport".to_owned()),
            index: SAMPLE_PARENT_OID.to_owned(),
        },
    );
    let history = git_record(
        session_id,
        "",
        GitOperation::History,
        GitResult::History {
            commits: vec![
                GitCommit {
                    id: SAMPLE_HEAD_OID.to_owned(),
                    subject: "Align browser API transport and preview fixtures".to_owned(),
                },
                GitCommit {
                    id: SAMPLE_PARENT_OID.to_owned(),
                    subject: "Extract shared ApiClient trait".to_owned(),
                },
            ],
        },
    );
    let files = git_record(
        session_id,
        "",
        GitOperation::Files {
            range: GitRange::Commit {
                id: SAMPLE_HEAD_OID.to_owned(),
            },
        },
        checkpoint_files_result(),
    );
    let diff_patch = git_record(
        session_id,
        "webui/app/src/auth.rs",
        GitOperation::Patch {
            range: GitRange::Commit {
                id: SAMPLE_HEAD_OID.to_owned(),
            },
        },
        checkpoint_patch_result(),
    );
    let updated = git_record(
        session_id,
        "webui/app/src/auth.rs",
        GitOperation::Stage,
        GitResult::Updated,
    );
    let committed = git_record(
        session_id,
        "",
        GitOperation::Commit {
            head: SAMPLE_HEAD_OID.to_owned(),
            index: SAMPLE_PARENT_OID.to_owned(),
            message: "Align browser API transport".to_owned(),
        },
        GitResult::Updated,
    );
    let created = success_record(
        session_id,
        "notes.md",
        FilesystemOperation::Create {
            bytes: b"# Notes\n".to_vec(),
        },
        12,
        FilesystemResponse::Created {
            entry: file_entry("notes.md", 8, "v1"),
        },
    );
    let written = success_record(
        session_id,
        "webui/app/src/auth.rs",
        FilesystemOperation::Write {
            bytes: b"// updated\n".to_vec(),
            expected_version: "v3".to_owned(),
        },
        13,
        FilesystemResponse::Written {
            entry: file_entry("webui/app/src/auth.rs", 11, "v4"),
        },
    );

    Ok(vec![
        Route::post_matching_ok(endpoint, r#""kind":"head""#, &head)?,
        Route::post_matching_ok(endpoint, r#""kind":"history""#, &history)?,
        Route::post_matching_ok(endpoint, r#""kind":"files""#, &files)?,
        Route::post_matching_ok(endpoint, r#""kind":"patch""#, &diff_patch)?,
        Route::post_matching_ok(endpoint, r#""kind":"stage""#, &updated)?,
        Route::post_matching_ok(endpoint, r#""kind":"unstage""#, &updated)?,
        Route::post_matching_ok(endpoint, r#""kind":"commit""#, &committed)?,
        Route::post_matching_ok(endpoint, r#""kind":"create""#, &created)?,
        Route::post_matching_ok(endpoint, r#""kind":"write""#, &written)?,
    ])
}

/// Checkpoint changed files result for `GET /api/v1/sessions/{id}/checkpoints/{seq}/changes`.
pub fn checkpoint_files_result() -> GitResult {
    GitResult::Files {
        paths: vec![
            "webui/app/src/auth.rs".to_owned(),
            "crates/apiclient/src/client.rs".to_owned(),
        ],
        is_truncated: false,
        stats: vec![
            GitFileStat {
                path: "webui/app/src/auth.rs".to_owned(),
                added: 10,
                removed: 4,
                is_binary: false,
            },
            GitFileStat {
                path: "crates/apiclient/src/client.rs".to_owned(),
                added: 8,
                removed: 2,
                is_binary: false,
            },
        ],
    }
}

/// Checkpoint patch result for `GET /api/v1/sessions/{id}/checkpoints/{seq}/changes?path=...`.
pub fn checkpoint_patch_result() -> GitResult {
    GitResult::Patch {
        patch: SAMPLE_AUTH_DIFF.to_owned(),
        is_truncated: false,
    }
}

fn git_record(
    session_id: SessionId,
    path: &str,
    operation: GitOperation,
    result: GitResult,
) -> FilesystemRecord {
    success_record(
        session_id,
        path,
        FilesystemOperation::Git { operation },
        11,
        FilesystemResponse::Git { result },
    )
}
