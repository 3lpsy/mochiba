use std::{net::SocketAddr, path::PathBuf};
#[derive(Debug, clap::Args)]
pub struct DevArgs {
    #[arg(long, env = "GATEHOUSE_WORKER_TEMPLATES")]
    pub worker_templates: Option<PathBuf>,
    #[arg(long, default_value = "127.0.0.1:8081")]
    pub editor_address: SocketAddr,
    #[arg(long, default_value = "http://localhost:8081")]
    pub editor_origin: String,
    #[arg(long, default_value = "127.0.0.1:8082")]
    pub preview_address: SocketAddr,
    #[arg(long, default_value = "http://localhost:8082")]
    pub preview_origin: String,
    /// Export scoped enrollment material instead of running an embedded worker.
    #[arg(long, requires = "worker_endpoint")]
    pub remote_worker_dir: Option<PathBuf>,
    #[arg(long, requires = "remote_worker_dir")]
    pub worker_endpoint: Option<String>,
    #[arg(long, default_value = "127.0.0.1:8443")]
    pub grpc_address: SocketAddr,
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub address: SocketAddr,
    #[arg(long, default_value = "data/dev/run/gatehouse")]
    pub data_dir: PathBuf,
    #[arg(long, default_value = "data/dev/workspace")]
    pub workspace: PathBuf,
    #[arg(long, default_value = "dist")]
    pub public_dir: PathBuf,
    #[arg(long, default_value = "http://localhost:8080")]
    pub browser_origin: String,
}

#[derive(Debug, clap::Args)]
pub struct WorkerArgs {
    #[arg(long)]
    pub bootstrap_dir: PathBuf,
    #[arg(long)]
    pub data_dir: PathBuf,
    #[arg(long)]
    pub workspace: PathBuf,
}
