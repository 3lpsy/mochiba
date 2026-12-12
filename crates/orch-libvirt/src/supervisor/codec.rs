use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use orch_runtime::{ProcessSignal, RuntimeError};
use uuid::Uuid;

use super::protocol::{SupervisorEvent, SupervisorRequest};

/// Hard bound on one guest supervisor frame so untrusted guest bytes cannot exhaust host RAM.
pub(crate) const MAX_SUPERVISOR_LINE_BYTES: usize = 262_144;
const MAX_GUEST_ERROR_BYTES: usize = 256;

pub(crate) fn encode_request(request: &SupervisorRequest) -> Result<Vec<u8>, RuntimeError> {
    let mut encoded = serde_json::to_vec(request)
        .map_err(|_| RuntimeError::Backend("failed to encode supervisor request".to_owned()))?;
    encoded.push(b'\n');
    if encoded.len() > MAX_SUPERVISOR_LINE_BYTES {
        return Err(RuntimeError::OutputTooLarge);
    }
    Ok(encoded)
}

pub(crate) fn decode_event(line: &[u8]) -> Result<SupervisorEvent, RuntimeError> {
    if line.len() > MAX_SUPERVISOR_LINE_BYTES {
        return Err(RuntimeError::OutputTooLarge);
    }
    serde_json::from_slice(line).map_err(|_| {
        RuntimeError::Backend("guest supervisor sent an invalid event frame".to_owned())
    })
}

pub(crate) fn decode_chunk(data_base64: &str) -> Result<Vec<u8>, RuntimeError> {
    if data_base64.len() > MAX_SUPERVISOR_LINE_BYTES {
        return Err(RuntimeError::OutputTooLarge);
    }
    BASE64.decode(data_base64).map_err(|_| {
        RuntimeError::Backend("guest supervisor sent invalid base64 output".to_owned())
    })
}

pub(crate) fn encode_chunk(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

pub(crate) fn signal_name(signal: ProcessSignal) -> Result<&'static str, RuntimeError> {
    match signal {
        ProcessSignal::Interrupt => Ok("INT"),
        ProcessSignal::Terminate => Ok("TERM"),
        ProcessSignal::Kill => Ok("KILL"),
        ProcessSignal::Suspend | ProcessSignal::Resume => {
            Err(RuntimeError::Unsupported("VM process suspension"))
        }
    }
}

pub(crate) fn ensure_ready_uuid(
    event: SupervisorEvent,
    expected_uuid: Uuid,
) -> Result<(), RuntimeError> {
    match event {
        SupervisorEvent::Ready { domain_uuid, .. } => {
            let parsed = Uuid::parse_str(&domain_uuid).map_err(|_| {
                RuntimeError::Backend("guest supervisor returned an invalid domain UUID".to_owned())
            })?;
            if parsed != expected_uuid {
                return Err(RuntimeError::Backend(
                    "guest supervisor domain UUID did not match the launched VM".to_owned(),
                ));
            }
            Ok(())
        }
        SupervisorEvent::Error { message } => {
            let sanitized = sanitize_guest_error(&message);
            Err(RuntimeError::Backend(format!(
                "guest supervisor rejected session: {sanitized}"
            )))
        }
        _ => Err(RuntimeError::Backend(
            "guest supervisor did not complete Ready handshake".to_owned(),
        )),
    }
}

fn sanitize_guest_error(message: &str) -> String {
    let mut out = String::new();
    for ch in message.chars() {
        let safe = if ch.is_control() { ' ' } else { ch };
        if out.len() + safe.len_utf8() > MAX_GUEST_ERROR_BYTES {
            break;
        }
        out.push(safe);
    }
    out.trim().to_owned()
}
