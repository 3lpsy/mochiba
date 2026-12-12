use std::collections::BTreeSet;

use serde_json::json;

use crate::{
    ActorId, AssetKind, AssetPlacement, EnsureValid, ExecutionTarget, HarnessEvent, HarnessKind,
    HarnessOptions, ProfileId, ResolvedAsset, SessionAction, SessionId, StartSessionRequest,
};

#[test]
fn identifiers_round_trip_as_strings() {
    let id = SessionId::new();
    let encoded = serde_json::to_string(&id).unwrap();
    let decoded: SessionId = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, id);
}

#[test]
fn non_v7_identifiers_fail_structural_validation() {
    let actor: ActorId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    assert!(actor.ensure_valid().is_err());
}

#[test]
fn asset_rejects_traversal_and_digest_tampering() {
    let mut asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "../AGENTS.md",
        b"safe".to_vec(),
    );
    asset.sha256 = "0".repeat(64);
    let error = asset.ensure_valid().unwrap_err();
    let codes: Vec<_> = error
        .violations()
        .iter()
        .map(|violation| violation.code.as_str())
        .collect();
    assert!(codes.contains(&"path_traversal"));
    assert!(codes.contains(&"digest_mismatch"));
}

#[test]
fn plugins_are_fail_closed_until_approved() {
    let asset = ResolvedAsset::new(
        AssetKind::Plugin,
        AssetPlacement::Home,
        "plugins/reviewed",
        b"plugin".to_vec(),
    );
    assert!(asset.ensure_valid().is_err());
    assert!(asset.approved().ensure_valid().is_ok());
}

#[test]
fn docker_image_must_be_digest_pinned() {
    let target = ExecutionTarget::Docker {
        image: "example/gatehouse:latest".to_owned(),
        uid: 1000,
        gid: 1000,
    };
    assert!(target.ensure_valid().is_err());
}

#[test]
fn kubernetes_target_requires_digest_pinned_image_and_non_root_identity() {
    let pinned = format!("registry.example.invalid/agent@sha256:{}", "a".repeat(64));
    let valid = ExecutionTarget::Kubernetes {
        image: pinned.clone(),
        uid: 10_001,
        gid: 10_001,
    };
    assert_eq!(valid.grant_name(), "kubernetes");
    assert!(!valid.is_worker_identity());
    assert!(!valid.is_guest_or_local_process());
    valid.ensure_valid().unwrap();

    for invalid in [
        ExecutionTarget::Kubernetes {
            image: "registry.example.invalid/agent:latest".to_owned(),
            uid: 10_001,
            gid: 10_001,
        },
        ExecutionTarget::Kubernetes {
            image: pinned.clone(),
            uid: 0,
            gid: 10_001,
        },
        ExecutionTarget::Kubernetes {
            image: pinned,
            uid: 10_001,
            gid: 0,
        },
    ] {
        assert!(invalid.ensure_valid().is_err());
    }
}

#[test]
fn docker_image_rejects_cli_option_and_uppercase_digest_forms() {
    for image in [
        format!("--privileged@sha256:{}", "a".repeat(64)),
        format!("agent@sha256:{}", "A".repeat(64)),
    ] {
        let target = ExecutionTarget::Docker {
            image,
            uid: 1_000,
            gid: 1_000,
        };
        assert!(target.ensure_valid().is_err());
    }
}

#[test]
fn start_request_recursively_validates_assets() {
    let request = StartSessionRequest {
        session_id: SessionId::new(),
        owner_id: ActorId::new(),
        profile_id: ProfileId::new(),
        harness: HarnessKind::Codex,
        workspace: "/workspace".to_owned(),
        execution: ExecutionTarget::Local {
            identity: crate::SessionIdentity::Daemon,
        },
        options: HarnessOptions::default(),
        assets: vec![ResolvedAsset::new(
            AssetKind::Instruction,
            AssetPlacement::Workspace,
            "../escape",
            Vec::new(),
        )],
        allowed_actions: BTreeSet::from([SessionAction::Start]),
    };
    let error = request.ensure_valid().unwrap_err();
    assert!(
        error
            .violations()
            .iter()
            .any(|violation| violation.field.starts_with("assets[0]."))
    );
}

#[test]
fn oversized_opaque_provider_events_are_rejected() {
    let event = HarnessEvent::Opaque {
        provider_type: "future/event".to_owned(),
        payload: json!({ "body": "x".repeat(1_048_576) }),
    };
    assert!(event.ensure_valid().is_err());
}

#[test]
fn usage_unknown_counters_round_trip_without_becoming_zero() {
    let observation = crate::UsageObservation {
        source: crate::UsageSource::Endpoint,
        scope_id: "request-1".into(),
        epoch: "boot-1".into(),
        mode: crate::CounterMode::Delta,
        is_final: true,
        tokens: crate::TokenCounts {
            input: Some(0),
            ..Default::default()
        },
    };
    observation.ensure_valid().unwrap();
    let decoded: crate::UsageObservation =
        serde_json::from_str(&serde_json::to_string(&observation).unwrap()).unwrap();
    assert_eq!(decoded.tokens.input, Some(0));
    assert_eq!(decoded.tokens.output, None);
    let invalid = crate::UsageObservation {
        tokens: crate::TokenCounts {
            input: Some(2),
            cache_read: Some(3),
            is_cache_included_in_input: true,
            ..Default::default()
        },
        ..observation
    };
    assert!(invalid.ensure_valid().is_err());
}

#[test]
fn streamed_text_preserves_whitespace_without_relaxing_bounds() {
    for text in ["", " ", "\n\t"] {
        for event in [
            crate::HarnessEvent::TextDelta {
                turn_id: crate::TurnId::new(),
                text: text.into(),
            },
            crate::HarnessEvent::ReasoningDelta {
                turn_id: crate::TurnId::new(),
                text: text.into(),
            },
        ] {
            assert!(crate::EnsureValid::ensure_valid(&event).is_ok());
        }
    }
    let invalid = crate::HarnessEvent::TextDelta {
        turn_id: crate::TurnId::new(),
        text: "\0".into(),
    };
    assert!(crate::EnsureValid::ensure_valid(&invalid).is_err());
}

fn synthetic_cert_pem() -> String {
    use base64::Engine;
    let body = vec![0x01u8; 32];
    let mut der = vec![0x30, u8::try_from(body.len()).unwrap()];
    der.extend_from_slice(&body);
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN CERTIFICATE-----\n{encoded}\n-----END CERTIFICATE-----\n")
}

fn synthetic_known_hosts() -> String {
    use base64::Engine;
    let blob = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
    format!("git.example.invalid ssh-ed25519 {blob}\n")
}

#[test]
fn workspace_git_origin_validates_https_and_ssh_safely() {
    assert_eq!(
        crate::workspace_git_origin("https://GIT.Example.Invalid", true).unwrap(),
        "https://git.example.invalid:443"
    );
    assert_eq!(
        crate::workspace_git_origin("ssh://GIT.Example.Invalid", true).unwrap(),
        "ssh://git.example.invalid:22"
    );
    assert_eq!(
        crate::workspace_git_origin("ssh://git.example.invalid:2222/", true).unwrap(),
        "ssh://git.example.invalid:2222"
    );
    assert_eq!(
        crate::workspace_git_origin("ssh://git@git.example.invalid/team/repo.git", false).unwrap(),
        "ssh://git.example.invalid:22"
    );
    assert_eq!(
        crate::workspace_git_origin("ssh://git@[2001:db8::1]:2222/team/repo.git", false).unwrap(),
        "ssh://[2001:db8::1]:2222"
    );
    for invalid_origin in [
        "http://git.example.invalid",
        "file:///tmp/repo",
        "ssh://git@git.example.invalid",
        "ssh://git.example.invalid/team/repo.git",
        "ssh://-oProxyCommand=evil",
        "ssh://git.example.invalid:0",
        "ssh://git.example.invalid ",
        "ssh://git.example.invalid\n",
        "https://user@git.example.invalid",
        "https://git.example.invalid?a=1",
    ] {
        assert!(
            crate::workspace_git_origin(invalid_origin, true).is_err(),
            "origin should fail: {invalid_origin:?}"
        );
    }
    for invalid_repo in [
        "ssh://git.example.invalid",
        "ssh://git.example.invalid/",
        "ssh://-evil@git.example.invalid/team/repo.git",
        "ssh://git:secret@git.example.invalid/team/repo.git",
        "ssh://-oProxyCommand=id/team/repo.git",
        "ssh://git@git.example.invalid:0/team/repo.git",
        "ssh://git@git.example.invalid/team/repo.git?x=1",
        "https://token@git.example.invalid/team/repo.git",
    ] {
        assert!(
            crate::workspace_git_origin(invalid_repo, false).is_err(),
            "repo should fail: {invalid_repo:?}"
        );
    }
}

#[test]
fn ssh_known_hosts_and_ca_pem_enforce_bounds_and_format() {
    use base64::Engine;
    let known = synthetic_known_hosts();
    crate::ensure_ssh_known_hosts(&known).unwrap();
    let blob = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
    let bracketed = format!("# comment\n[git.example.invalid]:2222 ssh-ed25519 {blob} deploy\n");
    crate::ensure_ssh_known_hosts(&bracketed).unwrap();
    let hashed = format!("|1|c2FsdA==|ZGlnZXN0 ssh-ed25519 {blob}\n");
    crate::ensure_ssh_known_hosts(&hashed).unwrap();
    for bad in [
        "",
        "# only comment\n",
        &format!("* ssh-ed25519 {blob}"),
        &format!("*.example.invalid ssh-ed25519 {blob}"),
        &format!("@cert-authority git.example.invalid ssh-ed25519 {blob}"),
        &format!("-oProxyCommand=id ssh-ed25519 {blob}"),
        &format!("git.example.invalid ssh-dss {blob}"),
        "git.example.invalid ssh-ed25519 not!base64!key!data!",
        &format!("git.example.invalid ssh-ed25519 {blob}\0"),
    ] {
        assert!(crate::ensure_ssh_known_hosts(bad).is_err(), "{bad:?}");
    }

    let cert = synthetic_cert_pem();
    crate::ensure_ca_pem(&cert).unwrap();
    for bad in [
        "",
        &format!(
            "-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n",
            label = "PRIVATE KEY"
        ),
        "-----BEGIN CERTIFICATE-----\nnot-base64!!\n-----END CERTIFICATE-----\n",
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        &format!("{cert}extra trailing text\n"),
        &cert.repeat(17),
    ] {
        assert!(crate::ensure_ca_pem(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn workspace_git_source_matches_trust_fields_to_scheme() {
    let ssh = crate::WorkspaceGitSource {
        worktree: None,
        credential: None,
        repository: "ssh://git@git.example.invalid/team/repo.git".into(),
        reference: "main".into(),
        expected_commit: None,
        ssh_known_hosts: Some(synthetic_known_hosts()),
        ca_pem: None,
        artifact: None,
    };
    ssh.ensure_valid().unwrap();
    let mut mismatched = ssh.clone();
    mismatched.ca_pem = Some(synthetic_cert_pem());
    assert!(mismatched.ensure_valid().is_err());

    let https = crate::WorkspaceGitSource {
        repository: "https://git.example.invalid/team/repo.git".into(),
        ssh_known_hosts: None,
        ca_pem: Some(synthetic_cert_pem()),
        ..ssh
    };
    https.ensure_valid().unwrap();
    let mut bad_https = https;
    bad_https.ssh_known_hosts = Some(synthetic_known_hosts());
    assert!(bad_https.ensure_valid().is_err());
}

#[test]
fn network_policy_backwards_compatibility_and_round_trip() {
    let legacy_policy: crate::NetworkPolicy = serde_json::from_value(json!({
        "id": "egress",
        "revision": 3,
        "allow": [],
        "deny": []
    }))
    .unwrap();
    assert_eq!(legacy_policy.mode, crate::NetworkPolicyMode::DefaultDeny);
    assert_eq!(legacy_policy.tls, crate::TlsInspection::Passthrough);

    let legacy_def: crate::NetworkPolicyDefinition = serde_json::from_value(json!({
        "id": "egress",
        "label": "Default egress",
        "enabled": true,
        "allow": [],
        "deny": []
    }))
    .unwrap();
    assert_eq!(legacy_def.mode, crate::NetworkPolicyMode::DefaultDeny);
    assert_eq!(legacy_def.tls, crate::TlsInspection::Passthrough);

    for mode in [
        crate::NetworkPolicyMode::DefaultDeny,
        crate::NetworkPolicyMode::DefaultAllow,
        crate::NetworkPolicyMode::Prompt,
    ] {
        let mut def = legacy_def.clone();
        def.mode = mode;
        def.tls = crate::TlsInspection::Intercept;
        let resolved = def.resolve(4);
        assert_eq!(resolved.mode, mode);
        assert_eq!(resolved.tls, crate::TlsInspection::Intercept);
        let encoded = serde_json::to_string(&resolved).unwrap();
        let decoded: crate::NetworkPolicy = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, resolved);
    }

    assert!(crate::ServiceProtocol::Tcp < crate::ServiceProtocol::Http);
    assert!(crate::ServiceProtocol::Http < crate::ServiceProtocol::Https);
}

#[test]
#[allow(clippy::too_many_lines)]
fn session_network_config_and_prompt_events_validate_bounds() {
    let policy = crate::NetworkPolicy {
        id: "prompt-egress".into(),
        revision: 2,
        mode: crate::NetworkPolicyMode::Prompt,
        tls: crate::TlsInspection::Passthrough,
        allow: vec![],
        deny: vec![],
        rules: vec![],
        placement: crate::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: crate::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    };
    let valid_config = crate::SessionNetworkConfig {
        policy: policy.clone(),
        policy_label: Some("Prompted egress".into()),
        grants: vec![],
        prompt_timeout_seconds: Some(60),
        placement: crate::EgressPlacement::Auto,
        gatehouse_session_ca_pem: None,
        egress_bindings: vec![],
    };
    valid_config.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&valid_config).unwrap();
    assert_eq!(
        serde_json::from_str::<crate::SessionNetworkConfig>(&encoded).unwrap(),
        valid_config
    );

    for bad_timeout in [0, 4, 301] {
        let mut cfg = valid_config.clone();
        cfg.prompt_timeout_seconds = Some(bad_timeout);
        assert!(cfg.ensure_valid().is_err());
    }
    let mut bad_grant_cfg = valid_config.clone();
    bad_grant_cfg.grants.push(crate::ServiceGrant {
        id: "g1".into(),
        owner_id: ActorId::new(),
        session_id: SessionId::new(),
        policy_id: "other".into(),
        policy_revision: 2,
        host: "api.example.com".into(),
        port: 443,
        protocol: crate::ServiceProtocol::Https,
        route: crate::TunnelRoute::Orchestrator,
        expires_at_unix_ms: 1000,
    });
    assert!(bad_grant_cfg.ensure_valid().is_err());

    let mut too_many_grants = valid_config;
    for i in 0..65 {
        too_many_grants.grants.push(crate::ServiceGrant {
            id: format!("g{i}"),
            owner_id: ActorId::new(),
            session_id: SessionId::new(),
            policy_id: "prompt-egress".into(),
            policy_revision: 2,
            host: "api.example.com".into(),
            port: 443,
            protocol: crate::ServiceProtocol::Https,
            route: crate::TunnelRoute::Orchestrator,
            expires_at_unix_ms: 1000,
        });
    }
    assert!(too_many_grants.ensure_valid().is_err());

    let request_id = crate::RequestId::new();
    let turn_id = Some(crate::TurnId::new());
    let requested = HarnessEvent::NetworkPromptRequested {
        request_id,
        turn_id,
        host: "registry.npmjs.org".into(),
        port: 443,
        protocol: crate::ServiceProtocol::Https,
        resolved_addresses: vec!["104.16.25.34".into()],
        policy_id: "prompt-egress".into(),
        policy_revision: 2,
        policy_label: Some("Prompted egress".into()),
        expires_at_unix_ms: 99_999,
        method: Some("POST".into()),
        path: Some("/v1/messages".into()),
        git_host_alias: None,
    };
    requested.ensure_valid().unwrap();
    let encoded_req = serde_json::to_string(&requested).unwrap();
    assert_eq!(
        serde_json::from_str::<HarnessEvent>(&encoded_req).unwrap(),
        requested
    );

    let resolved = HarnessEvent::NetworkPromptResolved {
        request_id,
        turn_id,
        host: "registry.npmjs.org".into(),
        port: 443,
        protocol: crate::ServiceProtocol::Https,
        decision: crate::NetworkPromptOutcome::AllowSession,
    };
    resolved.ensure_valid().unwrap();
    let resolved_json = serde_json::to_string(&resolved).unwrap();
    assert_eq!(
        serde_json::from_str::<HarnessEvent>(&resolved_json).unwrap(),
        resolved
    );

    for bad_event in [
        HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            host: "registry.npmjs.org".into(),
            port: 0,
            protocol: crate::ServiceProtocol::Https,
            resolved_addresses: vec!["104.16.25.34".into()],
            policy_id: "prompt-egress".into(),
            policy_revision: 2,
            policy_label: None,
            expires_at_unix_ms: 99_999,
            method: None,
            path: None,
            git_host_alias: None,
        },
        HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            host: "registry.npmjs.org".into(),
            port: 443,
            protocol: crate::ServiceProtocol::Https,
            resolved_addresses: vec!["not-an-ip".into()],
            policy_id: "prompt-egress".into(),
            policy_revision: 2,
            policy_label: None,
            expires_at_unix_ms: 99_999,
            method: None,
            path: None,
            git_host_alias: None,
        },
        HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            host: "registry.npmjs.org".into(),
            port: 443,
            protocol: crate::ServiceProtocol::Https,
            resolved_addresses: (0..17).map(|i| format!("1.1.1.{i}")).collect(),
            policy_id: "prompt-egress".into(),
            policy_revision: 2,
            policy_label: None,
            expires_at_unix_ms: 99_999,
            method: None,
            path: None,
            git_host_alias: None,
        },
    ] {
        assert!(bad_event.ensure_valid().is_err());
    }

    let cmd = crate::HarnessCommand::RespondNetworkPrompt {
        request_id,
        decision: crate::ApprovalDecision::AllowOnce,
    };
    assert_eq!(cmd.action(), SessionAction::RespondApproval);
    cmd.ensure_valid().unwrap();
    let encoded_cmd = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        serde_json::from_str::<crate::HarnessCommand>(&encoded_cmd).unwrap(),
        cmd
    );
}

#[test]
fn attachment_contracts_validate_names_sizes_and_staged_paths() {
    let sha = "a".repeat(64);
    let session = crate::SessionAttachment {
        attachment_id: crate::RequestId::new(),
        session_id: crate::SessionId::new(),
        filename: "日本語-report.pdf".into(),
        media_type: "application/pdf".into(),
        kind: crate::AttachmentKind::Pdf,
        byte_size: crate::MAX_ATTACHMENT_FILE_BYTES,
        sha256: sha.clone(),
        width: None,
        height: None,
        has_preview: false,
        created_at_unix_seconds: 1_700_000_000,
    };
    session.ensure_valid().unwrap();

    let mut bad_image_size = session.clone();
    bad_image_size.kind = crate::AttachmentKind::Image;
    bad_image_size.media_type = "image/png".into();
    bad_image_size.byte_size = crate::MAX_ATTACHMENT_IMAGE_BYTES + 1;
    assert!(bad_image_size.ensure_valid().is_err());

    let mut bad_name = session.clone();
    bad_name.filename = "../escape.pdf".into();
    assert!(bad_name.ensure_valid().is_err());

    let mut bad_sha = session;
    bad_sha.sha256 = "A".repeat(64);
    assert!(bad_sha.ensure_valid().is_err());

    let msg_att = crate::MessageAttachment {
        attachment_id: crate::RequestId::new(),
        filename: "chart.png".into(),
        media_type: "image/png".into(),
        kind: crate::AttachmentKind::Image,
        byte_size: 1024,
        width: Some(800),
        height: Some(600),
        staged_path: Some(".mochiba-attachments/abcd1234-chart.png".into()),
    };
    msg_att.ensure_valid().unwrap();

    let mut bad_staged = msg_att;
    bad_staged.staged_path = Some(".mochiba-attachments/sub/chart.png".into());
    assert!(bad_staged.ensure_valid().is_err());
    bad_staged.staged_path = Some(".mochiba-attachments/.git".into());
    assert!(bad_staged.ensure_valid().is_err());
}

#[allow(clippy::too_many_lines)]
#[test]
fn filesystem_chunked_and_stage_operations_enforce_permissions_and_bounds() {
    use base64::Engine as _;
    let sha = "b".repeat(64);
    let upload_id = crate::RequestId::new();
    let mk = |path: &str, operation| crate::FilesystemRequest {
        request_id: crate::RequestId::new(),
        actor_id: crate::ActorId::new(),
        session_id: crate::SessionId::new(),
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    };

    let begin_create = crate::FilesystemOperation::BeginUpload {
        upload_id,
        total_size: 1024,
        expected_sha256: sha.clone(),
        expected_version: None,
    };
    assert_eq!(
        begin_create.permission(),
        crate::FilesystemPermission::Create
    );
    assert!(begin_create.is_mutation());
    assert!(!begin_create.is_read_only_browse());
    mk("data.bin", begin_create).ensure_valid().unwrap();

    let begin_overwrite = crate::FilesystemOperation::BeginUpload {
        upload_id,
        total_size: 1024,
        expected_sha256: sha.clone(),
        expected_version: Some("v1".into()),
    };
    assert_eq!(
        begin_overwrite.permission(),
        crate::FilesystemPermission::Write
    );
    mk("data.bin", begin_overwrite).ensure_valid().unwrap();

    let chunk = crate::FilesystemOperation::WriteChunk {
        upload_id,
        offset: 0,
        is_overwrite: false,
        data_base64: base64::engine::general_purpose::STANDARD.encode(b"hello"),
    };
    assert_eq!(chunk.permission(), crate::FilesystemPermission::Create);
    assert!(chunk.is_mutation());
    mk("data.bin", chunk).ensure_valid().unwrap();

    let chunk_overwrite = crate::FilesystemOperation::WriteChunk {
        upload_id,
        offset: 0,
        is_overwrite: true,
        data_base64: base64::engine::general_purpose::STANDARD.encode(b"hello"),
    };
    assert_eq!(
        chunk_overwrite.permission(),
        crate::FilesystemPermission::Write
    );

    let commit_create = crate::FilesystemOperation::CommitUpload {
        upload_id,
        is_overwrite: false,
        expected_sha256: sha.clone(),
    };
    assert_eq!(
        commit_create.permission(),
        crate::FilesystemPermission::Create
    );
    assert!(commit_create.is_mutation());
    mk("data.bin", commit_create).ensure_valid().unwrap();

    let abort_write = crate::FilesystemOperation::AbortUpload {
        upload_id,
        is_overwrite: true,
    };
    assert_eq!(abort_write.permission(), crate::FilesystemPermission::Write);
    assert!(abort_write.is_mutation());
    mk("data.bin", abort_write).ensure_valid().unwrap();

    let read_chunk = crate::FilesystemOperation::ReadChunk {
        offset: 0,
        length: crate::MAX_FILESYSTEM_CHUNK_BYTES,
    };
    assert_eq!(read_chunk.permission(), crate::FilesystemPermission::Read);
    assert!(read_chunk.is_read_only_browse());
    assert!(!read_chunk.is_mutation());
    mk("data.bin", read_chunk).ensure_valid().unwrap();

    let bad_read = crate::FilesystemOperation::ReadChunk {
        offset: 0,
        length: crate::MAX_FILESYSTEM_CHUNK_BYTES + 1,
    };
    assert!(mk("data.bin", bad_read).ensure_valid().is_err());

    let stage = crate::FilesystemOperation::StageAttachment {
        attachment_id: crate::RequestId::new(),
        target_path: ".mochiba-attachments/abcd-report.pdf".into(),
        expected_size: 4096,
        expected_sha256: sha.clone(),
    };
    assert_eq!(stage.permission(), crate::FilesystemPermission::Create);
    assert!(stage.is_mutation());
    assert!(!stage.is_read_only_browse());
    mk(".mochiba-attachments/abcd-report.pdf", stage)
        .ensure_valid()
        .unwrap();

    let bad_stage = crate::FilesystemOperation::StageAttachment {
        attachment_id: crate::RequestId::new(),
        target_path: "outside/report.pdf".into(),
        expected_size: 4096,
        expected_sha256: sha,
    };
    assert!(mk("outside/report.pdf", bad_stage).ensure_valid().is_err());
}

#[test]
fn voice_capabilities_deserializes_legacy_payloads_and_round_trips_full_payload() {
    let legacy_false: crate::VoiceCapabilities =
        serde_json::from_str(r#"{"server_transcription":false}"#).unwrap();
    assert!(!legacy_false.server_transcription);
    assert!(!legacy_false.server_tts);
    assert_eq!(legacy_false.tts_voices, Vec::<String>::new());
    assert_eq!(legacy_false.default_tts_voice, None);
    assert!(!legacy_false.conversation_mode);

    let legacy_true: crate::VoiceCapabilities =
        serde_json::from_str(r#"{"server_transcription":true}"#).unwrap();
    assert!(legacy_true.server_transcription);
    assert!(!legacy_true.server_tts);
    assert!(!legacy_true.conversation_mode);

    let full = crate::VoiceCapabilities {
        server_transcription: true,
        server_tts: true,
        tts_voices: vec!["af_heart".into(), "am_adam".into()],
        default_tts_voice: Some("af_heart".into()),
        conversation_mode: true,
    };
    let encoded = serde_json::to_string(&full).unwrap();
    let decoded: crate::VoiceCapabilities = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, full);
}

#[test]
fn voice_speak_request_validates_bounds_characters_and_rejects_unknown_fields() {
    let valid = crate::VoiceSpeakRequest {
        text: "Build passed.\nReady for review.".into(),
        voice: Some("af_heart:v1-0.2".into()),
        speed: Some(1.25),
        format: Some(crate::VoiceSpeechFormat::Opus),
    };
    valid.ensure_valid().unwrap();

    let empty = crate::VoiceSpeakRequest {
        text: "   \t\n ".into(),
        voice: None,
        speed: None,
        format: None,
    };
    assert!(empty.ensure_valid().is_err());

    let too_many_chars = crate::VoiceSpeakRequest {
        text: "a".repeat(crate::MAX_TTS_TEXT_CHARS + 1),
        voice: None,
        speed: None,
        format: None,
    };
    assert!(too_many_chars.ensure_valid().is_err());

    let control = crate::VoiceSpeakRequest {
        text: "hello\0world".into(),
        voice: None,
        speed: None,
        format: None,
    };
    assert!(control.ensure_valid().is_err());

    for bad_voice in ["", "../evil", "bad voice", &"v".repeat(65)] {
        let req = crate::VoiceSpeakRequest {
            text: "ok".into(),
            voice: Some(bad_voice.into()),
            speed: None,
            format: None,
        };
        assert!(req.ensure_valid().is_err(), "{bad_voice:?}");
    }

    for bad_speed in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.24, 4.01] {
        let req = crate::VoiceSpeakRequest {
            text: "ok".into(),
            voice: None,
            speed: Some(bad_speed),
            format: None,
        };
        assert!(req.ensure_valid().is_err(), "{bad_speed:?}");
    }

    let unknown =
        serde_json::from_str::<crate::VoiceSpeakRequest>(r#"{"text":"hi","extra_field":true}"#);
    assert!(unknown.is_err());
}

#[test]
fn git_result_files_round_trips_stats_and_accepts_legacy_payloads() {
    let legacy: crate::GitResult = serde_json::from_value(json!({
        "kind": "files",
        "paths": ["src/lib.rs"],
        "is_truncated": false
    }))
    .unwrap();
    assert_eq!(
        legacy,
        crate::GitResult::Files {
            paths: vec!["src/lib.rs".into()],
            is_truncated: false,
            stats: Vec::new(),
        }
    );
    // Empty stats are omitted to preserve compact legacy wire output.
    let legacy_json = serde_json::to_value(&legacy).unwrap();
    assert!(legacy_json.get("stats").is_none());

    let with_stats = crate::GitResult::Files {
        paths: vec!["src/lib.rs".into(), "assets/logo.png".into()],
        is_truncated: true,
        stats: vec![
            crate::GitFileStat {
                path: "src/lib.rs".into(),
                added: 12,
                removed: 3,
                is_binary: false,
            },
            crate::GitFileStat {
                path: "assets/logo.png".into(),
                added: 0,
                removed: 0,
                is_binary: true,
            },
        ],
    };
    let encoded = serde_json::to_string(&with_stats).unwrap();
    let decoded: crate::GitResult = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, with_stats);

    let default_binary: crate::GitFileStat = serde_json::from_value(json!({
        "path": "README.md",
        "added": 4,
        "removed": 1
    }))
    .unwrap();
    assert!(!default_binary.is_binary);
}

#[test]
#[allow(clippy::too_many_lines)]
fn tunnel_and_preview_wire_contracts_enforce_port_path_and_direction_bounds() {
    use crate::{
        CreatePreviewRequest, PreviewTunnel, PreviewTunnelList, RequestId, ServiceProtocol,
        TunnelEvent, TunnelOperation, TunnelRequest, TunnelTarget,
    };

    let valid_req = CreatePreviewRequest {
        port: 3000,
        path: Some("/app/dashboard?tab=1#top".into()),
    };
    valid_req.ensure_valid().unwrap();
    assert_eq!(valid_req.normalized_path(), "/app/dashboard?tab=1#top");

    let default_path = CreatePreviewRequest {
        port: 1024,
        path: None,
    };
    default_path.ensure_valid().unwrap();
    assert_eq!(default_path.normalized_path(), "/");

    for bad_port in [0_u16, 22, 80, 443, 1023] {
        assert!(
            CreatePreviewRequest {
                port: bad_port,
                path: None,
            }
            .ensure_valid()
            .is_err(),
            "expected privileged port {bad_port} to fail"
        );
    }

    assert!(
        serde_json::from_str::<CreatePreviewRequest>(r#"{"port":3000,"host":"169.254.169.254"}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<CreatePreviewRequest>(
            r#"{"port":3000,"url":"http://evil.invalid"}"#
        )
        .is_err()
    );

    for bad_path in [
        "",
        "no-leading-slash",
        "//evil.invalid/path",
        "/./secret",
        "/a/../b",
        "/%2e%2e/secret",
        "/%2E/secret",
        "/a%2fb",
        "/a%5cb",
        "/bad\\slash",
        "/user@evil.invalid",
        "/has space",
        "/line\r\nbreak",
        "/null\0byte",
    ] {
        assert!(
            CreatePreviewRequest {
                port: 3000,
                path: Some(bad_path.into()),
            }
            .ensure_valid()
            .is_err(),
            "expected path {bad_path:?} to fail"
        );
    }

    let open_op = TunnelOperation::Open {
        grant_id: RequestId::new(),
        target: TunnelTarget::SessionLoopback {
            port: 5173,
            protocol: ServiceProtocol::Http,
        },
        expires_at_unix_ms: 1_700_000_000_000,
    };
    TunnelRequest {
        stream_id: RequestId::new(),
        session_id: SessionId::new(),
        actor_id: ActorId::new(),
        operation: open_op.clone(),
    }
    .ensure_valid()
    .unwrap();

    // TunnelEvent must reject Open and Revoke operations.
    assert!(
        TunnelEvent {
            stream_id: RequestId::new(),
            session_id: SessionId::new(),
            operation: open_op,
        }
        .ensure_valid()
        .is_err()
    );
    assert!(
        TunnelEvent {
            stream_id: RequestId::new(),
            session_id: SessionId::new(),
            operation: TunnelOperation::Revoke {
                grant_id: RequestId::new(),
            },
        }
        .ensure_valid()
        .is_err()
    );
    TunnelEvent {
        stream_id: RequestId::new(),
        session_id: SessionId::new(),
        operation: TunnelOperation::Opened,
    }
    .ensure_valid()
    .unwrap();
    TunnelRequest {
        stream_id: RequestId::new(),
        session_id: SessionId::new(),
        actor_id: ActorId::new(),
        operation: TunnelOperation::Credit { bytes: 131_072 },
    }
    .ensure_valid()
    .unwrap();
    TunnelEvent {
        stream_id: RequestId::new(),
        session_id: SessionId::new(),
        operation: TunnelOperation::Credit { bytes: 131_072 },
    }
    .ensure_valid()
    .unwrap();
    for bad_credit in [0, crate::MAX_TUNNEL_CREDIT_BYTES + 1] {
        assert!(
            TunnelEvent {
                stream_id: RequestId::new(),
                session_id: SessionId::new(),
                operation: TunnelOperation::Credit { bytes: bad_credit },
            }
            .ensure_valid()
            .is_err()
        );
    }

    let list = PreviewTunnelList {
        items: vec![PreviewTunnel {
            preview_id: RequestId::new(),
            session_id: SessionId::new(),
            port: 3000,
            path: "/".into(),
            url: "about:blank".into(),
            created_at: 100,
            expires_at: 3100,
        }],
        available: true,
        unavailable_reason: None,
    };
    list.ensure_valid().unwrap();
    for bad_url in [
        "javascript:alert(1)",
        "data:text/html,hi",
        "blob:https://preview.example/1",
        "file:///etc/passwd",
    ] {
        assert!(
            PreviewTunnel {
                preview_id: RequestId::new(),
                session_id: SessionId::new(),
                port: 3000,
                path: "/".into(),
                url: bad_url.into(),
                created_at: 100,
                expires_at: 3100,
            }
            .ensure_valid()
            .is_err(),
            "expected unsafe url {bad_url} to fail"
        );
    }
}

#[test]
fn profile_secret_binding_supports_legacy_and_egress_delivery_modes() {
    let legacy: crate::ProfileSecretBinding = serde_json::from_value(json!({
        "credential_id": "cred_1",
        "environment_name": "CUSTOM_TOKEN",
        "harnesses": ["claude"]
    }))
    .unwrap();
    assert_eq!(legacy.delivery, crate::CredentialDeliveryMode::DirectEnv);
    assert_eq!(legacy.credential_slot, None);
    legacy.ensure_valid().unwrap();

    let injected = crate::ProfileSecretBinding {
        credential_id: "cred_api".into(),
        environment_name: String::new(),
        harnesses: BTreeSet::from([HarnessKind::Claude]),
        delivery: crate::CredentialDeliveryMode::EgressInjected {
            placeholder_format: crate::PlaceholderFormat::AnthropicApiKey,
        },
        credential_slot: Some("anthropic_api".into()),
    };
    injected.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&injected).unwrap();
    assert_eq!(
        serde_json::from_str::<crate::ProfileSecretBinding>(&encoded).unwrap(),
        injected
    );

    let ssh = crate::ProfileSecretBinding {
        credential_id: "cred_ssh".into(),
        environment_name: String::new(),
        harnesses: BTreeSet::from([HarnessKind::Codex]),
        delivery: crate::CredentialDeliveryMode::SshProxy,
        credential_slot: Some("forge_ssh".into()),
    };
    ssh.ensure_valid().unwrap();

    let missing_slot = crate::ProfileSecretBinding {
        credential_slot: None,
        ..ssh.clone()
    };
    assert!(missing_slot.ensure_valid().is_err());

    let bad_slot = crate::ProfileSecretBinding {
        credential_slot: Some("UPPER_BAD!".into()),
        ..ssh
    };
    assert!(bad_slot.ensure_valid().is_err());
}

#[test]
#[allow(clippy::too_many_lines)]
fn egress_policy_rules_traffic_and_simulation_round_trip() {
    let api_rule = crate::EgressRule {
        id: "anthropic-messages".into(),
        label: "Anthropic Messages API".into(),
        enabled: true,
        matcher: crate::EgressMatch {
            destination: crate::DestinationPattern::Host {
                name: "api.anthropic.com".into(),
            },
            protocol: crate::ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![crate::HttpMethod::Post],
            paths: vec![
                crate::PathPattern::Prefix {
                    value: "/v1/messages".into(),
                },
                crate::PathPattern::Exact {
                    value: "/v1/complete".into(),
                },
            ],
            git_ssh: None,
        },
        action: crate::EgressAction::InterceptAndInject {
            injections: vec![crate::InjectionSpec {
                credential_slot: "anthropic_api".into(),
                placement: crate::InjectionPlacement::Header {
                    name: "x-api-key".into(),
                    prefix: None,
                },
                placeholder_format: crate::PlaceholderFormat::AnthropicApiKey,
                scrub_response: true,
            }],
        },
        upstream_ca_pem: Some(synthetic_cert_pem()),
        upstream_proxy: Some(crate::UpstreamProxyConfig {
            kind: crate::UpstreamProxyKind::Http,
            host: "proxy.example.invalid".into(),
            port: 8080,
            credential_slot: Some("corp_proxy".into()),
            bypass_hosts: vec![crate::DestinationPattern::Host {
                name: "internal.example.invalid".into(),
            }],
        }),
    };
    let ssh_rule = crate::EgressRule {
        id: "forge-ssh".into(),
        label: "Git SSH Forge".into(),
        enabled: true,
        matcher: crate::EgressMatch {
            destination: crate::DestinationPattern::Host {
                name: "git.example.invalid".into(),
            },
            protocol: crate::ServiceProtocol::GitSsh,
            ports: vec![22],
            methods: vec![],
            paths: vec![],
            git_ssh: Some(crate::GitSshMatch {
                allowed_users: vec!["git".into()],
                known_hosts: synthetic_known_hosts(),
                allow_unbound_host_key: true,
                key_purpose: crate::SshKeyPurpose::SshAuth,
                url_aliases: vec!["https://git.example.invalid/".into()],
            }),
        },
        action: crate::EgressAction::InterceptAndInject {
            injections: vec![crate::InjectionSpec {
                credential_slot: "forge_ssh".into(),
                placement: crate::InjectionPlacement::GitSshAgent,
                placeholder_format: crate::PlaceholderFormat::Opaque,
                scrub_response: false,
            }],
        },
        upstream_ca_pem: None,
        upstream_proxy: None,
    };

    let def = crate::NetworkPolicyDefinition {
        id: "credentialless-default".into(),
        label: "Credentialless Default".into(),
        enabled: true,
        mode: crate::NetworkPolicyMode::DefaultDeny,
        allow: vec![],
        deny: vec![],
        tls: crate::TlsInspection::Intercept,
        rules: vec![api_rule.clone(), ssh_rule],
        placement: crate::EgressPlacement::Gatehouse,
        socks5_enabled: true,
        websocket_enabled: true,
        upstream_proxy: None,
        audit_mode: crate::EgressAuditMode::Verbose,
        upstream_ca_pems: vec![synthetic_cert_pem()],
    };
    let resolved = def.resolve(1);
    resolved.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&resolved).unwrap();
    assert_eq!(
        serde_json::from_str::<crate::NetworkPolicy>(&encoded).unwrap(),
        resolved
    );

    let cfg = crate::SessionNetworkConfig {
        policy: resolved,
        policy_label: Some("Credentialless Default".into()),
        grants: vec![],
        prompt_timeout_seconds: Some(60),
        placement: crate::EgressPlacement::Gatehouse,
        gatehouse_session_ca_pem: Some(synthetic_cert_pem()),
        egress_bindings: vec![crate::ResolvedEgressBinding {
            credential_slot: "anthropic_api".into(),
            credential_id: "cred_1".into(),
            credential_version: 2,
            delivery: crate::CredentialDeliveryMode::EgressInjected {
                placeholder_format: crate::PlaceholderFormat::AnthropicApiKey,
            },
            environment_name: Some("ANTHROPIC_API_KEY".into()),
            placeholder: Some("sk-ant-mochiba-demo".into()),
            extra_env: Vec::new(),
            ssh_public_key: None,
            lease: None,
        }],
    };
    cfg.ensure_valid().unwrap();
    assert_eq!(
        serde_json::from_str::<crate::SessionNetworkConfig>(&serde_json::to_string(&cfg).unwrap())
            .unwrap(),
        cfg
    );

    let event = crate::EgressTrafficEvent {
        event_id: "evt-1".into(),
        session_id: SessionId::new(),
        timestamp_unix_ms: 1_700_000_000_000,
        host: "api.anthropic.com".into(),
        port: 443,
        protocol: crate::ServiceProtocol::Https,
        method: Some("POST".into()),
        path: Some("/v1/messages".into()),
        decision: crate::EgressTrafficDecision::Injected,
        matched_rule_id: Some("anthropic-messages".into()),
        matched_rule_label: Some("Anthropic Messages API".into()),
        credential_slot: Some("anthropic_api".into()),
        status_code: Some(200),
        bytes_sent: 512,
        bytes_received: 2048,
        latency_ms: 42,
        reason: None,
        ssh_user: None,
        ssh_key_fingerprint: None,
        placement: crate::EgressPlacement::Gatehouse,
    };
    event.ensure_valid().unwrap();
    assert_eq!(
        serde_json::from_str::<crate::EgressTrafficEvent>(&serde_json::to_string(&event).unwrap())
            .unwrap(),
        event
    );

    let sim_req = crate::EgressSimulateRequest {
        host: "api.anthropic.com".into(),
        port: 443,
        protocol: crate::ServiceProtocol::Https,
        method: Some(crate::HttpMethod::Post),
        path: Some("/v1/messages".into()),
        ssh_user: None,
        ssh_key_purpose: None,
        resolved_ips: vec!["104.18.0.1".parse().unwrap()],
    };
    sim_req.ensure_valid().unwrap();

    let promote = crate::PromoteTrafficRuleRequest {
        policy_id: "credentialless-default".into(),
        rule: api_rule,
        apply_to_session: true,
    };
    promote.ensure_valid().unwrap();

    for cap in [
        "egress_credential_injection",
        "gatehouse_egress_tunnel",
        "git_ssh_proxy",
        "socks5_proxy",
        "egress_telemetry",
    ] {
        let parsed: crate::RuntimeCapability = cap.parse().unwrap();
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            format!("\"{cap}\"")
        );
    }
}

#[test]
fn filesystem_operation_kind_is_its_serialized_tag() {
    use crate::FilesystemOperation as Op;
    let id = crate::RequestId::new();
    let operations = [
        Op::Git {
            operation: crate::GitOperation::Head,
        },
        Op::Capabilities,
        Op::Changes,
        Op::Diff { is_staged: true },
        Op::Stat,
        Op::List {
            after: None,
            limit: 10,
        },
        Op::Read {
            offset: 0,
            length: 1,
        },
        Op::Create { bytes: vec![1] },
        Op::Write {
            bytes: vec![1],
            expected_version: "v".into(),
        },
        Op::Mkdir,
        Op::Rename {
            destination: "secret/name".into(),
            expected_version: "v".into(),
        },
        Op::Delete {
            expected_version: "v".into(),
        },
        Op::BeginUpload {
            upload_id: id,
            total_size: 1,
            expected_sha256: "a".repeat(64),
            expected_version: None,
        },
        Op::WriteChunk {
            upload_id: id,
            offset: 0,
            is_overwrite: false,
            data_base64: String::new(),
        },
        Op::CommitUpload {
            upload_id: id,
            is_overwrite: false,
            expected_sha256: "a".repeat(64),
        },
        Op::AbortUpload {
            upload_id: id,
            is_overwrite: false,
        },
        Op::ReadChunk {
            offset: 0,
            length: 1,
        },
        Op::StageAttachment {
            attachment_id: id,
            target_path: "secret/name".into(),
            expected_size: 1,
            expected_sha256: "a".repeat(64),
        },
    ];
    for operation in operations {
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(encoded["kind"], operation.kind());
    }
}
