//! Authorized hosted repository operations.
mod config;
mod connection;
pub mod create_repo;
mod operations;
pub mod ssrf;
pub use config::{Connection, DynamicConnectionSpec, Registry, static_connection_id};
pub use connection::Error;
pub use create_repo::{
    CreateRepoParams, CreatedRepository, create_remote_repository, is_clone_host_affinity_valid,
    is_valid_repo_segment,
};
pub use gatehouse_wire::ForgeKind;
pub use ssrf::OutboundHttpPolicy;
mod diff;
mod hosted;
mod hosted_review;
mod pull;
mod review;
