use super::{
    config::Error,
    setup::{Setup, ensure_private},
};
use mochiba_enrollment::EnrollmentService as _;
use mochiba_state::{Gatehouse, Principal};
use orch_control::InstalledIdentity;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
struct Rotation {
    old_machine: String,
    new_machine: String,
    stage: String,
    archive: String,
}
pub(super) async fn prepare(
    server: &Gatehouse,
    old_machine: String,
    identity: &InstalledIdentity,
    stage: &Path,
) -> Result<(), Error> {
    let record = Rotation {
        old_machine,
        new_machine: identity.identity.binding.orchestrator_id.to_string(),
        stage: stage
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("invalid enrollment stage")?
            .into(),
        archive: gatehouse_wire::RequestId::new().to_string(),
    };
    let previous = server.store.get("dev_rotation", "local").await?;
    if previous.as_ref().is_some_and(|doc| !doc.value.is_null()) {
        return Err("development identity rotation already pending".into());
    }
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "dev_rotation".into(),
            id: "local".into(),
            expected_revision: previous.map(|doc| doc.revision),
            value: Some(serde_json::to_value(record)?),
        }])
        .await?;
    Ok(())
}

pub(super) async fn resume(
    server: &Gatehouse,
    admin: &Principal,
    setup: &Setup,
    directory: &Path,
    endpoint: &str,
) -> Result<Option<InstalledIdentity>, Error> {
    let Some(document) = server.store.get("dev_rotation", "local").await? else {
        return Ok(None);
    };
    let Some(rotation): Option<Rotation> = serde_json::from_value(document.value)? else {
        return Ok(None);
    };
    for id in [
        &rotation.old_machine,
        &rotation.new_machine,
        &rotation.archive,
    ] {
        let _: gatehouse_wire::RequestId = id.parse()?;
    }
    if !rotation.stage.starts_with("worker-enrolling-")
        || rotation.stage.contains(['/', '\\'])
        || rotation.stage.contains("..")
    {
        return Err("invalid development enrollment stage".into());
    }
    let identity_path = directory.join("worker-identity");
    let stage = directory.join(&rotation.stage);
    let identity = orch_control::load_identity(if stage.exists() {
        &stage
    } else {
        &identity_path
    })?;
    if identity.endpoint != endpoint
        || identity.identity.binding.profile_id != setup.profile_id
        || identity.identity.binding.orchestrator_id.to_string() != rotation.new_machine
    {
        return Err("replacement development identity changed".into());
    }
    let replacement = server
        .store
        .get("machines", &rotation.new_machine)
        .await?
        .ok_or("replacement development machine missing")?;
    let replacement: mochiba_state::Machine = serde_json::from_value(replacement.value)?;
    if replacement.is_revoked
        || replacement.is_draining
        || replacement.fingerprint != identity.identity.fingerprint_sha256
    {
        return Err("replacement development identity revoked or replaced".into());
    }
    let archive = directory.join("retired-workers").join(rotation.archive);
    ensure_private(&archive)?;
    if stage.exists() {
        if identity_path.exists() {
            if archive.join("identity").exists() {
                return Err("ambiguous development identity rotation".into());
            }
            std::fs::rename(&identity_path, archive.join("identity"))?;
        }
        std::fs::rename(&stage, &identity_path)?;
    }
    let control = directory.join("control");
    if control.exists() {
        if archive.join("control").exists() {
            return Err("ambiguous development replay archive".into());
        }
        std::fs::rename(control, archive.join("control"))?;
    }
    std::fs::File::open(&archive)?.sync_all()?;
    std::fs::File::open(directory)?.sync_all()?;
    server.revoke_machine(admin, &rotation.old_machine).await?;
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "dev_rotation".into(),
            id: "local".into(),
            expected_revision: Some(document.revision),
            value: Some(serde_json::Value::Null),
        }])
        .await?;
    Ok(Some(identity))
}
