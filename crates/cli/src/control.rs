use clap::Args;
use gatehouse_wire::ProfileId;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub struct EnrollArgs {
    #[arg(long)]
    pub endpoint: String,
    #[arg(long)]
    pub server_ca: PathBuf,
    #[arg(long)]
    pub bootstrap_token_file: PathBuf,
    #[arg(long)]
    pub machine_name: String,
    #[arg(long)]
    pub identity_dir: PathBuf,
    #[arg(long, default_value_t = 300)]
    pub timeout_seconds: u64,
}

#[derive(Debug, Args)]
pub struct DaemonArgs {
    #[arg(long, conflicts_with_all = ["endpoint", "orchestrator_id", "profile_id", "server_ca", "client_certificate", "client_key"])]
    pub identity_dir: Option<PathBuf>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub endpoint: Option<String>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub orchestrator_id: Option<String>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub profile_id: Option<ProfileId>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub server_ca: Option<PathBuf>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub client_certificate: Option<PathBuf>,
    #[arg(long, required_unless_present = "identity_dir")]
    pub client_key: Option<PathBuf>,
}
