use super::Cli;
use clap::Parser;

#[test]
fn production_editor_requires_both_listener_and_browser_origins() {
    let base = [
        "gatehouse",
        "server",
        "run",
        "--database-url-file",
        "/tmp/database",
        "--data-dir",
        "/tmp/server",
        "--bootstrap-actor",
        "fixture",
        "--bootstrap-token-file",
        "/tmp/token",
        "--tls-certificate",
        "/tmp/certificate",
        "--tls-private-key",
        "/tmp/key",
    ];
    assert!(Cli::try_parse_from(base).is_ok());
    for incomplete in [
        vec!["--editor-address", "127.0.0.1:8081"],
        vec!["--editor-origin", "https://editor.example.invalid"],
        vec![
            "--editor-address",
            "127.0.0.1:8081",
            "--editor-origin",
            "https://editor.example.invalid",
        ],
    ] {
        assert!(Cli::try_parse_from(base.into_iter().chain(incomplete)).is_err());
    }
    assert!(
        Cli::try_parse_from(base.into_iter().chain([
            "--editor-address",
            "127.0.0.1:8081",
            "--editor-origin",
            "https://editor.example.invalid",
            "--browser-origin",
            "https://app.example.invalid"
        ]))
        .is_ok()
    );
}

#[test]
fn oidc_ca_file_requires_oidc_issuer() {
    let base = [
        "gatehouse",
        "server",
        "run",
        "--database-url-file",
        "/tmp/database",
        "--data-dir",
        "/tmp/server",
        "--bootstrap-actor",
        "fixture",
        "--bootstrap-token-file",
        "/tmp/token",
        "--tls-certificate",
        "/tmp/certificate",
        "--tls-private-key",
        "/tmp/key",
    ];
    assert!(
        Cli::try_parse_from(base.into_iter().chain(["--oidc-ca-file", "/tmp/ca.pem"])).is_err()
    );
    let parsed = Cli::try_parse_from(base.into_iter().chain([
        "--oidc-issuer",
        "https://id.example.invalid",
        "--oidc-client-id",
        "gatehouse",
        "--oidc-redirect-url",
        "https://gatehouse.example.invalid/api/v1/oidc/callback",
        "--oidc-ca-file",
        "/tmp/ca.pem",
    ]))
    .unwrap();
    let Command::Server {
        command: crate::ServerCommand::Run(args),
    } = parsed.command
    else {
        panic!("expected server run");
    };
    assert_eq!(args.oidc_ca_file.as_deref(), Some("/tmp/ca.pem".as_ref()));
}

#[test]
fn voice_tts_secondary_flags_require_url_and_conversation_mode_defaults_enabled() {
    let base = [
        "gatehouse",
        "server",
        "run",
        "--database-url-file",
        "/tmp/database",
        "--data-dir",
        "/tmp/server",
        "--bootstrap-actor",
        "fixture",
        "--bootstrap-token-file",
        "/tmp/token",
        "--tls-certificate",
        "/tmp/certificate",
        "--tls-private-key",
        "/tmp/key",
    ];
    let default_cli = Cli::try_parse_from(base).unwrap();
    let Command::Server {
        command: crate::ServerCommand::Run(defaults),
    } = default_cli.command
    else {
        panic!("expected server run");
    };
    assert!(defaults.voice.voice_tts_url.is_none());
    assert!(!defaults.voice.voice_tts_allow_loopback);
    assert!(defaults.voice.voice_conversation_mode);

    for incomplete in [
        ["--voice-tts-allow-loopback", "true"],
        ["--voice-tts-allow-loopback", "false"],
        ["--voice-tts-token-file", "/tmp/tts.token"],
        ["--voice-tts-model", "kokoro"],
        ["--voice-tts-default-voice", "af_heart"],
        ["--voice-tts-voices", "af_heart,am_adam"],
        ["--voice-tts-format", "opus"],
    ] {
        assert!(
            Cli::try_parse_from(base.into_iter().chain(incomplete)).is_err(),
            "secondary flag {incomplete:?} without --voice-tts-url must fail"
        );
    }

    let full = Cli::try_parse_from(base.into_iter().chain([
        "--voice-tts-url",
        "http://127.0.0.1:8880/v1/audio/speech",
        "--voice-tts-allow-loopback",
        "true",
        "--voice-tts-token-file",
        "/tmp/tts.token",
        "--voice-tts-model",
        "kokoro",
        "--voice-tts-default-voice",
        "af_heart",
        "--voice-tts-voices",
        "af_heart,am_adam",
        "--voice-tts-format",
        "opus",
        "--voice-conversation-mode",
        "false",
    ]))
    .unwrap();
    let Command::Server {
        command: crate::ServerCommand::Run(args),
    } = full.command
    else {
        panic!("expected server run");
    };
    assert_eq!(
        args.voice.voice_tts_url.as_deref(),
        Some("http://127.0.0.1:8880/v1/audio/speech")
    );
    assert!(args.voice.voice_tts_allow_loopback);
    assert_eq!(
        args.voice.voice_tts_token_file.as_deref(),
        Some("/tmp/tts.token".as_ref())
    );
    assert_eq!(args.voice.voice_tts_model.as_deref(), Some("kokoro"));
    assert_eq!(
        args.voice.voice_tts_default_voice.as_deref(),
        Some("af_heart")
    );
    assert_eq!(
        args.voice.voice_tts_voices.as_deref(),
        Some("af_heart,am_adam")
    );
    assert_eq!(args.voice.voice_tts_format.as_deref(), Some("opus"));
    assert!(!args.voice.voice_conversation_mode);
}

use crate::{Command, OrchestratorArgs, OrchestratorCommand};

fn parse_orchestrator<const N: usize>(args: [&str; N]) -> Result<OrchestratorArgs, clap::Error> {
    let cli = Cli::try_parse_from(
        ["gatehouse", "orchestrator"]
            .into_iter()
            .chain(args.into_iter().skip(1)),
    )?;
    let Command::Orchestrator(args) = cli.command else {
        unreachable!()
    };
    Ok(*args)
}

#[test]
fn run_command_has_a_small_direct_cli() {
    let cli = parse_orchestrator(["gatehouse", "run", "codex", "--prompt", "hello"]);
    assert!(cli.is_ok());
}

#[test]
fn repeated_config_values_do_not_consume_the_subcommand() {
    let cli = parse_orchestrator([
        "gatehouse",
        "--allowed-workspace-root",
        "/workspace",
        "--allowed-workspace-root",
        "/shared",
        "config",
    ])
    .unwrap();

    assert_eq!(
        cli.config.allowed_workspace_roots,
        Some(vec!["/workspace".into(), "/shared".into()])
    );
    assert!(matches!(cli.command, OrchestratorCommand::Config));
}

#[test]
fn identity_directory_selects_complete_daemon_identity_without_override() {
    assert!(
        parse_orchestrator(["gatehouse", "daemon", "--identity-dir", "/private/identity",]).is_ok()
    );
    assert!(
        parse_orchestrator([
            "gatehouse",
            "daemon",
            "--identity-dir",
            "/private/identity",
            "--endpoint",
            "https://other.example",
        ])
        .is_err()
    );
    assert!(
        parse_orchestrator([
            "gatehouse",
            "enroll",
            "--endpoint",
            "https://control.example",
            "--server-ca",
            "/private/ca.pem",
            "--bootstrap-token-file",
            "/private/token",
            "--machine-name",
            "worker-1",
            "--identity-dir",
            "/private/identity",
        ])
        .is_ok()
    );
}

#[test]
fn unified_command_tree_exposes_orchestrator_options() {
    use clap::CommandFactory;
    Cli::command().debug_assert();
    let help = Cli::try_parse_from(["gatehouse", "orchestrator", "daemon", "--help"])
        .err()
        .unwrap();
    assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
    assert!(help.to_string().contains("--identity-dir"));
    assert!(Cli::try_parse_from(["gatehouse", "orchestrator", "--unknown-option"]).is_err());
}

#[test]
fn standalone_defaults_to_full_access_and_preserves_explicit_permissions() {
    for (extra, expected) in [
        (None, gatehouse_wire::ApprovalPolicy::FullAccess),
        (
            Some("on-request"),
            gatehouse_wire::ApprovalPolicy::OnRequest,
        ),
        (
            Some("full-access"),
            gatehouse_wire::ApprovalPolicy::FullAccess,
        ),
    ] {
        let mut args = vec![
            "gatehouse",
            "orchestrator",
            "run",
            "claude",
            "--prompt",
            "hello",
        ];
        if let Some(policy) = extra {
            args.extend(["--approval-policy", policy]);
        }
        let cli = Cli::try_parse_from(args).unwrap();
        let Command::Orchestrator(args) = cli.command else {
            panic!("expected orchestrator")
        };
        let OrchestratorCommand::Run(run) = args.command else {
            panic!("expected run")
        };
        assert_eq!(
            gatehouse_wire::ApprovalPolicy::from(run.approval_policy),
            expected
        );
    }
}
