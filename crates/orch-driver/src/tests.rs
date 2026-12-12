use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::{ExecutionTarget, HarnessKind, SessionId};
use orch_runtime::{BackendKind, ExecutionBackend, RuntimeIdentity};

use crate::{
    DriverError, DriverLaunchContext, DriverRegistry, HarnessDriver, HarnessSession, ProbeReport,
    ProbeRequest,
};

struct DummyDriver(HarnessKind);

#[async_trait]
impl HarnessDriver for DummyDriver {
    fn kind(&self) -> HarnessKind {
        self.0
    }

    async fn probe(
        &self,
        _backend: Arc<dyn ExecutionBackend>,
        _request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        unreachable!()
    }

    async fn launch(
        &self,
        _backend: Arc<dyn ExecutionBackend>,
        _context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        unreachable!()
    }
}

#[test]
fn registry_refuses_ambiguous_duplicate_drivers() {
    let mut registry = DriverRegistry::new();
    registry
        .register(Arc::new(DummyDriver(HarnessKind::Codex)))
        .unwrap();
    assert!(matches!(
        registry.register(Arc::new(DummyDriver(HarnessKind::Codex))),
        Err(DriverError::Duplicate(HarnessKind::Codex))
    ));
    assert_eq!(
        registry.kinds().collect::<Vec<_>>(),
        vec![HarnessKind::Codex]
    );
}

#[test]
fn context_rejects_relative_paths_before_runtime_launch() {
    let context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Claude,
        workspace: "relative".into(),
        home: "/home/session".into(),
        execution: gatehouse_wire::ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        options: gatehouse_wire::HarnessOptions::default(),
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    assert!(context.ensure_valid().is_err());
}

#[test]
fn probe_carries_the_docker_execution_boundary() {
    let request = ProbeRequest {
        execution: ExecutionTarget::Docker {
            image: format!("agent@sha256:{}", "a".repeat(64)),
            uid: 1_000,
            gid: 1_000,
        },
        ..ProbeRequest::default()
    };
    let spec = request.launch_spec(BackendKind::Docker, "agent").unwrap();
    assert!(matches!(
        spec.identity,
        RuntimeIdentity::Unix {
            uid: 1_000,
            gid: 1_000,
            ..
        }
    ));
    assert_eq!(
        spec.container_image,
        Some(format!("agent@sha256:{}", "a".repeat(64)))
    );
}

#[test]
fn custom_provider_routing_preserves_network_policy_and_key_indirection() {
    let mut context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::OpenCode,
        workspace: "/workspace".into(),
        home: "/home/session".into(),
        execution: ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        options: gatehouse_wire::HarnessOptions {
            provider_endpoint: Some(gatehouse_wire::ProviderEndpoint {
                protocol: None,
                url: "https://models.example.test/v1".into(),
                models: vec!["small-model".into()],
            }),
            runtime: gatehouse_wire::RuntimeConstraints {
                network: gatehouse_wire::NetworkAccess::Disabled,
                ..Default::default()
            },
            ..Default::default()
        },
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let spec = context.launch_spec(BackendKind::Local, "opencode").unwrap();
    assert_eq!(spec.network, orch_runtime::NetworkPolicy::None);
    let config = spec
        .environment
        .iter()
        .find(|(name, _)| *name == "OPENCODE_CONFIG_CONTENT")
        .unwrap()
        .1;
    let value: serde_json::Value = serde_json::from_str(config.expose()).unwrap();
    assert_eq!(
        value["provider"]["gatehouse"]["options"]["baseURL"],
        "https://models.example.test/v1"
    );
    assert_eq!(
        value["provider"]["gatehouse"]["options"]["apiKey"],
        "{env:OPENAI_API_KEY}"
    );
    assert!(value["provider"]["gatehouse"]["models"]["small-model"].is_object());
    context.options.provider_endpoint.as_mut().unwrap().url =
        "https://user:secret@models.example.test/v1".into();
    assert!(context.launch_spec(BackendKind::Local, "opencode").is_err());
    context.options.provider_endpoint.as_mut().unwrap().url = "file:///tmp/provider".into();
    assert!(context.launch_spec(BackendKind::Local, "opencode").is_err());
}

#[test]
fn provider_protocols_select_the_correct_sdk_and_reject_incompatible_harnesses() {
    use gatehouse_wire::{HarnessOptions, ProviderEndpoint, ProviderProtocol};
    let mut context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::OpenCode,
        workspace: "/workspace".into(),
        home: "/home/session".into(),
        execution: ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        options: HarnessOptions::default(),
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    for (protocol, npm, key) in [
        (
            ProviderProtocol::AnthropicMessages,
            "@ai-sdk/anthropic",
            "ANTHROPIC_API_KEY",
        ),
        (
            ProviderProtocol::OpenAiResponses,
            "@ai-sdk/openai",
            "OPENAI_API_KEY",
        ),
        (
            ProviderProtocol::OpenAiChatCompletions,
            "@ai-sdk/openai-compatible",
            "OPENAI_API_KEY",
        ),
    ] {
        context.options.provider_endpoint = Some(ProviderEndpoint {
            protocol: Some(protocol),
            url: "https://gateway.example.test/prefix/v1".into(),
            models: vec!["gatehouse/team/model".into()],
        });
        context.options.model = Some("gatehouse/openai/manual-model".into());
        for harness in [
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::OpenCode,
        ] {
            context.harness = harness;
            let result = context.launch_spec(BackendKind::Local, "agent");
            assert_eq!(result.is_ok(), protocol.is_harness_supported(harness));
            let Ok(spec) = result else { continue };
            let environment = |name| {
                spec.environment
                    .iter()
                    .find_map(|(key, value)| (key == name).then_some(value.expose()))
            };
            if harness == HarnessKind::OpenCode {
                let config: serde_json::Value =
                    serde_json::from_str(environment("OPENCODE_CONFIG_CONTENT").unwrap()).unwrap();
                let provider = &config["provider"]["gatehouse"];
                assert_eq!(provider["npm"], npm);
                assert_eq!(provider["options"]["apiKey"], format!("{{env:{key}}}"));
                assert_eq!(
                    provider["options"]["baseURL"],
                    "https://gateway.example.test/prefix/v1"
                );
                assert!(provider["models"]["team/model"].is_object());
                assert!(provider["models"]["openai/manual-model"].is_object());
                assert!(config["provider"].get("openai").is_none());
            } else {
                let name = if harness == HarnessKind::Claude {
                    "ANTHROPIC_BASE_URL"
                } else {
                    "OPENAI_BASE_URL"
                };
                assert_eq!(
                    environment(name),
                    Some("https://gateway.example.test/prefix/v1")
                );
            }
        }
    }
}

#[test]
fn bedrock_routing_sets_claude_env_and_rejects_other_harnesses() {
    let mut context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Claude,
        workspace: "/workspace/project".into(),
        home: "/home/session".into(),
        execution: ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        options: gatehouse_wire::HarnessOptions {
            provider_bedrock: Some(gatehouse_wire::BedrockConfig {
                region: "us-west-2".into(),
                endpoint: Some("https://bedrock-runtime.us-west-2.amazonaws.com".into()),
            }),
            ..gatehouse_wire::HarnessOptions::default()
        },
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let spec = context.launch_spec(BackendKind::Local, "claude").unwrap();
    let env = |name| {
        spec.environment
            .iter()
            .find_map(|(k, v)| (k == name).then_some(v.expose()))
    };
    assert_eq!(env("CLAUDE_CODE_USE_BEDROCK"), Some("1"));
    assert_eq!(env("AWS_REGION"), Some("us-west-2"));
    assert_eq!(
        env("ANTHROPIC_BEDROCK_BASE_URL"),
        Some("https://bedrock-runtime.us-west-2.amazonaws.com")
    );
    for harness in [
        HarnessKind::Codex,
        HarnessKind::OpenCode,
        HarnessKind::Antigravity,
    ] {
        context.harness = harness;
        assert!(context.launch_spec(BackendKind::Local, "agent").is_err());
    }
}

#[test]
fn kubernetes_launch_spec_rejects_additional_host_directories() {
    let image = format!("registry.example.invalid/agent@sha256:{}", "a".repeat(64));
    let mut context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Codex,
        workspace: "/workspace/project".into(),
        home: "/home/session".into(),
        execution: ExecutionTarget::Kubernetes {
            image,
            uid: 10_001,
            gid: 10_001,
        },
        options: gatehouse_wire::HarnessOptions::default(),
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let spec = context
        .launch_spec(BackendKind::Kubernetes, "codex")
        .unwrap();
    assert_eq!(spec.mounts, []);

    context
        .options
        .additional_directories
        .push("/extra/host/dir".into());
    assert!(
        context
            .launch_spec(BackendKind::Kubernetes, "codex")
            .is_err()
    );
}
