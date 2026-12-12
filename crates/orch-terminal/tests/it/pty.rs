use mochiba_orch_terminal::Terminal;
use orch_runtime::RuntimeIdentity;
use std::time::Duration;
async fn until(terminal: &Terminal, needle: &str) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut output = Vec::new();
        loop {
            output.extend(terminal.read().await.unwrap().expect("PTY closed early"));
            let text = String::from_utf8_lossy(&output);
            if text.contains(needle) {
                return text.into_owned();
            }
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn actual_pty_executes_in_workspace_resizes_and_does_not_inherit_daemon_environment() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let terminal = Terminal::open(root.path(), &home, &RuntimeIdentity::Current, 80, 24).unwrap();
    terminal
        .input(b"stty -echo; printf '\\033[31mPTY\\137READY\\033[0m\\n'; stty size\n")
        .await
        .unwrap();
    let output = until(&terminal, "24 80").await;
    assert!(output.contains("\x1b[31mPTY_READY\x1b[0m"));
    terminal.resize(100, 30).unwrap();
    terminal.input(b"stty size; printf 'SAFE=%s\\n' \"$CARGO_TARGET_DIR\"; printf 'PWD=%s\\n' \"$PWD\"; printf 'HOME=%s\\n' \"$HOME\"; printf '\\104\\117\\116\\105\\n'\n").await.unwrap();
    let output = until(&terminal, "DONE").await;
    assert!(output.contains("30 100"));
    assert!(output.contains("SAFE=\r\n"));
    assert!(output.contains(root.path().to_str().unwrap()));
    assert!(output.contains(home.to_str().unwrap()));
    let (first, concurrent) = tokio::join!(terminal.close(), terminal.close());
    first.unwrap();
    concurrent.unwrap();
    assert!(terminal.input(b"echo should_not_run\n").await.is_err());
}
