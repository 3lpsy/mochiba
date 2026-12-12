use gatehouse_wire::HarnessKind;
use orch_driver::DriverError;
use orch_opencode_wire::OpenCodeWireError;

pub(crate) fn protocol(message: impl Into<String>) -> DriverError {
    DriverError::protocol(HarnessKind::OpenCode, message)
}

pub(crate) fn wire(error: OpenCodeWireError) -> DriverError {
    match error {
        OpenCodeWireError::Json(_) => {
            protocol("OpenCode payload does not match the expected JSON schema")
        }
        error => protocol(error.to_string()),
    }
}

pub(crate) fn http(operation: &'static str) -> DriverError {
    protocol(format!("OpenCode {operation} request failed"))
}

pub(crate) fn timeout() -> DriverError {
    DriverError::Timeout(HarnessKind::OpenCode)
}

pub(crate) fn request_timeout(operation: &'static str) -> DriverError {
    protocol(format!("OpenCode {operation} timed out"))
}
