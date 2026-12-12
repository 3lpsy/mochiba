use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use mochiba_apiclient::{
    ApiBytesResponse, ApiClientError, ApiRequest, ApiResponse, Method, Transport,
};

use crate::{
    ApiError, AuthState, Client,
    request::{after, segment},
};

#[derive(Default)]
struct MockTransport {
    requests: RefCell<Vec<ApiRequest>>,
    responses: RefCell<VecDeque<Result<ApiResponse, ApiClientError>>>,
    bytes_responses: RefCell<VecDeque<Result<ApiBytesResponse, ApiClientError>>>,
}

impl MockTransport {
    fn with_response(response: Result<ApiResponse, ApiClientError>) -> Self {
        let transport = Self::default();
        transport.responses.borrow_mut().push_back(response);
        transport
    }

    fn with_bytes_response(response: Result<ApiBytesResponse, ApiClientError>) -> Self {
        let transport = Self::default();
        transport.bytes_responses.borrow_mut().push_back(response);
        transport
    }
}

impl Transport for MockTransport {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ApiClientError>> {
        self.requests.borrow_mut().push(request);
        let next = self
            .responses
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(ApiClientError::BrowserRequired));
        std::future::ready(next)
    }

    fn send_bytes(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiBytesResponse, ApiClientError>> {
        self.requests.borrow_mut().push(request);
        let next = self
            .bytes_responses
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(ApiClientError::BrowserRequired));
        std::future::ready(next)
    }
}

fn poll_once<F: Future>(future: F) -> F::Output {
    let mut pinned = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match pinned.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("expected mock transport future to resolve immediately"),
    }
}

#[test]
fn requests_are_same_origin_and_mutations_require_csrf() {
    for path in [
        "https://other.example/api/v1/sessions",
        "//other.example/api/v1/sessions",
        "/api/v1/\\other",
        "/api/v1/me#fragment",
    ] {
        assert!(matches!(
            ApiRequest::validated(Method::Get, path, None, None, false),
            Err(ApiClientError::Request(_))
        ));
    }
    assert_eq!(
        ApiRequest::validated(Method::Post, "/api/v1/sessions", None, None, true),
        Err(ApiClientError::Unauthenticated)
    );
    let request = ApiRequest::validated(
        Method::Post,
        "/api/v1/sessions",
        None,
        Some("secret-csrf"),
        true,
    )
    .unwrap();
    assert_eq!(request.csrf_token.as_deref(), Some("secret-csrf"));
    assert!(!format!("{:?}", Client::new(Some("secret-csrf".into()))).contains("secret-csrf"));
    assert!(ApiRequest::validated(Method::Get, "/api/v1/browser/me", None, None, false).is_ok());
}

#[test]
fn route_parameters_cannot_change_paths_or_query_fields() {
    for id in ["..", ".", "a/b", "a?b", "a#b", "a%2fb"] {
        assert!(segment(id).is_err());
    }
    assert_eq!(segment("a-b_c.1:2").unwrap(), "a-b_c.1:2");
    assert_eq!(
        after("/api/v1/catalog/sessions", Some("a&next=evil")),
        "/api/v1/catalog/sessions?after=a%26next%3Devil"
    );
}

#[test]
fn browser_identity_matches_nested_backend_schema_and_redacts_csrf() {
    let actor = gatehouse_wire::ActorId::new();
    let auth: AuthState = serde_json::from_value(serde_json::json!({"principal":{"actor_id":actor,"is_admin":false,"profiles":[],"targets":["local"]},"csrf_token":"private-csrf"})).unwrap();
    assert_eq!(auth.principal.actor_id, actor);
    assert!(!format!("{auth:?}").contains("private-csrf"));
}

#[test]
fn client_routes_requests_through_injected_transport_and_triggers_auth_callback() {
    let transport = MockTransport::with_response(Ok(ApiResponse {
        status: 200,
        body: r#"{"local_login":true,"oidc":false}"#.to_owned(),
    }));
    let client = Client::with_transport(transport, Some("token-1".to_owned()));
    let config = poll_once(client.config()).unwrap();
    assert!(config.local_login);
    assert!(!config.oidc);

    let fired = Rc::new(Cell::new(false));
    let client = Client::with_transport(
        MockTransport::with_response(Ok(ApiResponse {
            status: 401,
            body: String::new(),
        })),
        Some("token-1".to_owned()),
    );
    let flag = fired.clone();
    client.set_on_unauthenticated(Rc::new(move || flag.set(true)));
    assert_eq!(
        poll_once(client.config()).unwrap_err(),
        ApiError::Unauthenticated
    );
    assert!(fired.get());

    // Logout 401 is handled by the auth owner directly and must not re-fire on_unauthenticated.
    let logout_fired = Rc::new(Cell::new(false));
    let logout_client = Client::with_transport(
        MockTransport::with_response(Ok(ApiResponse {
            status: 401,
            body: String::new(),
        })),
        Some("token-1".to_owned()),
    );
    let flag = logout_fired.clone();
    logout_client.set_on_unauthenticated(Rc::new(move || flag.set(true)));
    assert_eq!(
        poll_once(logout_client.logout()).unwrap_err(),
        ApiError::Unauthenticated
    );
    assert!(!logout_fired.get());
}

#[test]
fn held_client_sends_nothing_until_released() {
    let is_held = Rc::new(Cell::new(true));
    let client = Client::new(None);
    let flag = is_held.clone();
    client.set_hold(Rc::new(move || {
        let flag = flag.clone();
        Box::pin(std::future::poll_fn(move |_| {
            if flag.get() {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }))
    }));
    let mut request = std::pin::pin!(client.get::<serde_json::Value>("/api/v1/catalog/sessions"));
    let mut context = Context::from_waker(Waker::noop());
    assert!(request.as_mut().poll(&mut context).is_pending());
    is_held.set(false);
    // Off the browser the transport refuses, which shows the request went past the hold.
    assert_eq!(
        request.as_mut().poll(&mut context),
        Poll::Ready(Err(ApiError::BrowserRequired))
    );
}

#[test]
fn two_layer_labels_and_template_formatters_cover_all_backends() {
    use gatehouse_wire::{RuntimeBackend, RuntimePlacement};
    use wire_workers::WorkerBackend;

    use crate::{runtime_backend_label, runtime_placement_label, worker_backend_label};

    assert_eq!(
        worker_backend_label(WorkerBackend::Kubernetes),
        "Kubernetes"
    );
    assert_eq!(worker_backend_label(WorkerBackend::Libvirt), "libvirt");
    assert_eq!(
        worker_backend_label(WorkerBackend::Firecracker),
        "Firecracker"
    );
    assert_eq!(worker_backend_label(WorkerBackend::Firemage), "Firemage");
    assert_eq!(worker_backend_label(WorkerBackend::Docker), "Docker");
    assert_eq!(worker_backend_label(WorkerBackend::Podman), "Podman");
    assert_eq!(worker_backend_label(WorkerBackend::Ssh), "SSH");
    assert_eq!(worker_backend_label(WorkerBackend::External), "External");
    assert_eq!(worker_backend_label(WorkerBackend::AwsEc2), "AWS EC2");
    assert_eq!(worker_backend_label(WorkerBackend::Boat), "boat.dev");

    assert_eq!(runtime_backend_label(RuntimeBackend::Local), "Local");
    assert_eq!(runtime_backend_label(RuntimeBackend::Docker), "Docker");
    assert_eq!(runtime_backend_label(RuntimeBackend::Podman), "Podman");
    assert_eq!(
        runtime_backend_label(RuntimeBackend::Kubernetes),
        "Kubernetes"
    );
    assert_eq!(runtime_backend_label(RuntimeBackend::Libvirt), "libvirt");
    assert_eq!(
        runtime_backend_label(RuntimeBackend::Firecracker),
        "Firecracker"
    );
    assert_eq!(runtime_backend_label(RuntimeBackend::Firemage), "Firemage");
    assert_eq!(runtime_backend_label(RuntimeBackend::Bwrap), "Bubblewrap");
    assert_eq!(
        crate::labels::execution_mechanism_label(gatehouse_wire::ExecutionMechanism::BwrapSandbox),
        "Bubblewrap sandbox"
    );

    assert_eq!(runtime_placement_label(RuntimePlacement::Host), "Host");
    assert_eq!(
        runtime_placement_label(RuntimePlacement::SharedContainer),
        "Shared container"
    );
    assert_eq!(
        runtime_placement_label(RuntimePlacement::KubernetesPod),
        "Kubernetes pod"
    );
    assert_eq!(
        runtime_placement_label(RuntimePlacement::VirtualMachine),
        "Virtual machine"
    );
}

#[test]
fn template_formatters_cover_vm_ssh_aws_and_boat_backends() {
    use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
    use wire_workers::{WorkerBackend, WorkerTemplate};

    use crate::{format_template_option, format_template_summary, worker_provisioner_label};

    let typed = WorkerTemplate {
        id: "kvm-docker".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Libvirt,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Transient VM".into()),
    };
    assert_eq!(worker_provisioner_label(&typed), "libvirt");
    assert_eq!(
        format_template_option(&typed),
        "kvm-docker · libvirt (Docker runtime)"
    );
    assert_eq!(
        format_template_summary(&typed),
        "Provisioned on libvirt · Docker runtime · 4 capacity · 60m TTL"
    );

    let boat = WorkerTemplate {
        id: "boat-microvm".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Boat,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Cloud boat.dev microVM".into()),
    };
    assert_eq!(
        format_template_option(&boat),
        "boat-microvm · boat.dev (Local runtime)"
    );
    assert_eq!(
        format_template_summary(&boat),
        "Provisioned on boat.dev · Local runtime · 4 capacity · 60m TTL"
    );

    let untyped = WorkerTemplate {
        runtime_backend: None,
        placement: None,
        lifetime_seconds: 90,
        ..typed
    };
    assert_eq!(
        format_template_option(&untyped),
        "kvm-docker · libvirt · on demand"
    );
    assert_eq!(
        format_template_summary(&untyped),
        "Provisioned on libvirt · 4 capacity · 2m TTL"
    );

    let ssh = WorkerTemplate {
        id: "ssh-linux-host".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Ssh,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::Host),
        description: Some("Ephemeral SSH host orchestrator".into()),
    };
    assert_eq!(
        format_template_option(&ssh),
        "ssh-linux-host · SSH (Local runtime)"
    );
    assert_eq!(
        format_template_summary(&ssh),
        "Provisioned on SSH · Local runtime · 2 capacity · 60m TTL"
    );

    let aws_ec2 = WorkerTemplate {
        id: "aws-ec2-docker".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::AwsEc2,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("AWS EC2 worker".into()),
    };
    assert_eq!(
        format_template_option(&aws_ec2),
        "aws-ec2-docker · AWS EC2 (Docker runtime)"
    );
    assert_eq!(
        format_template_summary(&aws_ec2),
        "Provisioned on AWS EC2 · Docker runtime · 4 capacity · 60m TTL"
    );
}

#[test]
fn template_formatters_cover_docker_and_podman_backends() {
    use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
    use wire_workers::{WorkerBackend, WorkerTemplate};

    use crate::{format_template_option, format_template_summary, worker_backend_label};

    assert_eq!(worker_backend_label(WorkerBackend::Docker), "Docker");
    assert_eq!(worker_backend_label(WorkerBackend::Podman), "Podman");

    let docker = WorkerTemplate {
        id: "docker-local".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Docker,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::SharedContainer),
        description: Some("Single-host Docker container orchestrator".into()),
    };
    assert_eq!(
        format_template_option(&docker),
        "docker-local · Docker (Local runtime)"
    );
    assert_eq!(
        format_template_summary(&docker),
        "Provisioned on Docker · Local runtime · 2 capacity · 60m TTL"
    );

    let podman = WorkerTemplate {
        id: "podman-local".into(),
        backend: WorkerBackend::Podman,
        ..docker
    };
    assert_eq!(
        format_template_option(&podman),
        "podman-local · Podman (Local runtime)"
    );
    assert_eq!(
        format_template_summary(&podman),
        "Provisioned on Podman · Local runtime · 2 capacity · 60m TTL"
    );
}

#[test]
fn external_provisioner_labels_include_optional_display_provider() {
    use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
    use wire_workers::{WorkerBackend, WorkerTemplate};

    use crate::{format_template_option, format_template_summary, worker_provisioner_label};

    let external_named = WorkerTemplate {
        id: "proxmox-vm".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::External,
        display_provider: Some("proxmox".into()),
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Proxmox bridge".into()),
    };
    assert_eq!(
        worker_provisioner_label(&external_named),
        "External (proxmox)"
    );
    assert_eq!(
        format_template_option(&external_named),
        "proxmox-vm · External (proxmox) (Docker runtime)"
    );
    assert_eq!(
        format_template_summary(&external_named),
        "Provisioned on External (proxmox) · Docker runtime · 4 capacity · 60m TTL"
    );

    let external_unnamed = WorkerTemplate {
        id: "custom-bridge".into(),
        display_provider: None,
        runtime_backend: None,
        ..external_named
    };
    assert_eq!(worker_provisioner_label(&external_unnamed), "External");
    assert_eq!(
        format_template_option(&external_unnamed),
        "custom-bridge · External · on demand"
    );
    assert_eq!(
        format_template_summary(&external_unnamed),
        "Provisioned on External · 4 capacity · 60m TTL"
    );
}

#[test]
fn refetch_skill_targets_canonical_route_and_decodes_response() {
    use std::collections::BTreeMap;

    use gatehouse_wire::{AssetFetchStatus, CachedSkill, SkillDefinition, SkillSource};

    use crate::{RefetchSkillRequest, RefetchSkillResponse};

    let sample_skill = CachedSkill {
        definition: SkillDefinition::new_skill(
            "org-standards",
            "Org Standards",
            SkillSource::Url {
                url: "https://assets.example.invalid/standards.md".to_owned(),
            },
            true,
        ),
        content: "# Standards".to_owned(),
        is_content_truncated: false,
        file_digests: BTreeMap::new(),
        files: BTreeMap::new(),
        sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        fetched_at: 1_781_533_800,
        last_fetch_status: AssetFetchStatus::Ok,
        resolved_revision: None,
    };
    let response_payload = RefetchSkillResponse {
        refreshed: true,
        revision: 4,
        skill: sample_skill.clone(),
    };
    let transport = MockTransport::default();
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&response_payload).expect("serialize refetch response"),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&response_payload).expect("serialize refresh response"),
    }));
    let client = Client::with_transport(transport, Some("csrf-token".to_owned()));

    let first = poll_once(client.refetch_skill("org-standards", 3, true)).expect("refetch ok");
    assert!(first.refreshed);
    assert_eq!(first.revision, 4);
    assert_eq!(first.skill, sample_skill);

    let second = poll_once(client.refresh_skill("org-standards", 4)).expect("refresh alias ok");
    assert_eq!(second.revision, 4);

    let req: RefetchSkillRequest =
        serde_json::from_str(r#"{"expected_revision":7}"#).expect("default approve_plugin_change");
    assert_eq!(req.expected_revision, 7);
    assert!(!req.approve_plugin_change);
}

#[test]
fn network_preview_result_deserializes_decision_and_falls_back_to_allowed() {
    use crate::{NetworkPreviewDecision, NetworkPreviewResult};

    let prompt: NetworkPreviewResult = serde_json::from_value(serde_json::json!({
        "allowed": false,
        "decision": "prompt",
        "reason": "Unmatched public destination."
    }))
    .unwrap();
    assert_eq!(prompt.decision, Some(NetworkPreviewDecision::Prompt));
    assert_eq!(prompt.effective_decision(), NetworkPreviewDecision::Prompt);

    let legacy_allow: NetworkPreviewResult = serde_json::from_value(serde_json::json!({
        "allowed": true,
        "reason": "Matched rule."
    }))
    .unwrap();
    assert_eq!(legacy_allow.decision, None);
    assert_eq!(
        legacy_allow.effective_decision(),
        NetworkPreviewDecision::Allow
    );

    let legacy_deny: NetworkPreviewResult = serde_json::from_value(serde_json::json!({
        "allowed": false,
        "reason": "Blocked."
    }))
    .unwrap();
    assert_eq!(
        legacy_deny.effective_decision(),
        NetworkPreviewDecision::Deny
    );
}

#[test]
fn agent_tools_client_routes_and_dto_defaults() {
    use gatehouse_wire::{
        AgentToolPolicy, CreateCrossSessionGrant, CrossSessionPermission, SessionId,
    };
    use std::collections::BTreeSet;

    let session = SessionId::new();
    let target = SessionId::new();
    let transport = MockTransport::default();
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: r#"{"revoked":true}"#.to_owned(),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: r#"{"items":[],"next":null}"#.to_owned(),
    }));
    let client = Client::with_transport(transport, Some("csrf-tok".to_owned()));
    poll_once(client.revoke_cross_session_access(session, target)).unwrap();
    let page = poll_once(client.active_agent_tool_grants(Some("cur-1"))).unwrap();
    assert_eq!(page.items.len(), 0);

    let summary: crate::SessionSummary = serde_json::from_value(serde_json::json!({
        "id": session,
        "owner_id": gatehouse_wire::ActorId::new(),
        "machine_id": "m-1",
        "profile_id": gatehouse_wire::ProfileId::new(),
        "harness": "claude",
        "workspace": "/repo",
        "status": "running",
        "last_sequence": 1,
        "title": "Root",
        "archived": false
    }))
    .unwrap();
    assert_eq!(summary.parent_session_id, None);
    assert_eq!(summary.spawn_depth, 0);
    assert!(!summary.spawned_by_agent);

    let grant = CreateCrossSessionGrant {
        target_session_id: target,
        permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
        expires_in_seconds: Some(300),
    };
    assert!(!AgentToolPolicy::default().enabled);
    assert_eq!(grant.target_session_id, target);
}

#[test]
fn attachment_and_workspace_content_urls_percent_encode_utf8_and_query_params() {
    let session = gatehouse_wire::SessionId::new();
    let att_id = gatehouse_wire::RequestId::new();
    let url = crate::attachment_upload_url(
        session,
        "日本語 report & 1.pdf",
        Some(att_id),
        Some(&"a".repeat(64)),
    );
    assert!(url.starts_with(&format!("/api/v1/sessions/{session}/attachments?filename=")));
    assert!(url.contains("%E6%97%A5%E6%9C%AC%E8%AA%9E"));
    assert!(url.contains(&format!("attachment_id={att_id}")));
    assert!(url.contains("expected_sha256="));

    assert_eq!(
        crate::attachment_download_url(session, att_id, false),
        format!("/api/v1/sessions/{session}/attachments/{att_id}")
    );
    assert_eq!(
        crate::attachment_download_url(session, att_id, true),
        format!("/api/v1/sessions/{session}/attachments/{att_id}?download=1")
    );
    let content = crate::workspace_content_url(session, "docs/spec & notes.pdf", true);
    assert!(content.starts_with(&format!(
        "/api/v1/sessions/{session}/filesystem/content?path="
    )));
    assert!(content.contains("download=1"));
}

#[test]
fn speak_voice_posts_with_csrf_returns_audio_and_fires_unauthenticated_callback() {
    let req = gatehouse_wire::VoiceSpeakRequest {
        text: "Tests passed.".into(),
        voice: Some("af_heart".into()),
        speed: Some(1.0),
        format: None,
    };
    let client = Client::with_transport(
        MockTransport::with_bytes_response(Ok(ApiBytesResponse {
            status: 200,
            content_type: Some("audio/mpeg".into()),
            body: b"ID3-audio".to_vec(),
        })),
        Some("csrf-token-1".into()),
    );
    let audio = poll_once(client.speak_voice(&req)).unwrap();
    assert_eq!(audio.content_type, "audio/mpeg");
    assert_eq!(audio.bytes, b"ID3-audio");

    // Missing CSRF fails locally as Unauthenticated.
    let no_csrf = Client::with_transport(MockTransport::default(), None);
    assert_eq!(
        poll_once(no_csrf.speak_voice(&req)).unwrap_err(),
        ApiError::Unauthenticated
    );

    // 401 from server triggers on_unauthenticated callback.
    let fired = Rc::new(Cell::new(false));
    let client_401 = Client::with_transport(
        MockTransport::with_bytes_response(Ok(ApiBytesResponse {
            status: 401,
            content_type: Some("application/json".into()),
            body: b"{}".to_vec(),
        })),
        Some("csrf-token-1".into()),
    );
    let flag = fired.clone();
    client_401.set_on_unauthenticated(Rc::new(move || flag.set(true)));
    assert_eq!(
        poll_once(client_401.speak_voice(&req)).unwrap_err(),
        ApiError::Unauthenticated
    );
    assert!(fired.get());
}

#[test]
fn preview_client_validates_requests_and_decodes_responses() {
    use gatehouse_wire::{
        CreatePreviewRequest, PreviewTunnel, PreviewTunnelList, RequestId, SessionId,
    };

    let session = SessionId::new();
    let preview_id = RequestId::new();
    let tunnel = PreviewTunnel {
        preview_id,
        session_id: session,
        port: 5173,
        path: "/dashboard".into(),
        url: "https://preview.example/p/token/dashboard".into(),
        created_at: 1_781_533_800,
        expires_at: 1_781_536_800,
    };
    let list = PreviewTunnelList {
        items: vec![tunnel.clone()],
        available: true,
        unavailable_reason: None,
    };

    let transport = MockTransport::default();
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&list).expect("serialize preview list"),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&tunnel).expect("serialize preview tunnel"),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 204,
        body: String::new(),
    }));

    let client = Client::with_transport(transport, Some("csrf-tok".into()));

    let fetched = poll_once(client.list_previews(session)).expect("list previews");
    assert!(fetched.available);
    assert_eq!(fetched.items, vec![tunnel.clone()]);

    let created = poll_once(client.create_preview(
        session,
        &CreatePreviewRequest {
            port: 5173,
            path: Some("/dashboard".into()),
        },
    ))
    .expect("create preview");
    assert_eq!(created, tunnel);

    poll_once(client.delete_preview(session, preview_id)).expect("delete preview");

    // Privileged port and traversal path fail validation before hitting transport.
    assert_eq!(
        poll_once(client.create_preview(
            session,
            &CreatePreviewRequest {
                port: 80,
                path: Some("/".into()),
            },
        ))
        .unwrap_err(),
        ApiError::Invalid
    );
    assert_eq!(
        poll_once(client.create_preview(
            session,
            &CreatePreviewRequest {
                port: 3000,
                path: Some("//evil.example".into()),
            },
        ))
        .unwrap_err(),
        ApiError::Invalid
    );
}

fn sample_egress_rule() -> gatehouse_wire::EgressRule {
    use gatehouse_wire::{
        DestinationPattern, EgressAction, EgressMatch, EgressRule, HttpMethod, PathPattern,
        ServiceProtocol,
    };
    EgressRule {
        id: "rule-allow-gh".into(),
        label: "Allow GitHub".into(),
        enabled: true,
        matcher: EgressMatch {
            destination: DestinationPattern::Host {
                name: "api.github.com".into(),
            },
            protocol: ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![HttpMethod::Get],
            paths: vec![PathPattern::Prefix {
                value: "/repos/".into(),
            }],
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn egress_client_methods_validate_inputs_and_decode_responses() {
    use gatehouse_wire::{
        EgressPresetSummary, EgressSimulateRequest, EgressSimulateResult, EgressTrafficDecision,
        HttpMethod, NetworkPolicyDefinition, NetworkPolicyMode, PromoteTrafficRuleRequest,
        ServiceProtocol, SessionId, TlsInspection,
    };

    let session = SessionId::new();
    let sim_res = EgressSimulateResult {
        decision: EgressTrafficDecision::Injected,
        matched_rule_id: Some("rule-gh".into()),
        matched_rule_label: Some("GitHub API".into()),
        canonical_path: Some("/repos/org/repo/pulls".into()),
        injected_slots: vec!["github_token".into()],
        requires_tls_interception: true,
        reason: "Matched GitHub API rule.".into(),
        near_misses: Vec::new(),
    };
    let rule = sample_egress_rule();
    let versioned_policy = crate::Versioned {
        revision: 3,
        value: NetworkPolicyDefinition {
            id: "policy-1".into(),
            label: "Default".into(),
            enabled: true,
            mode: NetworkPolicyMode::DefaultDeny,
            allow: Vec::new(),
            deny: Vec::new(),
            tls: TlsInspection::Intercept,
            rules: vec![rule.clone()],
            placement: gatehouse_wire::EgressPlacement::Auto,
            socks5_enabled: false,
            websocket_enabled: false,
            upstream_proxy: None,
            audit_mode: gatehouse_wire::EgressAuditMode::Standard,
            upstream_ca_pems: Vec::new(),
        },
    };
    let presets = vec![EgressPresetSummary {
        id: "github_api".into(),
        label: "GitHub API".into(),
        category: "Source Control".into(),
        description: "Injects Bearer token.".into(),
        credential_slots: vec!["github_token".into()],
        rules: vec![rule.clone()],
    }];

    let transport = MockTransport::default();
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&sim_res).unwrap(),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&versioned_policy).unwrap(),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: r#"{"ok":true}"#.to_owned(),
    }));
    transport.responses.borrow_mut().push_back(Ok(ApiResponse {
        status: 200,
        body: serde_json::to_string(&presets).unwrap(),
    }));

    let client = Client::with_transport(transport, Some("csrf-tok".into()));
    let got_sim = poll_once(client.simulate_network_policy(
        &gatehouse_wire::SimulatePolicyRequest {
            policy_id: Some("policy-1".into()),
            expected_revision: None,
            draft: None,
            request: EgressSimulateRequest {
                host: "api.github.com".into(),
                port: 443,
                protocol: ServiceProtocol::Https,
                method: Some(HttpMethod::Get),
                path: Some("/repos/org/repo/pulls".into()),
                ssh_user: None,
                ssh_key_purpose: None,
                resolved_ips: Vec::new(),
            },
        },
    ))
    .unwrap();
    assert_eq!(got_sim, sim_res);

    let promote = PromoteTrafficRuleRequest {
        policy_id: "policy-1".into(),
        rule,
        apply_to_session: true,
    };
    let promoted = poll_once(client.promote_policy_rule_from_event("policy-1", &promote)).unwrap();
    assert_eq!(promoted.revision, 3);

    poll_once(client.session_quick_rule(session, &promote)).unwrap();
    let got_presets = poll_once(client.network_presets()).unwrap();
    assert_eq!(got_presets.len(), 1);
    assert_eq!(got_presets[0].id, "github_api");

    // Invalid port is rejected before hitting transport.
    assert_eq!(
        poll_once(
            client.simulate_network_policy(&gatehouse_wire::SimulatePolicyRequest {
                policy_id: Some("policy-1".into()),
                expected_revision: None,
                draft: None,
                request: EgressSimulateRequest {
                    host: "api.github.com".into(),
                    port: 0,
                    protocol: ServiceProtocol::Https,
                    method: None,
                    path: None,
                    ssh_user: None,
                    ssh_key_purpose: None,
                    resolved_ips: Vec::new(),
                },
            })
        )
        .unwrap_err(),
        ApiError::Invalid
    );
}
