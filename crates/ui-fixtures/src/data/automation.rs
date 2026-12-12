use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressAuditMode, EgressMatch, EgressPlacement,
    EgressPresetSummary, EgressRule, EgressSimulateResult, EgressTrafficDecision,
    EgressTrafficEvent, GitSshMatch, HttpMethod, InjectionPlacement, InjectionSpec,
    NetworkPolicyDefinition, NetworkPolicyMode, NetworkRule, PathPattern, PlaceholderFormat,
    RuntimeBackend, RuntimePlacement, ServiceProtocol, SshHostKeyProbeResult, SshKeyPurpose,
    TlsInspection, TunnelDefinition, TunnelRoute,
};
use serde::Serialize;
use uuid::Uuid;
use wire_workers::{WorkerBackend, WorkerLease, WorkerLeaseState, WorkerTemplate};
use wire_workflows::{
    Schedule, StepEvidence, Workflow, WorkflowDefinition, WorkflowPage, WorkflowRun,
    WorkflowStatus, WorkflowTarget,
};

use crate::data::common::{
    CLOCK_EPOCH_MS, CLOCK_EPOCH_SECS, SAMPLE_ALLOW_POLICY_ID, SAMPLE_POLICY_ID,
    SAMPLE_PROMPT_POLICY_ID, SAMPLE_TUNNEL_ID, Versioned, actor_id, lease_uuid, profile_id,
    request_id, session_id, turn_id, workflow_run_id,
};

#[derive(Debug, Clone, Serialize)]
pub struct LeasePage {
    pub items: Vec<WorkerLease>,
    pub next: Option<String>,
}

pub fn sample_workflow() -> Workflow {
    Workflow {
        id: request_id(),
        revision: 2,
        definition: WorkflowDefinition {
            name: "Nightly test sweep".to_owned(),
            source_session: session_id(),
            target: WorkflowTarget::FreshSession,
            steps: vec![
                "Run workspace unit tests and summarize any regressions.".to_owned(),
                "Check formatting and clippy warnings.".to_owned(),
            ],
            schedule: Some(Schedule {
                start_at: 0,
                interval_seconds: None,
                cron: Some("0 9 * * 1-5".to_owned()),
                timezone: Some("UTC".to_owned()),
            }),
        },
        is_archived: false,
        is_paused: false,
        next_at: Some(CLOCK_EPOCH_SECS + 3_600),
        active_run: None,
        has_webhook: true,
    }
}

pub fn workflows_page(populated: bool) -> WorkflowPage<Workflow> {
    WorkflowPage {
        items: if populated {
            vec![sample_workflow()]
        } else {
            Vec::new()
        },
        next: None,
    }
}

pub fn workflow_runs(populated: bool) -> WorkflowPage<WorkflowRun> {
    let items = if populated {
        vec![WorkflowRun {
            id: workflow_run_id(),
            workflow: request_id(),
            name: "Nightly test sweep".to_owned(),
            steps: vec![
                "Run workspace unit tests and summarize any regressions.".to_owned(),
                "Check formatting and clippy warnings.".to_owned(),
            ],
            status: WorkflowStatus::Completed,
            started_at: CLOCK_EPOCH_SECS.saturating_sub(7_200),
            finished_at: Some(CLOCK_EPOCH_SECS.saturating_sub(7_020)),
            session: session_id(),
            evidence: vec![StepEvidence {
                index: 0,
                session: session_id(),
                turn: turn_id(),
                sent_at: CLOCK_EPOCH_SECS.saturating_sub(7_200),
                finished_at: Some(CLOCK_EPOCH_SECS.saturating_sub(7_080)),
                success: Some(true),
            }],
            detail: None,
            trigger: wire_workflows::WorkflowTrigger::Scheduled,
        }]
    } else {
        Vec::new()
    };
    WorkflowPage { items, next: None }
}

type WorkerTemplateSpec = (
    &'static str,
    WorkerBackend,
    Option<&'static str>,
    u16,
    u64,
    RuntimeBackend,
    RuntimePlacement,
    &'static str,
);

const WORKER_TEMPLATE_SPECS: &[WorkerTemplateSpec] = &[
    (
        "k8s-pod-runner",
        WorkerBackend::Kubernetes,
        None,
        4,
        3_600,
        RuntimeBackend::Kubernetes,
        RuntimePlacement::KubernetesPod,
        "Ephemeral Kubernetes pod orchestrator for isolated cluster runs.",
    ),
    (
        "kvm-docker",
        WorkerBackend::Libvirt,
        None,
        4,
        7_200,
        RuntimeBackend::Docker,
        RuntimePlacement::VirtualMachine,
        "Transient KVM virtual machine running Docker session containers.",
    ),
    (
        "fc-local",
        WorkerBackend::Firecracker,
        None,
        2,
        1_800,
        RuntimeBackend::Local,
        RuntimePlacement::VirtualMachine,
        "Dedicated Firecracker microVM executing local processes inside the guest.",
    ),
    (
        "linux-small",
        WorkerBackend::Firemage,
        None,
        4,
        3_600,
        RuntimeBackend::Firemage,
        RuntimePlacement::VirtualMachine,
        "Firemage microVM template for isolated Linux sessions.",
    ),
    (
        "docker-local",
        WorkerBackend::Docker,
        None,
        2,
        3_600,
        RuntimeBackend::Local,
        RuntimePlacement::SharedContainer,
        "Single-host Docker container orchestrator running local sessions.",
    ),
    (
        "podman-local",
        WorkerBackend::Podman,
        None,
        2,
        3_600,
        RuntimeBackend::Local,
        RuntimePlacement::SharedContainer,
        "Single-host Podman container orchestrator running local sessions.",
    ),
    (
        "ssh-linux-host",
        WorkerBackend::Ssh,
        None,
        2,
        3_600,
        RuntimeBackend::Local,
        RuntimePlacement::Host,
        "Ephemeral SSH host orchestrator running zero-secret local sessions.",
    ),
    (
        "proxmox-vm",
        WorkerBackend::External,
        Some("proxmox"),
        4,
        3_600,
        RuntimeBackend::Docker,
        RuntimePlacement::VirtualMachine,
        "External bridge provisioning Proxmox VE virtual machines.",
    ),
    (
        "aws-ec2-docker",
        WorkerBackend::AwsEc2,
        None,
        4,
        3_600,
        RuntimeBackend::Docker,
        RuntimePlacement::VirtualMachine,
        "Ephemeral AWS EC2 instance running Docker sessions over Gatehouse egress.",
    ),
    (
        "boat-microvm",
        WorkerBackend::Boat,
        None,
        4,
        3_600,
        RuntimeBackend::Local,
        RuntimePlacement::VirtualMachine,
        "Cloud boat.dev microVM executing zero-secret local sessions.",
    ),
];

pub fn worker_templates(populated: bool) -> Vec<WorkerTemplate> {
    if !populated {
        return Vec::new();
    }
    WORKER_TEMPLATE_SPECS
        .iter()
        .map(
            |&(id, backend, provider, capacity, lifetime_seconds, runtime, placement, desc)| {
                WorkerTemplate {
                    id: id.to_owned(),
                    profile_id: profile_id(),
                    backend,
                    display_provider: provider.map(str::to_owned),
                    capacity,
                    lifetime_seconds,
                    runtime_backend: Some(runtime),
                    placement: Some(placement),
                    description: Some(desc.to_owned()),
                }
            },
        )
        .collect()
}

pub fn worker_leases(populated: bool) -> LeasePage {
    let items = if populated {
        vec![
            WorkerLease {
                session_id: Some(session_id()),
                id: lease_uuid(),
                owner: actor_id(),
                template_id: "linux-small".to_owned(),
                profile_id: profile_id(),
                machine_id: "worker-alpha".to_owned(),
                expires_at: CLOCK_EPOCH_SECS + 1_800,
                state: WorkerLeaseState::Ready,
            },
            WorkerLease {
                session_id: None,
                id: Uuid::parse_str("01960000-0000-7000-8000-000000000502")
                    .expect("static UUIDv7 second lease id"),
                owner: actor_id(),
                template_id: "k8s-pod-runner".to_owned(),
                profile_id: profile_id(),
                machine_id: "worker-k3s-ephemeral".to_owned(),
                expires_at: CLOCK_EPOCH_SECS + 3_300,
                state: WorkerLeaseState::Enrolling,
            },
        ]
    } else {
        Vec::new()
    };
    LeasePage { items, next: None }
}

fn sample_egress_rules() -> Vec<EgressRule> {
    vec![
        EgressRule {
            id: "rule-anthropic-api".to_owned(),
            label: "Anthropic API".to_owned(),
            enabled: true,
            matcher: EgressMatch {
                destination: DestinationPattern::Host {
                    name: "api.anthropic.com".to_owned(),
                },
                protocol: ServiceProtocol::Https,
                ports: vec![443],
                methods: vec![HttpMethod::Post, HttpMethod::Get],
                paths: vec![PathPattern::Prefix {
                    value: "/v1/".to_owned(),
                }],
                git_ssh: None,
            },
            action: EgressAction::InterceptAndInject {
                injections: vec![InjectionSpec {
                    credential_slot: "anthropic_api".to_owned(),
                    placement: InjectionPlacement::Header {
                        name: "x-api-key".to_owned(),
                        prefix: None,
                    },
                    placeholder_format: PlaceholderFormat::AnthropicApiKey,
                    scrub_response: true,
                }],
            },
            upstream_ca_pem: None,
            upstream_proxy: None,
        },
        EgressRule {
            id: "rule-github-ssh".to_owned(),
            label: "GitHub Git SSH".to_owned(),
            enabled: true,
            matcher: EgressMatch {
                destination: DestinationPattern::Host {
                    name: "github.com".to_owned(),
                },
                protocol: ServiceProtocol::GitSsh,
                ports: vec![22],
                methods: Vec::new(),
                paths: Vec::new(),
                git_ssh: Some(GitSshMatch {
                    allowed_users: vec!["git".to_owned()],
                    known_hosts:
                        "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl"
                            .to_owned(),
                    allow_unbound_host_key: false,
                    key_purpose: SshKeyPurpose::SshAuth,
                    url_aliases: vec!["git@github.com:".to_owned()],
                }),
            },
            action: EgressAction::InterceptAndInject {
                injections: vec![InjectionSpec {
                    credential_slot: "github_ssh".to_owned(),
                    placement: InjectionPlacement::GitSshAgent,
                    placeholder_format: PlaceholderFormat::Opaque,
                    scrub_response: false,
                }],
            },
            upstream_ca_pem: None,
            upstream_proxy: None,
        },
    ]
}

pub fn network_policies(populated: bool) -> Vec<Versioned<NetworkPolicyDefinition>> {
    if !populated {
        return Vec::new();
    }
    vec![
        Versioned {
            revision: 2,
            value: NetworkPolicyDefinition {
                id: SAMPLE_POLICY_ID.to_owned(),
                label: "Model API egress".to_owned(),
                enabled: true,
                mode: NetworkPolicyMode::DefaultDeny,
                allow: vec![NetworkRule {
                    destination: DestinationPattern::Host {
                        name: "api.example.invalid".to_owned(),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                }],
                deny: vec![NetworkRule {
                    destination: DestinationPattern::Ip {
                        address: IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
                    },
                    protocol: ServiceProtocol::Tcp,
                    ports: vec![80, 443],
                }],
                tls: TlsInspection::Intercept,
                rules: sample_egress_rules(),
                placement: EgressPlacement::Gatehouse,
                socks5_enabled: true,
                websocket_enabled: true,
                upstream_proxy: None,
                audit_mode: EgressAuditMode::Standard,
                upstream_ca_pems: Vec::new(),
            },
        },
        Versioned {
            revision: 1,
            value: NetworkPolicyDefinition {
                id: SAMPLE_ALLOW_POLICY_ID.to_owned(),
                label: "Public web with internal deny".to_owned(),
                enabled: true,
                mode: NetworkPolicyMode::DefaultAllow,
                allow: Vec::new(),
                deny: vec![NetworkRule {
                    destination: DestinationPattern::Subdomains {
                        suffix: "internal.example.invalid".to_owned(),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                }],
                tls: TlsInspection::Passthrough,
                rules: Vec::new(),
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: Vec::new(),
            },
        },
        Versioned {
            revision: 3,
            value: NetworkPolicyDefinition {
                id: SAMPLE_PROMPT_POLICY_ID.to_owned(),
                label: "Prompted egress".to_owned(),
                enabled: true,
                mode: NetworkPolicyMode::Prompt,
                allow: vec![NetworkRule {
                    destination: DestinationPattern::Host {
                        name: "api.example.invalid".to_owned(),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                }],
                deny: vec![NetworkRule {
                    destination: DestinationPattern::Ip {
                        address: IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
                    },
                    protocol: ServiceProtocol::Tcp,
                    ports: vec![80, 443],
                }],
                tls: TlsInspection::Passthrough,
                rules: Vec::new(),
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: Vec::new(),
            },
        },
    ]
}

pub fn tunnels(populated: bool) -> Vec<Versioned<TunnelDefinition>> {
    if !populated {
        return Vec::new();
    }
    vec![Versioned {
        revision: 1,
        value: TunnelDefinition {
            id: SAMPLE_TUNNEL_ID.to_owned(),
            label: "Internal Git forge".to_owned(),
            enabled: true,
            host: "git.example.invalid".to_owned(),
            port: 443,
            protocol: ServiceProtocol::Https,
            route: TunnelRoute::Gatehouse,
            policy_id: SAMPLE_POLICY_ID.to_owned(),
            policy_revision: 2,
            allowed_profiles: BTreeSet::from([profile_id()]),
        },
    }]
}

type PresetSpec = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    usize,
);

const EGRESS_PRESET_SPECS: &[PresetSpec] = &[
    (
        "anthropic_api",
        "Anthropic API",
        "AI Providers",
        "Injects x-api-key for api.anthropic.com requests.",
        &["anthropic_api"],
        0,
    ),
    (
        "openai_api",
        "OpenAI API",
        "AI Providers",
        "Injects Bearer token for api.openai.com requests.",
        &["openai_api"],
        0,
    ),
    (
        "gemini_api",
        "Gemini API",
        "AI Providers",
        "Injects x-goog-api-key for generativelanguage.googleapis.com.",
        &["gemini_api"],
        0,
    ),
    (
        "aws_bedrock",
        "AWS Bedrock",
        "AI Providers",
        "Signs region-scoped Bedrock runtime requests with SigV4.",
        &["aws_bedrock"],
        0,
    ),
    (
        "github_api",
        "GitHub API & HTTPS Git",
        "Source Control",
        "Injects Bearer token for GitHub API and Git HTTPS.",
        &["github_token"],
        0,
    ),
    (
        "github_ssh",
        "GitHub Git SSH",
        "Source Control",
        "Filtered SSH agent proxy for github.com.",
        &["github_ssh"],
        1,
    ),
    (
        "gitlab_api_ssh",
        "GitLab API & Git SSH",
        "Source Control",
        "PRIVATE-TOKEN header on gitlab.com /api/v4/ and filtered SSH agent.",
        &["gitlab_token", "gitlab_ssh"],
        1,
    ),
    (
        "forgejo_ssh",
        "Forgejo API & Git SSH",
        "Source Control",
        "Token header on Forgejo /api/v1/ and filtered SSH agent.",
        &["forgejo_token", "forgejo_ssh"],
        1,
    ),
    (
        "crates_io",
        "crates.io",
        "Packages",
        "Read-only Cargo index and crate downloads.",
        &[],
        0,
    ),
    (
        "npm_registry",
        "npm Registry",
        "Packages",
        "Read-only npm package metadata and tarballs.",
        &[],
        0,
    ),
    (
        "pypi",
        "PyPI",
        "Packages",
        "Read-only PyPI simple index and wheel downloads.",
        &[],
        0,
    ),
    (
        "docker_hub",
        "Docker / GHCR / OCI",
        "Containers",
        "Pull-only access to Docker Hub and GHCR v2 endpoints.",
        &[],
        0,
    ),
];

pub fn egress_presets() -> Vec<EgressPresetSummary> {
    let base_rules = network_policies(true)[0].value.rules.clone();
    EGRESS_PRESET_SPECS
        .iter()
        .map(|&(id, label, cat, desc, slots, idx)| EgressPresetSummary {
            id: id.to_owned(),
            label: label.to_owned(),
            category: cat.to_owned(),
            description: desc.to_owned(),
            credential_slots: slots.iter().map(|s| (*s).to_owned()).collect(),
            rules: vec![base_rules[idx].clone()],
        })
        .collect()
}

pub fn egress_simulate_result() -> EgressSimulateResult {
    EgressSimulateResult {
        decision: EgressTrafficDecision::Injected,
        matched_rule_id: Some("rule-anthropic-api".to_owned()),
        matched_rule_label: Some("Anthropic API".to_owned()),
        canonical_path: Some("/v1/messages".to_owned()),
        injected_slots: vec!["anthropic_api".to_owned()],
        requires_tls_interception: true,
        reason: "Matched credential injection rule.".to_owned(),
        near_misses: Vec::new(),
    }
}

pub fn ssh_host_key_probe_result() -> SshHostKeyProbeResult {
    SshHostKeyProbeResult {
        host: "github.com".to_owned(),
        port: 22,
        key_type: "ssh-ed25519".to_owned(),
        fingerprint_sha256: "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU".to_owned(),
        known_hosts_line: "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl".to_owned(),
    }
}

pub fn egress_traffic_events() -> Vec<EgressTrafficEvent> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    vec![
        EgressTrafficEvent {
            event_id: "egress-evt-001".to_owned(),
            session_id: session_id(),
            timestamp_unix_ms: base_ms.saturating_sub(9_000),
            host: "api.anthropic.com".to_owned(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some("POST".to_owned()),
            path: Some("/v1/messages".to_owned()),
            decision: EgressTrafficDecision::Injected,
            matched_rule_id: Some("rule-anthropic-api".to_owned()),
            matched_rule_label: Some("Anthropic API".to_owned()),
            credential_slot: Some("anthropic_api".to_owned()),
            status_code: Some(200),
            bytes_sent: 1_820,
            bytes_received: 12_400,
            latency_ms: 215,
            reason: None,
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Gatehouse,
        },
        EgressTrafficEvent {
            event_id: "egress-evt-002".to_owned(),
            session_id: session_id(),
            timestamp_unix_ms: base_ms.saturating_sub(7_000),
            host: "github.com".to_owned(),
            port: 22,
            protocol: ServiceProtocol::GitSsh,
            method: None,
            path: None,
            decision: EgressTrafficDecision::GitSshSigned,
            matched_rule_id: Some("rule-github-ssh".to_owned()),
            matched_rule_label: Some("GitHub Git SSH".to_owned()),
            credential_slot: Some("github_ssh".to_owned()),
            status_code: None,
            bytes_sent: 412,
            bytes_received: 1_024,
            latency_ms: 64,
            reason: Some("Host-bound SSH auth signed in Gatehouse.".to_owned()),
            ssh_user: Some("git".to_owned()),
            ssh_key_fingerprint: Some(
                "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s".to_owned(),
            ),
            placement: EgressPlacement::Gatehouse,
        },
        EgressTrafficEvent {
            event_id: "egress-evt-003".to_owned(),
            session_id: session_id(),
            timestamp_unix_ms: base_ms.saturating_sub(5_000),
            host: "pastebin.example.invalid".to_owned(),
            port: 443,
            protocol: ServiceProtocol::Https,
            method: Some("POST".to_owned()),
            path: Some("/api/paste".to_owned()),
            decision: EgressTrafficDecision::PlaceholderLeakBlocked,
            matched_rule_id: None,
            matched_rule_label: None,
            credential_slot: Some("anthropic_api".to_owned()),
            status_code: Some(403),
            bytes_sent: 0,
            bytes_received: 0,
            latency_ms: 2,
            reason: Some(
                "Outbound request body contained session placeholder for non-matching host."
                    .to_owned(),
            ),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Gatehouse,
        },
        EgressTrafficEvent {
            event_id: "egress-evt-004".to_owned(),
            session_id: session_id(),
            timestamp_unix_ms: base_ms.saturating_sub(3_000),
            host: "169.254.169.254".to_owned(),
            port: 80,
            protocol: ServiceProtocol::Socks5,
            method: None,
            path: None,
            decision: EgressTrafficDecision::Denied,
            matched_rule_id: Some("legacy-deny".to_owned()),
            matched_rule_label: Some("Metadata deny".to_owned()),
            credential_slot: None,
            status_code: Some(403),
            bytes_sent: 0,
            bytes_received: 0,
            latency_ms: 1,
            reason: Some("Link-local address blocked by anti-SSRF filter.".to_owned()),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: EgressPlacement::Gatehouse,
        },
    ]
}
