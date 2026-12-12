/// The instrumentation scope of every span this crate starts. The exporter drops any other.
pub const SCOPE: &str = "gatehouse.explicit";

/// A unit of work worth a span. The list is closed: a span is named by one of these and by
/// nothing a request, a prompt or a transcript supplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// A session admitted and its start queued for an orchestrator.
    SessionCreate,
    /// A command for a running session queued for its orchestrator.
    SessionDispatch,
    /// A session's end queued for its orchestrator.
    SessionEnd,
    /// A revoked grant enforced on one session.
    SessionRevoke,
    /// One orchestrator report about a session applied by the server.
    SessionReport,
    /// The orchestrator's side of a session: launch, one command, teardown.
    SessionStart,
    SessionCommand,
    SessionCleanup,
    /// One filesystem request the orchestrator served for a session, named by its kind.
    SessionFilesystem,
    /// The runtime cleanup of an ended session and its children confirmed, after the request.
    SessionEndConfirm,
    /// A conversation's switch to another agent, and its rollback to the source when it fails.
    ConversationSwitch,
    ConversationRollback,
    /// One runtime (container, pod, VM or sandbox) launched or removed for a session.
    ContainerCreate,
    ContainerCleanup,
    /// The server's background jobs, one unit per item or per sweep.
    WorkflowAdvance,
    WorkflowCleanup,
    DelegationAdvance,
    GoalAdvance,
    FollowupDispatch,
    NotificationDeliver,
    PushDeliver,
    WorkerReconcile,
    WorkerOrphans,
    /// One periodic cleanup pass, named by its job (`attachments`, `vault_leases`, ...).
    WorkerSweep,
    /// One consistent copy of the database, job `database_copy`.
    WorkerBackup,
    /// The database brought up to date at start, and the seed file applied.
    StartupMigrations,
    StartupSeed,
    /// Outbound calls to the `OpenID` provider.
    OidcDiscovery,
    OidcToken,
    OidcUserInfo,
    /// Outbound calls to the speech services.
    SpeechSynthesize,
    SpeechTranscribe,
    /// One notification sent to a webhook or a browser push service.
    WebhookSend,
    PushSend,
    /// One call to a forge's API.
    ForgeCall,
    /// One skill source fetched.
    SkillFetch,
    /// One `git` subprocess that may reach a forge: clone, fetch or push.
    GitCommand,
    /// One secret read through a provider's command-line client.
    SecretFetch,
    /// One image registry lookup.
    RegistryFetch,
    /// One call to a worker deployer: create, destroy or list compute.
    DeployerCreate,
    DeployerDestroy,
    DeployerList,
    /// One request to the Kubernetes API.
    KubernetesRequest,
    /// One request to an agent's local server, such as the one `OpenCode` runs.
    AgentRequest,
    /// One request to an upstream MCP server.
    McpRequest,
    /// One agent-tools token rotated before or after it expires.
    McpTokenRefresh,
    /// The orchestrator's calls to the server's gateway: the control stream and unary RPCs.
    ControlConnect,
    GatewayCall,
}

impl Operation {
    pub const ALL: [Self; 48] = [
        Self::SessionCreate,
        Self::SessionDispatch,
        Self::SessionEnd,
        Self::SessionRevoke,
        Self::SessionReport,
        Self::SessionStart,
        Self::SessionCommand,
        Self::SessionCleanup,
        Self::SessionFilesystem,
        Self::SessionEndConfirm,
        Self::ConversationSwitch,
        Self::ConversationRollback,
        Self::ContainerCreate,
        Self::ContainerCleanup,
        Self::WorkflowAdvance,
        Self::WorkflowCleanup,
        Self::DelegationAdvance,
        Self::GoalAdvance,
        Self::FollowupDispatch,
        Self::NotificationDeliver,
        Self::PushDeliver,
        Self::WorkerReconcile,
        Self::WorkerOrphans,
        Self::WorkerSweep,
        Self::WorkerBackup,
        Self::StartupMigrations,
        Self::StartupSeed,
        Self::OidcDiscovery,
        Self::OidcToken,
        Self::OidcUserInfo,
        Self::SpeechSynthesize,
        Self::SpeechTranscribe,
        Self::WebhookSend,
        Self::PushSend,
        Self::ForgeCall,
        Self::SkillFetch,
        Self::GitCommand,
        Self::SecretFetch,
        Self::RegistryFetch,
        Self::DeployerCreate,
        Self::DeployerDestroy,
        Self::DeployerList,
        Self::KubernetesRequest,
        Self::AgentRequest,
        Self::McpRequest,
        Self::McpTokenRefresh,
        Self::ControlConnect,
        Self::GatewayCall,
    ];

    /// The span's name, and the `op` field of the lines logged inside it.
    pub fn name(self) -> &'static str {
        match self {
            Self::SessionCreate => "session.create",
            Self::SessionDispatch => "session.dispatch",
            Self::SessionEnd => "session.end",
            Self::SessionRevoke => "session.revoke",
            Self::SessionReport => "session.report",
            Self::SessionStart => "session.start",
            Self::SessionCommand => "session.command",
            Self::SessionCleanup => "session.cleanup",
            Self::SessionFilesystem => "session.filesystem",
            Self::SessionEndConfirm => "session.end_confirm",
            Self::ConversationSwitch => "conversation.switch",
            Self::ConversationRollback => "conversation.rollback",
            Self::ContainerCreate => "container.create",
            Self::ContainerCleanup => "container.cleanup",
            Self::WorkflowAdvance => "workflow.advance",
            Self::WorkflowCleanup => "workflow.cleanup",
            Self::DelegationAdvance => "delegation.advance",
            Self::GoalAdvance => "goal.advance",
            Self::FollowupDispatch => "followup.dispatch",
            Self::NotificationDeliver => "notification.deliver",
            Self::PushDeliver => "push.deliver",
            Self::WorkerReconcile => "worker.reconcile",
            Self::WorkerOrphans => "worker.orphans",
            Self::WorkerSweep => "worker.sweep",
            Self::WorkerBackup => "worker.backup",
            Self::StartupMigrations => "startup.migrations",
            Self::StartupSeed => "startup.seed",
            Self::OidcDiscovery => "oidc.discovery",
            Self::OidcToken => "oidc.token",
            Self::OidcUserInfo => "oidc.userinfo",
            Self::SpeechSynthesize => "speech.synthesize",
            Self::SpeechTranscribe => "speech.transcribe",
            Self::WebhookSend => "webhook.send",
            Self::PushSend => "push.send",
            Self::ForgeCall => "forge.call",
            Self::SkillFetch => "skill.fetch",
            Self::GitCommand => "git.command",
            Self::SecretFetch => "secret.fetch",
            Self::RegistryFetch => "registry.fetch",
            Self::DeployerCreate => "deployer.create",
            Self::DeployerDestroy => "deployer.destroy",
            Self::DeployerList => "deployer.list",
            Self::KubernetesRequest => "kubernetes.request",
            Self::AgentRequest => "agent.request",
            Self::McpRequest => "mcp.request",
            Self::McpTokenRefresh => "mcp.token_refresh",
            Self::ControlConnect => "control.connect",
            Self::GatewayCall => "gateway.call",
        }
    }

    /// Whether a span name is one of the vocabulary's.
    pub fn is_name(name: &str) -> bool {
        Self::ALL.iter().any(|operation| operation.name() == name)
    }

    /// The kind of service the unit calls, for one that leaves the process.
    pub fn destination(self) -> Option<&'static str> {
        match self {
            Self::OidcDiscovery | Self::OidcToken | Self::OidcUserInfo => Some("openid"),
            Self::SpeechSynthesize | Self::SpeechTranscribe => Some("speech"),
            Self::WebhookSend => Some("webhook"),
            Self::PushSend => Some("push"),
            Self::ForgeCall | Self::GitCommand => Some("forge"),
            Self::SecretFetch => Some("secrets"),
            Self::SkillFetch => Some("skills"),
            Self::RegistryFetch => Some("registry"),
            Self::DeployerCreate | Self::DeployerDestroy | Self::DeployerList => Some("deployer"),
            Self::KubernetesRequest => Some("kubernetes"),
            Self::AgentRequest => Some("agent"),
            Self::McpRequest | Self::McpTokenRefresh => Some("mcp"),
            Self::ControlConnect | Self::GatewayCall => Some("gateway"),
            _ => None,
        }
    }

    /// Every destination kind an outbound unit may name; the exporter admits only these.
    pub const DESTINATIONS: [&'static str; 13] = [
        "openid",
        "speech",
        "webhook",
        "push",
        "forge",
        "skills",
        "secrets",
        "registry",
        "deployer",
        "kubernetes",
        "agent",
        "mcp",
        "gateway",
    ];

    /// Whether an outbound call answered with `status` was answered as asked. Kubernetes reads
    /// and deletes find nothing (404) or a replaced object (409) as an outcome, not a failure.
    pub fn is_answer(self, status: u16) -> bool {
        (200..300).contains(&status)
            || (self == Self::KubernetesRequest && matches!(status, 404 | 409))
    }

    /// Whether the unit leaves the process: its span is a client's.
    pub(crate) fn is_outbound(self) -> bool {
        self.destination().is_some()
    }
}
