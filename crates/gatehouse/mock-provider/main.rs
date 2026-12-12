//! Credential-free provider CLIs for the integration tests. The file name selects the protocol:
//! `agy`, `claude`, `claude-cli`, `codex` or `opencode`. None of them contacts a provider.

mod agy;
mod claude;
mod claude_cli;
mod codex;
mod common;
mod opencode;

use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    let name = arguments
        .first()
        .and_then(|path| std::path::Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let version = arguments.iter().any(|argument| argument == "--version");
    let result = match (name.as_str(), version) {
        ("agy", false) => agy::run(&arguments[1..]),
        ("claude", true) => common::print_line("2.1.227"),
        ("codex", true) => common::print_line("codex-cli 0.146.1"),
        ("opencode", true) => common::print_line("1.17.7"),
        ("claude", false) => claude::run(),
        ("claude-cli", _) => claude_cli::run(arguments.get(1..).unwrap_or_default()),
        ("codex", false) => codex::run(),
        ("opencode", false) => opencode::run(&arguments),
        _ => Err(format!("unknown mock provider {name:?}").into()),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("mock provider {name}: {error}");
            ExitCode::FAILURE
        }
    }
}
