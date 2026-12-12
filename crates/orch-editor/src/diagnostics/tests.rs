#[test]
fn diagnostic_never_exposes_output_or_capabilities() {
    assert_eq!(
        super::classify("Cannot find module secret-token /private/credentials"),
        Some("missing_node_dependency")
    );
    assert_eq!(super::classify("https://editor/e/secret/"), None);
}
