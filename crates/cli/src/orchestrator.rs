use std::path::PathBuf;

use crate::ConfigArgs;
use clap::{Args, Subcommand, ValueEnum};
use gatehouse_wire::HarnessKind;

#[derive(Debug, Args)]
pub struct OrchestratorArgs {
    #[command(flatten)]
    pub config: ConfigArgs,
    #[command(subcommand)]
    pub command: OrchestratorCommand,
}

#[derive(Debug, Subcommand)]
pub enum OrchestratorCommand {
    /// Run the separate development worker with scoped enrollment.
    DevWorker(crate::WorkerArgs),
    /// Enroll this machine with a bootstrap token stored in a private file.
    Enroll(crate::EnrollArgs),
    /// Connect to the Gatehouse control stream with a provisioned machine identity.
    Daemon(crate::DaemonArgs),
    /// Resolve and validate configuration without launching a harness.
    Config,
    /// Report runtime capabilities without launching a harness.
    Capabilities,
    /// Verify a configured harness executable and protocol version.
    Probe(ProbeArgs),
    /// Run one prompt through a fully supervised standalone session.
    Run(RunArgs),
}

#[derive(Debug, Args)]
pub struct ProbeArgs {
    pub harness: HarnessKind,
    #[arg(long)]
    pub acp_agent: Option<String>,
    #[arg(long, default_value_t = 5_000)]
    pub timeout_ms: u64,
    #[command(flatten)]
    pub identity: IdentityArgs,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Read only these provider credential names from the parent environment.
    #[arg(long = "credential-env")]
    pub credential_environment: Vec<String>,
    /// JSON array of versioned, hash-verified assets; never put secret values here.
    #[arg(long)]
    pub asset_manifest: Option<PathBuf>,
    #[arg(long = "require-capability")]
    pub required_capabilities: Vec<gatehouse_wire::RuntimeCapability>,
    #[arg(long, value_enum, default_value_t = CliNetwork::Unrestricted)]
    pub network: CliNetwork,
    pub harness: HarnessKind,
    #[arg(long)]
    pub acp_agent: Option<String>,
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    #[arg(long)]
    pub prompt: String,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long, value_enum, default_value_t = CliApprovalPolicy::FullAccess,
          default_value_if("harness", "antigravity", "on-request"))]
    pub approval_policy: CliApprovalPolicy,
    #[arg(long)]
    pub max_turns: Option<u32>,
    #[arg(long = "additional-directory")]
    pub additional_directories: Vec<String>,
    #[arg(long)]
    pub interactive: bool,
    #[command(flatten)]
    pub identity: IdentityArgs,
}

#[derive(Debug, Clone, Default, Args)]
pub struct IdentityArgs {
    #[arg(long, requires = "gid")]
    pub uid: Option<u32>,
    #[arg(long, requires = "uid")]
    pub gid: Option<u32>,
    #[arg(long = "supplementary-group", requires = "uid")]
    pub supplementary_groups: Vec<u32>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliApprovalPolicy {
    Untrusted,
    OnRequest,
    OnFailure,
    Never,
    FullAccess,
}

impl From<CliApprovalPolicy> for gatehouse_wire::ApprovalPolicy {
    fn from(value: CliApprovalPolicy) -> Self {
        match value {
            CliApprovalPolicy::Untrusted => Self::Untrusted,
            CliApprovalPolicy::OnRequest => Self::OnRequest,
            CliApprovalPolicy::OnFailure => Self::OnFailure,
            CliApprovalPolicy::Never => Self::Never,
            CliApprovalPolicy::FullAccess => Self::FullAccess,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliNetwork {
    Unrestricted,
    Disabled,
    Loopback,
}

impl From<CliNetwork> for gatehouse_wire::NetworkAccess {
    fn from(value: CliNetwork) -> Self {
        match value {
            CliNetwork::Unrestricted => Self::Unrestricted,
            CliNetwork::Disabled => Self::Disabled,
            CliNetwork::Loopback => Self::Loopback,
        }
    }
}
