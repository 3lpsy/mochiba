use crate::OrchestratorError;
use gatehouse_cli::EnrollArgs;
use gatehouse_identity::EnrollmentToken;
use orch_control::{EnrollmentOptions, enroll_identity};
use std::io::Read;
use std::path::Path;
use std::time::Duration;
use zeroize::Zeroizing;

pub(super) async fn run_enroll(args: EnrollArgs) -> Result<(), OrchestratorError> {
    let token = read_token(&args.bootstrap_token_file)?;
    let ca = super::daemon::read_certificate(&args.server_ca)?;
    let installed = enroll_identity(EnrollmentOptions {
        endpoint: args.endpoint,
        trusted_server_ca_pem: String::from_utf8(ca).map_err(|_| invalid("CA must be PEM"))?,
        machine_name: args.machine_name,
        bootstrap_token: token,
        identity_directory: args.identity_dir.clone(),
        timeout: Duration::from_secs(args.timeout_seconds),
        poll_interval: Duration::from_secs(2),
    })
    .await
    .map_err(|error| invalid(&error.to_string()))?;
    println!(
        "{}",
        serde_json::json!({
            "orchestrator_id": installed.identity.binding.orchestrator_id,
            "profile_id": installed.identity.binding.profile_id,
            "identity_directory": args.identity_dir,
        })
    );
    Ok(())
}

fn read_token(path: &Path) -> Result<EnrollmentToken, OrchestratorError> {
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options
        .open(path)
        .map_err(|_| invalid("cannot open bootstrap token file"))?;
    let metadata = file
        .metadata()
        .map_err(|_| invalid("cannot inspect bootstrap token file"))?;
    if !metadata.is_file() || metadata.len() > 256 {
        return Err(invalid("invalid bootstrap token file"));
    }
    #[cfg(unix)]
    if metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err(invalid(
            "bootstrap token file must have private permissions and one link",
        ));
    }
    let mut value = Zeroizing::new(String::new());
    file.take(257)
        .read_to_string(&mut value)
        .map_err(|_| invalid("cannot read bootstrap token file"))?;
    EnrollmentToken::parse(value.trim().to_owned()).map_err(|_| invalid("invalid bootstrap token"))
}

fn invalid(message: &str) -> OrchestratorError {
    OrchestratorError::Standalone(message.into())
}
