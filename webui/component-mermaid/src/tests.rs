use std::fmt::Write as _;

use crate::{
    MAX_MERMAID_EDGES, MAX_MERMAID_NODES, MAX_MERMAID_SOURCE_BYTES, RenderError, render_svg,
    render_svg_with_prefix,
};

#[test]
fn renders_flowchart_with_shapes_subgraphs_and_edges() {
    let src = r"
flowchart LR
  subgraph API[Control Plane]
    A([Client]) -->|POST /attachments| B{Validate}
    B -- ok --> C[(Disk Store)]
    B -. invalid .-> D[400 Error]
  end
";
    let svg = render_svg(src).expect("flowchart renders");
    assert!(svg.starts_with("<svg "));
    assert!(svg.contains("Control Plane"));
    assert!(svg.contains("POST /attachments"));
    assert!(svg.contains("Disk Store"));
    assert!(svg.contains("var(--panel"));
    assert!(svg.ends_with("</svg>"));
}

#[test]
fn renders_sequence_diagram() {
    let src = r"
sequenceDiagram
  actor User
  participant GH as Gatehouse
  participant Orch as Orchestrator
  User->>GH: Upload attachment
  Note over GH,Orch: mTLS gRPC pull
  loop 256 KiB chunks
    Orch->>GH: SessionAttachment
    GH-->>Orch: Chunk bytes
  end
";
    let svg = render_svg(src).expect("sequence renders");
    assert!(svg.contains("Gatehouse"));
    assert!(svg.contains("mTLS gRPC pull"));
    assert!(svg.contains("loop [256 KiB chunks]"));
}

#[test]
fn renders_state_class_er_mindmap_and_pie() {
    let state_svg =
        render_svg("stateDiagram-v2\n[*] --> Queued\nQueued --> Ready : uploaded\nReady --> [*]")
            .expect("state renders");
    assert!(state_svg.contains("Queued"));
    assert!(state_svg.contains("uploaded"));

    let class_svg =
        render_svg("classDiagram\nclass Client {\n  +upload()\n}\nClient --> Transport")
            .expect("class renders");
    assert!(class_svg.contains("Client"));
    assert!(class_svg.contains("+upload()"));

    let er_svg =
        render_svg("erDiagram\nSESSION ||--o{ ATTACHMENT : owns\nATTACHMENT {\n  uuid id\n}")
            .expect("er renders");
    assert!(er_svg.contains("SESSION"));
    assert!(er_svg.contains("ATTACHMENT"));
    assert!(er_svg.contains("||"));

    let mind_svg =
        render_svg("mindmap\n  root((Mochiba))\n    Backend\n      Attachments\n    WebUI")
            .expect("mindmap renders");
    assert!(mind_svg.contains("Mochiba"));
    assert!(mind_svg.contains("Attachments"));

    let pie_svg =
        render_svg("pie title Media Mix\n  \"Images\" : 45\n  \"PDF\" : 35\n  \"Code\" : 20")
            .expect("pie renders");
    assert!(pie_svg.contains("Media Mix"));
    assert!(pie_svg.contains("Images (45.0%)"));
}

#[test]
fn xss_escaping_and_unsafe_directive_stripping() {
    let src = r#"
flowchart TD
  A["<script>alert(1)</script><img onerror=alert(2)>"] --> B["<foreignObject>x</foreignObject>"]
  click A "javascript:alert(3)"
"#;
    let svg = render_svg(src).expect("sanitized flowchart renders");
    assert!(!svg.contains("<script"));
    assert!(!svg.contains("<foreignObject"));
    assert!(!svg.contains("javascript:"));
    assert!(!svg.contains("onerror="));
    assert!(!svg.contains("href="));
    assert!(svg.contains("&lt;script&gt;"));
}

#[test]
fn enforces_source_node_and_edge_dos_limits() {
    let huge = "A --> B\n".repeat(MAX_MERMAID_SOURCE_BYTES / 6);
    assert_eq!(
        render_svg(&format!("flowchart TD\n{huge}")),
        Err(RenderError::SourceTooLarge)
    );

    let mut too_many_nodes = String::from("flowchart TD\n");
    for i in 0..=MAX_MERMAID_NODES {
        let _ = writeln!(too_many_nodes, "N{i}[Node {i}]");
    }
    assert_eq!(render_svg(&too_many_nodes), Err(RenderError::TooManyNodes));

    let mut too_many_edges = String::from("flowchart TD\n");
    for i in 0..=MAX_MERMAID_EDGES {
        let from = i % 10;
        let to = (i + 1) % 10;
        let _ = writeln!(too_many_edges, "N{from} --> N{to}");
    }
    assert_eq!(render_svg(&too_many_edges), Err(RenderError::TooManyEdges));

    assert!(matches!(
        render_svg("gantt\n  title Plan\n  section A"),
        Err(RenderError::UnsupportedType(_))
    ));
}

#[test]
fn handles_multibyte_utf8_and_emoji_outside_quotes_in_flowchart() {
    let src = "flowchart TD\n  café --> 🚀\n  A -- naïve — label --> B\n  日本語 -.-> Ω";
    let svg = render_svg(src).expect("multi-byte UTF-8 flowchart renders without panic");
    assert!(svg.contains("café"));
    assert!(svg.contains("🚀"));
    assert!(svg.contains("naïve — label"));
    assert!(svg.contains("日本語"));
    assert!(svg.contains("Ω"));
}

#[test]
fn namespaces_svg_marker_ids_per_diagram_instance() {
    let src = "flowchart LR\n  A --> B\n  B --x C";
    let first = render_svg_with_prefix(src, "m1").expect("first svg");
    let second = render_svg_with_prefix(src, "m2").expect("second svg");
    assert!(first.contains(r#"id="m1-arrow""#));
    assert!(first.contains("url(#m1-arrow)"));
    assert!(first.contains(r#"id="m1-cross""#));
    assert!(!first.contains(r#"id="m2-arrow""#));
    assert!(second.contains(r#"id="m2-arrow""#));
    assert!(second.contains("url(#m2-arrow)"));
}

#[test]
fn streaming_mermaid_source_transitions_from_empty_to_valid_svg() {
    assert_eq!(
        render_svg_with_prefix("flowchart TD", "m9"),
        Err(RenderError::EmptyDiagram)
    );
    let ready = render_svg_with_prefix("flowchart TD\n  A[Start] --> B[Done]", "m9")
        .expect("complete streaming diagram renders");
    assert!(ready.contains("Start"));
    assert!(ready.contains("Done"));
    // Verify MermaidBlock accepts a reactive ReadSignal<String> prop.
    let view_src = include_str!("view.rs");
    assert!(view_src.contains("source: ReadSignal<String>"));
}
