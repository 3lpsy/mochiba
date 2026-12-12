use gatehouse_wire::{RuntimeCapability, StartSessionEnvelope};
use mochiba_state::{Machine, Profile, ServerError};
use std::collections::BTreeSet;

pub(super) fn ensure_placement_machine(
    machine: &Machine,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    network_capabilities: &BTreeSet<RuntimeCapability>,
) -> Result<(), ServerError> {
    if machine.is_revoked
        || machine.is_draining
        || machine.connection_id.is_none()
        || machine.profile_id != profile.id
        || machine.expires_at <= mochiba_state::service::now()
        || machine.last_heartbeat + 60 < mochiba_state::service::now()
        || !envelope
            .request
            .options
            .runtime
            .required
            .is_subset(&machine.capabilities)
        || !network_capabilities.is_subset(&machine.capabilities)
    {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}

pub(super) fn ensure_placement_storage(
    machine: &Machine,
    storage_id: Option<&str>,
) -> Result<(), ServerError> {
    if storage_id.is_some_and(|id| !machine.shared_storage_roots.contains_key(id)) {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}
pub(super) fn ensure_unmanaged_paths(envelope: &StartSessionEnvelope) -> Result<(), ServerError> {
    if std::iter::once(&envelope.request.workspace)
        .chain(&envelope.request.options.additional_directories)
        .any(|path| {
            std::path::Path::new(path)
                .components()
                .any(|part| part.as_os_str() == ".gatehouse-workspaces")
        })
    {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}
