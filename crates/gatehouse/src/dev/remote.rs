use super::{config::Error, setup, worker};
pub(crate) use gatehouse_cli::WorkerArgs;
use gatehouse_wire::ProfileId;
use mochiba_enrollment::{EnrollmentService as _, MintEnrollment};
use mochiba_state::{Gatehouse, Principal};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
struct Bootstrap {
    endpoint: String,
    trust: String,
    profile_id: ProfileId,
    token: String,
    #[serde(default)]
    reserved_loopback_ports: Vec<u16>,
}
impl Drop for Bootstrap {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token.zeroize();
    }
}

pub(super) async fn publish(
    server: &Gatehouse,
    admin: &Principal,
    state: &setup::Setup,
    directory: &Path,
    endpoint: String,
    trust: String,
    reserved_loopback_ports: &[u16],
) -> Result<(), Error> {
    // Development certificates cover the Compose service name and native loopback tests.
    let port = endpoint
        .strip_prefix("https://gatehouse:")
        .or_else(|| endpoint.strip_prefix("https://localhost:"))
        .and_then(|port| port.parse::<u16>().ok());
    if port.is_none_or(|port| port == 0) {
        return Err("development worker endpoint must use HTTPS and gatehouse or localhost with a valid port".into());
    }
    setup::ensure_private(directory)?;
    let token = server
        .mint_enrollment(
            admin,
            MintEnrollment {
                machine_name: "development-worker".into(),
                profile_id: state.profile_id,
                requires_approval: false,
            },
        )
        .await?;
    let material = Bootstrap {
        endpoint,
        trust,
        profile_id: state.profile_id,
        token,
        reserved_loopback_ports: reserved_loopback_ports.to_vec(),
    };
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&zeroize::Zeroizing::new(serde_json::to_vec(&material)?))?;
    file.as_file().sync_all()?;
    file.persist(directory.join("bootstrap.json"))?;
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

fn read_bootstrap(directory: &Path) -> Result<Bootstrap, Error> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    setup::ensure_private(directory)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join("bootstrap.json"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err("worker bootstrap must be a private regular file".into());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err("worker bootstrap exceeds limit".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) async fn run_worker(args: WorkerArgs) -> Result<(), Error> {
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let directory = std::path::absolute(args.data_dir)?;
    let workspace = std::path::absolute(args.workspace)?;
    setup::ensure_private(&directory)?;
    std::fs::create_dir_all(&workspace)?;
    let bootstrap = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            if args.bootstrap_dir.join("bootstrap.json").exists() {
                return read_bootstrap(&args.bootstrap_dir);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await??;
    let identity_dir = directory.join("worker-identity");
    let identity = if identity_dir.join("identity.json").exists() {
        orch_control::load_identity(&identity_dir)?
    } else {
        orch_control::enroll_identity(orch_control::EnrollmentOptions {
            endpoint: bootstrap.endpoint.clone(),
            trusted_server_ca_pem: bootstrap.trust.clone(),
            machine_name: "development-worker".into(),
            bootstrap_token: gatehouse_identity::EnrollmentToken::parse(bootstrap.token.clone())?,
            identity_directory: identity_dir,
            timeout: Duration::from_secs(30),
            poll_interval: Duration::from_millis(200),
        })
        .await?
    };
    if identity.endpoint != bootstrap.endpoint
        || identity.server_ca_pem != bootstrap.trust
        || identity.identity.binding.profile_id != bootstrap.profile_id
    {
        return Err(
            "worker identity differs from development bootstrap; explicit recovery required".into(),
        );
    }
    let (worker, identity) =
        worker::connect(&directory, &workspace, &bootstrap.reserved_loopback_ports)?;
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let mut tasks = tokio::task::JoinSet::<Result<(), Error>>::new();
    let renewal_stop = shutdown.clone();
    tasks.spawn(async move {
        identity.renew_until_shutdown(renewal_stop).await?;
        Ok(())
    });
    tasks.spawn(async move {
        worker.run(shutdown).await?;
        Ok(())
    });
    let result = tokio::select! {
        _ = interrupt.recv() => Ok(()),
        _ = terminate.recv() => Ok(()),
        result = tasks.join_next() => result.ok_or("worker stopped")?.map_err(|_| "worker task failed")?,
    };
    let _ = stop.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    result
}
