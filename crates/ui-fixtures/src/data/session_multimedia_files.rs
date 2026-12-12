//! Workspace filesystem routes and sample files for the multimedia UI fixture scenario.

use gatehouse_wire::{FilesystemOperation, FilesystemResponse, SessionId};

use crate::data::session_filesystem::{
    dir_entry, file_entry, filesystem_list_record, filesystem_read_record, success_record,
};
use crate::schema::Route;

pub(super) const SAMPLE_README_MD: &str = concat!(
    "# Attachment Pipeline\n\n",
    "Streams up to **50 MiB** files with $O(1)$ WASM memory.\n\n",
    "```mermaid\n",
    "flowchart LR\n",
    "  A([Browser XHR]) -->|POST /attachments| B[Gatehouse Disk]\n",
    "  B -->|mTLS gRPC| C[(Workspace .mochiba-attachments)]\n",
    "```\n"
);

pub(super) const SAMPLE_METRICS_CSV: &str = concat!(
    "stage,chunk_kib,latency_ms,status\n",
    "xhr_upload,256,14,ok\n",
    "disk_hash,256,4,ok\n",
    "grpc_stage,256,11,ok\n"
);

pub(super) const SAMPLE_SCHEMA_JSON: &str = r#"{
  "max_attachments": 100,
  "limits": {
    "image_mib": 10,
    "file_mib": 50,
    "chunk_kib": 256
  },
  "viewers": ["mermaid", "pdf", "json", "csv", "html"]
}"#;

const SAMPLE_PREVIEW_HTML: &str = "<!doctype html><html><body><h1>Sandboxed Preview</h1><p>Zero scripts allowed.</p></body></html>";

pub fn multimedia_filesystem_routes(
    fs_path: &str,
    session: SessionId,
) -> Result<Vec<Route>, serde_json::Error> {
    let root_entries = vec![
        dir_entry("crates"),
        dir_entry("docs"),
        file_entry("README.md", SAMPLE_README_MD.len() as u64, "v2"),
        file_entry("schema.json", SAMPLE_SCHEMA_JSON.len() as u64, "v1"),
        file_entry("metrics.csv", SAMPLE_METRICS_CSV.len() as u64, "v1"),
        file_entry("preview.html", SAMPLE_PREVIEW_HTML.len() as u64, "v1"),
        file_entry("architecture.pdf", 184_320, "v1"),
        file_entry("logo.svg", 4_820, "v1"),
    ];
    let pdf_stat = success_record(
        session,
        "architecture.pdf",
        FilesystemOperation::Stat,
        12,
        FilesystemResponse::Stat {
            entry: file_entry("architecture.pdf", 184_320, "v1"),
        },
    );
    let svg_stat = success_record(
        session,
        "logo.svg",
        FilesystemOperation::Stat,
        13,
        FilesystemResponse::Stat {
            entry: file_entry("logo.svg", 4_820, "v1"),
        },
    );
    Ok(vec![
        Route::post_matching_ok(
            fs_path,
            r#""path":"README.md","operation":{"kind":"read""#,
            &filesystem_read_record(session, "README.md", SAMPLE_README_MD, "v2"),
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""path":"schema.json","operation":{"kind":"read""#,
            &filesystem_read_record(session, "schema.json", SAMPLE_SCHEMA_JSON, "v1"),
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""path":"metrics.csv","operation":{"kind":"read""#,
            &filesystem_read_record(session, "metrics.csv", SAMPLE_METRICS_CSV, "v1"),
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""path":"preview.html","operation":{"kind":"read""#,
            &filesystem_read_record(session, "preview.html", SAMPLE_PREVIEW_HTML, "v1"),
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""path":"architecture.pdf","operation":{"kind":"stat""#,
            &pdf_stat,
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""path":"logo.svg","operation":{"kind":"stat""#,
            &svg_stat,
        )?,
        Route::post_matching_ok(
            fs_path,
            r#""kind":"list""#,
            &filesystem_list_record(session, "", 4, root_entries),
        )?,
    ])
}
