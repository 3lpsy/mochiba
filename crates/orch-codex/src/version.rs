use gatehouse_wire::HarnessKind;
use orch_driver::DriverError;
use semver::{Version, VersionReq};

pub(crate) const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const SUPPORTED_VERSIONS: &str = "=0.146.1";

pub(crate) const fn harness() -> HarnessKind {
    HarnessKind::Codex
}

pub(crate) fn parse_version(output: &str) -> Result<Version, DriverError> {
    let candidate = output
        .split_whitespace()
        .last()
        .ok_or_else(|| DriverError::protocol(harness(), "version output was empty"))?;
    Version::parse(candidate).map_err(|error| {
        DriverError::protocol(harness(), format!("could not parse version: {error}"))
    })
}

// The app server's user agent starts `<originator>/<version>`, the build version `--version` prints.
pub(crate) fn user_agent_version(user_agent: &str) -> Result<Version, DriverError> {
    user_agent
        .split_whitespace()
        .next()
        .and_then(|product| product.split_once('/'))
        .and_then(|(_, version)| Version::parse(version).ok())
        .ok_or_else(|| DriverError::protocol(harness(), "initialize did not report a version"))
}

pub(crate) fn ensure_supported(version: &Version) -> Result<(), DriverError> {
    let requirement = VersionReq::parse(SUPPORTED_VERSIONS)
        .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
    if requirement.matches(version) {
        Ok(())
    } else {
        Err(DriverError::protocol(
            harness(),
            format!("version {version} is outside tested range {SUPPORTED_VERSIONS}"),
        ))
    }
}
