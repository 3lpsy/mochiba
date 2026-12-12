use super::{super::editor::Context, is_expected};
use thirtyfour::BrowserLogEntry;

fn fixture() -> (Context, String) {
    let c = Context {
        prefix: format!("http://localhost:8081/e/{}/", "a".repeat(64)),
        closed_at: 100,
        workspace: "/tmp/fixture/workspace".into(),
    };
    let root = format!("{}stable-{}/static/", c.prefix, "b".repeat(40));
    (c, root)
}
fn entry(source: &str, message: String, timestamp: i64) -> BrowserLogEntry {
    BrowserLogEntry {
        source: Some(source.into()),
        level: "SEVERE".into(),
        message,
        timestamp,
    }
}
#[test]
fn only_exact_optional_assets_are_expected() {
    let (c, root) = fixture();
    let message = format!(
        "{root}node_modules/vsda/rust/web/vsda.js - Failed to load resource: the server responded with a status of 404 (Not Found)"
    );
    assert!(is_expected(
        &entry("network", message.clone(), 101),
        Some(&c)
    ));
    for changed in [
        message.replace("vsda.js", "extension.js"),
        message.replace("404", "503"),
        message.replace("8081", "8082"),
    ] {
        assert!(!is_expected(&entry("network", changed, 101), Some(&c)));
    }
}
#[test]
fn cancellation_requires_completed_close_and_exact_config() {
    let (c, root) = fixture();
    let message = format!(
        "{root}out/vs/code/browser/workbench/workbench.js 441:10 Unable to read file 'vscode-remote://localhost:8081/tmp/fixture/workspace/.vscode/settings.json' (Canceled: Canceled)"
    );
    assert!(is_expected(
        &entry("console-api", message.clone(), 101),
        Some(&c)
    ));
    assert!(!is_expected(
        &entry("console-api", message.clone(), 99),
        Some(&c)
    ));
    for changed in [
        message.replace("settings.json", "source.ts"),
        message.replace("Canceled: Canceled", "Permission denied"),
    ] {
        assert!(!is_expected(&entry("console-api", changed, 101), Some(&c)));
    }
}
#[test]
fn extension_activation_and_duplicate_errors_remain_failures() {
    let (c, root) = fixture();
    for message in [
        "Activating extension 'vscode.typescript-language-features' failed: Not Found.",
        "Extension `vscode.typescript-language-features` is already registered",
    ] {
        assert!(!is_expected(
            &entry(
                "console-api",
                format!("{root}out/vs/code/browser/workbench/workbench.js 441:10 {message}"),
                101
            ),
            Some(&c)
        ));
    }
    assert!(!is_expected(&entry("console-api", String::new(), 0), None));
}
