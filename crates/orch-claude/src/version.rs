use orch_driver::DriverError;
use semver::{Version, VersionReq};

const SUPPORTED_VERSIONS: &str = ">=2.1.205, <3.0.0";

pub(crate) fn parse_version(output: &str) -> Result<Version, DriverError> {
    let version = output
        .split_whitespace()
        .find_map(|part| {
            Version::parse(part.trim_matches(|char: char| {
                !char.is_ascii_alphanumeric() && char != '.' && char != '-' && char != '+'
            }))
            .ok()
        })
        .ok_or_else(|| {
            DriverError::protocol(
                gatehouse_wire::HarnessKind::Claude,
                "version output did not contain semantic version",
            )
        })?;
    ensure_supported(&version)?;
    Ok(version)
}

pub(crate) fn ensure_supported(version: &Version) -> Result<(), DriverError> {
    let requirement = VersionReq::parse(SUPPORTED_VERSIONS).map_err(|_| {
        DriverError::protocol(
            gatehouse_wire::HarnessKind::Claude,
            "internal supported-version requirement is invalid",
        )
    })?;
    if requirement.matches(version) {
        Ok(())
    } else {
        Err(DriverError::protocol(
            gatehouse_wire::HarnessKind::Claude,
            format!("version {version} is outside supported range {SUPPORTED_VERSIONS}"),
        ))
    }
}

pub(crate) fn ensure_supported_text(value: &str) -> Result<(), DriverError> {
    let version = Version::parse(value).map_err(|_| {
        DriverError::protocol(
            gatehouse_wire::HarnessKind::Claude,
            "system/init reported an invalid semantic version",
        )
    })?;
    ensure_supported(&version)
}
