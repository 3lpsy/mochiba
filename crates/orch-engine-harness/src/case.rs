//! One engine case: the isolation round trip `orch-docker` once ran as an ignored test, against
//! an offline fixture image made from this binary.

use super::{
    engine::{self, Engine},
    request::Outcome,
};
use orch_docker::{ContainerIdentityMapping, DockerBackend, DockerBackendConfig};
use orch_runtime::{ExecutionBackend, LaunchSpec, NetworkPolicy, ResourceLimits, RuntimeIdentity};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const REPOSITORY: &str = "localhost/gatehouse-engine-fixture";
const ANSWER: &[u8] = b"sandbox-roundtrip";

pub async fn run(engine: Engine, work_root: &Path) -> Outcome {
    let case = work_root.join(engine.name());
    let tag = format!("{REPOSITORY}:{}-{}", engine.name(), std::process::id());
    let mut is_imported = false;
    let result = exercise(engine, &case, &tag, &mut is_imported).await;
    let cleanup = cleanup(engine, &case, &tag, is_imported).await;
    for (stage, outcome) in [("test", &result), ("cleanup", &cleanup)] {
        if let Err(error) = outcome {
            eprintln!("{} {stage} failed: {error}", engine.name());
        }
    }
    Outcome {
        is_passed: result.is_ok(),
        is_cleaned: cleanup.is_ok(),
    }
}

async fn exercise(
    engine: Engine,
    case: &Path,
    tag: &str,
    is_imported: &mut bool,
) -> Result<(), String> {
    fs::create_dir(case).map_err(|error| format!("case directory: {error}"))?;
    engine.ensure_endpoint().await?;
    let archive = archive(case)?;
    let archive = archive.to_str().ok_or("UTF-8 work root required")?;
    engine.run(&["import", archive, tag]).await?;
    *is_imported = true;
    let digests = engine
        .run(&["image", "inspect", "--format", "{{json .RepoDigests}}", tag])
        .await?;
    let image = engine::pinned_reference(REPOSITORY, &digests)?;
    round_trip(engine, case, image).await
}

// A scratch root holding only this static binary as /fixture and an empty /tmp mount point.
fn archive(case: &Path) -> Result<PathBuf, String> {
    let root = case.join("image");
    fs::create_dir_all(root.join("tmp")).map_err(|error| format!("fixture root: {error}"))?;
    let current = std::env::current_exe().map_err(|error| format!("harness path: {error}"))?;
    fs::copy(current, root.join("fixture")).map_err(|error| format!("fixture binary: {error}"))?;
    fs::set_permissions(root.join("fixture"), fs::Permissions::from_mode(0o755))
        .map_err(|error| format!("fixture mode: {error}"))?;
    let archive = case.join("fixture.tar");
    let status = std::process::Command::new("tar")
        .arg("-C")
        .arg(&root)
        .args(["--owner=0", "--group=0", "--numeric-owner", "-cf"])
        .arg(&archive)
        .args(["fixture", "tmp"])
        .status()
        .map_err(|error| format!("tar did not start: {error}"))?;
    if !status.success() {
        return Err(format!("tar failed: {status}"));
    }
    Ok(archive)
}

async fn round_trip(engine: Engine, case: &Path, image: String) -> Result<(), String> {
    let state = case.join("state");
    fs::create_dir(&state).map_err(|error| format!("backend state: {error}"))?;
    let wrapper = engine.wrapper(case)?;
    let config = DockerBackendConfig {
        identity_mapping: ContainerIdentityMapping::Host,
        executable: wrapper
            .to_str()
            .ok_or("UTF-8 wrapper path required")?
            .to_owned(),
        state_directory: state,
        outbound_network: "none".into(),
        default_limits: ResourceLimits {
            memory_bytes: Some(64 * 1024 * 1024),
            cpu_cores: Some(1.0),
            pids: Some(32),
        },
        tmpfs_bytes: 8 * 1024 * 1024,
    };
    let backend = Arc::new(
        match engine {
            Engine::Podman => DockerBackend::new_podman(config),
            Engine::Docker => DockerBackend::new(config),
        }
        .map_err(|error| format!("backend: {error}"))?,
    );
    let mut spec = LaunchSpec::new("/fixture", "/tmp", "/tmp");
    spec.identity = RuntimeIdentity::Unix {
        uid: 10_001,
        gid: 10_001,
        supplementary_groups: Vec::new(),
    };
    spec.network = NetworkPolicy::None;
    spec.container_image = Some(image);
    spec.arguments = vec!["fixture".into()];
    spec.ensure_valid()
        .map_err(|error| format!("launch spec: {error}"))?;
    let process = backend
        .spawn(spec)
        .await
        .map_err(|error| format!("spawn: {error}"))?;
    let id = process.id().clone();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        process.write_stdin(b"sandbox-roundtrip\n").await?;
        process.close_stdin().await?;
        let mut output = Vec::new();
        while let Some(chunk) = process.read_stdout().await? {
            if output.len() + chunk.len() > 4_096 {
                return Err(orch_runtime::RuntimeError::OutputTooLarge);
            }
            output.extend(chunk);
        }
        let exit = process.wait().await?;
        Ok::<_, orch_runtime::RuntimeError>((exit, output))
    })
    .await;
    // Cleanup is judged before the result, as the original test did.
    backend
        .destroy(&id)
        .await
        .map_err(|error| format!("container fixture cleanup failed: {error}"))?;
    let (exit, output) = result
        .map_err(|_| "container fixture timed out".to_owned())?
        .map_err(|error| format!("container fixture I/O failed: {error}"))?;
    if !exit.is_success {
        return Err("container fixture exited unsuccessfully".into());
    }
    if output != ANSWER {
        return Err(format!(
            "container fixture answered {:?}",
            String::from_utf8_lossy(&output)
        ));
    }
    Ok(())
}

// Nothing of the case may outlive it: no container from the fixture, the image, or its files.
async fn cleanup(engine: Engine, case: &Path, tag: &str, is_imported: bool) -> Result<(), String> {
    let mut errors = Vec::new();
    if is_imported {
        let ancestor = format!("ancestor={tag}");
        match engine
            .run(&["ps", "--all", "--quiet", "--filter", &ancestor])
            .await
        {
            Ok(ids) if ids.trim().is_empty() => {}
            Ok(ids) => errors.push(format!(
                "containers survived: {}",
                ids.split_whitespace().collect::<Vec<_>>().join(" ")
            )),
            Err(error) => errors.push(error),
        }
        if let Err(error) = engine.run(&["rmi", "--force", tag]).await {
            errors.push(error);
        }
    }
    if case.exists()
        && let Err(error) = fs::remove_dir_all(case)
    {
        errors.push(format!("case directory: {error}"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
