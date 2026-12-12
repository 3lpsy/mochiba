use deployer::DeployError;
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct MachineConfigPayload {
    pub(super) vcpu_count: u8,
    pub(super) mem_size_mib: u32,
    pub(super) smt: bool,
    pub(super) track_dirty_pages: bool,
}

#[derive(Serialize)]
pub(super) struct BootSourcePayload<'a> {
    pub(super) kernel_image_path: &'a str,
    pub(super) boot_args: &'a str,
}

#[derive(Serialize)]
pub(super) struct DrivePayload<'a> {
    pub(super) drive_id: &'a str,
    pub(super) path_on_host: &'a str,
    pub(super) is_root_device: bool,
    pub(super) is_read_only: bool,
}

#[derive(Serialize)]
pub(super) struct NetworkInterfacePayload<'a> {
    pub(super) iface_id: &'a str,
    pub(super) host_dev_name: &'a str,
    pub(super) guest_mac: &'a str,
}

#[derive(Serialize)]
pub(super) struct ActionPayload {
    pub(super) action_type: &'static str,
}

pub(super) fn ensure_api_path(path: &str) -> Result<(), DeployError> {
    let valid = path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains(['?', '#', '\\', '\0'])
        && !path.split('/').any(|part| part == "." || part == "..")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_".contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(DeployError::Invalid)
    }
}

pub(super) fn ensure_identifier(value: &str) -> Result<(), DeployError> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(DeployError::Invalid)
    }
}
