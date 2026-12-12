//! Firecracker microVM execution backend for the Gatehouse orchestrator.

mod api;
mod backend;
mod cid;
mod config;
mod jail;
mod portforward;
mod process;
mod pty;
mod reconcile;
mod rootfs;
mod tap;
mod vsock;

pub use api::{
    BootSource, DriveConfig, FirecrackerApiClient, InstanceAction, InstanceActionType,
    InstanceInfo, MachineConfig, NetworkInterfaceConfig, VsockConfigPayload,
};
pub use backend::FirecrackerBackend;
pub use cid::CidAllocator;
pub use config::{
    BootSourceConfig, FirecrackerBackendConfig, JailerConfig, TapNetworkConfig, VsockConfig,
};
pub use jail::{SessionLayout, VmmCommand};
pub use orch_network::NetworkEnforcer;
pub use rootfs::{
    OciImageUnpacker, PreparedBootAssets, SystemOciImageUnpacker, SystemWorkspaceDriveBuilder,
    WorkspaceDriveBuilder,
};
pub use tap::{SystemTapManager, TapAllocation, TapManager};
pub use vsock::{SupervisorClient, SupervisorEvent, SupervisorRequest};

#[cfg(test)]
mod tests;
