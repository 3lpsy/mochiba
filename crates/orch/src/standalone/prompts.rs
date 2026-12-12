use crate::OrchestratorError;
use gatehouse_wire::{ApprovalDecision, HarnessCommand, HarnessEvent};
use std::io::{self, Write};

pub(super) async fn attention_command(
    event: &HarnessEvent,
    interactive: bool,
) -> Result<Option<HarnessCommand>, OrchestratorError> {
    match event {
        HarnessEvent::ApprovalRequested { request_id, .. } => {
            ensure_interactive(interactive)?;
            let decision = read_line("Approve once? [y/N] ").await?;
            Ok(Some(HarnessCommand::RespondApproval {
                request_id: *request_id,
                decision: if decision.eq_ignore_ascii_case("y")
                    || decision.eq_ignore_ascii_case("yes")
                {
                    ApprovalDecision::AllowOnce
                } else {
                    ApprovalDecision::Deny
                },
            }))
        }
        HarnessEvent::UserInputRequested {
            request_id, prompt, ..
        } => {
            ensure_interactive(interactive)?;
            Ok(Some(HarnessCommand::RespondUserInput {
                request_id: *request_id,
                value: read_line(&format!("{prompt}: ")).await?,
            }))
        }
        HarnessEvent::NetworkPromptRequested {
            request_id,
            host,
            port,
            protocol,
            ..
        } => {
            ensure_interactive(interactive)?;
            let answer = read_line(&format!(
                "Allow network access to {host}:{port} ({protocol:?})? [o]nce/[s]ession/[N]o "
            ))
            .await?;
            let decision = match answer.to_ascii_lowercase().as_str() {
                "o" | "once" | "y" | "yes" => ApprovalDecision::AllowOnce,
                "s" | "session" => ApprovalDecision::AllowSession,
                _ => ApprovalDecision::Deny,
            };
            Ok(Some(HarnessCommand::RespondNetworkPrompt {
                request_id: *request_id,
                decision,
            }))
        }
        _ => Ok(None),
    }
}

fn ensure_interactive(is_interactive: bool) -> Result<(), OrchestratorError> {
    if is_interactive {
        Ok(())
    } else {
        Err(input_error(
            "the harness requested attention; rerun with --interactive to respond",
        ))
    }
}

async fn read_line(prompt: &str) -> Result<String, OrchestratorError> {
    let prompt = prompt.to_owned();
    tokio::task::spawn_blocking(move || {
        eprint!("{prompt}");
        io::stderr()
            .flush()
            .map_err(|error| input_error(format!("could not flush the prompt: {error}")))?;
        let mut value = String::new();
        io::stdin()
            .read_line(&mut value)
            .map_err(|error| input_error(format!("could not read the response: {error}")))?;
        Ok(value.trim().to_owned())
    })
    .await
    .map_err(|error| input_error(format!("interactive input task failed: {error}")))?
}

pub(super) fn load_assets(
    path: Option<&std::path::Path>,
) -> Result<Vec<gatehouse_wire::ResolvedAsset>, OrchestratorError> {
    use std::io::Read;
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let limit = gatehouse_wire::MAX_ASSET_COLLECTION_BYTES * 5;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| input_error("asset manifest is unavailable"))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| input_error("asset manifest could not be read"))?;
    if bytes.len() > limit {
        return Err(input_error("asset manifest is too large"));
    }
    serde_json::from_slice(&bytes).map_err(|_| input_error("asset manifest is invalid"))
}

pub(super) fn input_error(message: impl Into<String>) -> OrchestratorError {
    OrchestratorError::Standalone(message.into())
}
