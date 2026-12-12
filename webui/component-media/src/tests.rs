use serde_json::json;

use crate::{
    DEFAULT_JSON_NODE_BUDGET, HTML_PREVIEW_CSP, HTML_SANDBOX_ATTR, MediaKind, classify_media,
    count_json_nodes, format_bytes, parse_delimited, sanitize_html_srcdoc, with_download_param,
};

#[test]
fn classifies_mime_and_extensions_accurately() {
    assert_eq!(
        classify_media(Some("image/svg+xml"), "diagram.svg"),
        MediaKind::Svg
    );
    assert_eq!(
        classify_media(Some("image/png"), "photo.png"),
        MediaKind::Image
    );
    assert_eq!(
        classify_media(Some("image/gif"), "anim.gif"),
        MediaKind::Image
    );
    assert_eq!(
        classify_media(Some("application/pdf"), "spec.pdf"),
        MediaKind::Pdf
    );
    assert_eq!(
        classify_media(Some("audio/mpeg"), "clip.mp3"),
        MediaKind::Audio
    );
    assert_eq!(
        classify_media(Some("video/mp4"), "demo.mp4"),
        MediaKind::Video
    );
    assert_eq!(classify_media(None, "README.md"), MediaKind::Markdown);
    assert_eq!(classify_media(None, "index.html"), MediaKind::Html);
    assert_eq!(classify_media(None, "config.json"), MediaKind::Json);
    assert_eq!(classify_media(None, "metrics.csv"), MediaKind::Csv);
    assert_eq!(classify_media(None, "table.tsv"), MediaKind::Csv);
    assert_eq!(classify_media(None, "main.rs"), MediaKind::Code);
    assert_eq!(classify_media(None, "archive.tar.gz"), MediaKind::Archive);
    assert_eq!(classify_media(None, "notes.txt"), MediaKind::Text);
    assert_eq!(classify_media(None, "payload.bin"), MediaKind::Binary);
    assert!(MediaKind::Svg.is_image_like());
    assert!(MediaKind::Pdf.is_binary_stream());
    assert!(!MediaKind::Markdown.is_binary_stream());
}

#[test]
fn parses_rfc4180_csv_with_quotes_escapes_and_embedded_newlines() {
    let input =
        "name,note,score\r\n\"Ada, Lovelace\",\"Line 1\n\"\"quoted\"\"\",99\r\nBob,simple,42\r\n";
    let table = parse_delimited(input, ',');
    assert_eq!(table.headers, vec!["name", "note", "score"]);
    assert_eq!(table.column_count, 3);
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][0], "Ada, Lovelace");
    assert_eq!(table.rows[0][1], "Line 1\n\"quoted\"");
    assert_eq!(table.rows[0][2], "99");
    assert_eq!(table.rows[1], vec!["Bob", "simple", "42"]);

    let tsv = parse_delimited("col1\tcol2\nalpha\tbeta\n", '\t');
    assert_eq!(tsv.headers, vec!["col1", "col2"]);
    assert_eq!(tsv.rows, vec![vec!["alpha", "beta"]]);
}

#[test]
fn enforces_json_tree_node_budget() {
    let items: Vec<_> = (0..2_500).map(|i| json!({ "idx": i })).collect();
    let doc = json!({ "items": items });
    let summary = count_json_nodes(&doc, DEFAULT_JSON_NODE_BUDGET);
    assert_eq!(summary.rendered, DEFAULT_JSON_NODE_BUDGET);
    assert!(summary.is_truncated);

    let small = json!({ "ok": true, "list": [1, 2, 3] });
    let small_summary = count_json_nodes(&small, DEFAULT_JSON_NODE_BUDGET);
    assert_eq!(small_summary.rendered, 6);
    assert!(!small_summary.is_truncated);
}

#[test]
fn html_sandbox_and_svg_viewer_safety_invariants() {
    assert_eq!(HTML_SANDBOX_ATTR, "");
    let image_src = include_str!("image.rs");
    assert!(image_src.contains("img {"));
    assert!(!image_src.contains("iframe {"));
    assert!(!image_src.contains("dangerous_inner_html"));

    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2048), "2.0 KiB");
    assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
    assert_eq!(
        with_download_param("/api/v1/sessions/1/attachments/2"),
        "/api/v1/sessions/1/attachments/2?download=1"
    );
    assert_eq!(
        with_download_param("/api/v1/sessions/1/filesystem/content?path=a.pdf"),
        "/api/v1/sessions/1/filesystem/content?path=a.pdf&download=1"
    );
}

#[test]
fn html_srcdoc_enforces_strict_csp_and_strips_attacker_meta_tags() {
    let raw = r#"<!doctype html><html><head><META http-equiv="Content-Security-Policy" content="default-src *"><base href="https://evil.test/"><title>Hi</title></head><body><img src="https://evil.test/px.png"><p>Safe</p></body></html>"#;
    let sanitized = sanitize_html_srcdoc(raw);
    assert!(sanitized.contains(HTML_PREVIEW_CSP));
    assert!(!sanitized.contains("default-src *"));
    assert!(!sanitized.contains("https://evil.test/\">"));
    assert!(sanitized.contains("<p>Safe</p>"));

    let fragment = sanitize_html_srcdoc("<h1>Fragment</h1>");
    assert!(fragment.starts_with(r#"<meta http-equiv="Content-Security-Policy""#));
    assert!(fragment.contains("<h1>Fragment</h1>"));
}
