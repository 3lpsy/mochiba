use std::future::Future;
use std::time::Instant;

use gatehouse_wire::{
    AgentToolAuditOutcome, AgentToolKind, AgentToolRpcRequest, AgentToolRpcResponse, SessionId,
};
use mochiba_agent_tools_store::{
    AgentToolAudit as _, AgentToolAuditEntry, AgentToolContext, AgentToolTokens as _,
};
use mochiba_state::{Gatehouse, ServerError};
use serde_json::{Value, json};

use super::sessions::{list_sessions, read_session};
use super::sessions_ops::{read_session_files, send_session_message};
use super::spawn::launch_session;
use super::spawn_helpers::stop_session;
use super::spawn_jit::launch_orchestrator_session;

pub(super) const MAX_TOOL_RESULT_BYTES: usize = 65_536;
pub(super) use super::types::{ToolCallError, ToolCallOutput};

pub trait AgentToolExecutor {
    fn execute_agent_tool_rpc(
        &self,
        ctx: &AgentToolContext,
        request: AgentToolRpcRequest,
    ) -> impl Future<Output = Result<AgentToolRpcResponse, ServerError>> + Send;
}

impl AgentToolExecutor for Gatehouse {
    async fn execute_agent_tool_rpc(
        &self,
        ctx: &AgentToolContext,
        request: AgentToolRpcRequest,
    ) -> Result<AgentToolRpcResponse, ServerError> {
        match request {
            AgentToolRpcRequest::ListTools => {
                let tools = if ctx.effective_policy.enabled {
                    ctx.effective_policy.allowed_tools.iter().copied().collect()
                } else {
                    Vec::new()
                };
                Ok(AgentToolRpcResponse::Tools { tools })
            }
            AgentToolRpcRequest::CallTool { tool, arguments } => {
                Ok(Box::pin(execute_tool_call(self, ctx, tool, arguments)).await)
            }
        }
    }
}

#[derive(Default)]
struct AuditTarget {
    session_id: Option<SessionId>,
    template_id: Option<String>,
    path: Option<String>,
}

async fn execute_tool_call(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    tool: AgentToolKind,
    arguments: Value,
) -> AgentToolRpcResponse {
    let started = Instant::now();
    if !ctx.effective_policy.enabled || !ctx.effective_policy.allowed_tools.contains(&tool) {
        let outcome = AgentToolAuditOutcome::Denied {
            code: "tool_not_allowed".into(),
        };
        record_audit(server, ctx, tool, AuditTarget::default(), outcome, started).await;
        return AgentToolRpcResponse::CallResult {
            is_error: true,
            content: json!({"code": "tool_not_allowed", "error": "tool is not permitted by session policy"}),
        };
    }
    if server
        .check_agent_tool_rate_limit(
            ctx.session_id,
            ctx.effective_policy.limits.max_calls_per_minute,
        )
        .await
        .is_err()
    {
        let outcome = AgentToolAuditOutcome::Denied {
            code: "rate_limited".into(),
        };
        record_audit(server, ctx, tool, AuditTarget::default(), outcome, started).await;
        return AgentToolRpcResponse::CallResult {
            is_error: true,
            content: json!({"code": "rate_limited", "error": "rate limit exceeded"}),
        };
    }
    let result = dispatch_tool(server, ctx, tool, arguments).await;
    match result {
        Ok(output) => {
            let (content, truncated) = bound_result(output.content);
            let outcome = if truncated {
                AgentToolAuditOutcome::Failed {
                    code: "result_truncated".into(),
                }
            } else {
                AgentToolAuditOutcome::Allowed
            };
            let target = AuditTarget {
                session_id: output.target_session_id,
                template_id: output.target_template_id,
                path: output.target_path,
            };
            record_audit(server, ctx, tool, target, outcome, started).await;
            AgentToolRpcResponse::CallResult {
                is_error: truncated,
                content,
            }
        }
        Err(error) => {
            let outcome = if error.is_denied {
                AgentToolAuditOutcome::Denied {
                    code: error.code.into(),
                }
            } else {
                AgentToolAuditOutcome::Failed {
                    code: error.code.into(),
                }
            };
            let target = AuditTarget {
                session_id: error.target_session_id,
                template_id: error.target_template_id,
                path: error.target_path,
            };
            record_audit(server, ctx, tool, target, outcome, started).await;
            AgentToolRpcResponse::CallResult {
                is_error: true,
                content: json!({"code": error.code, "error": error.message}),
            }
        }
    }
}

async fn dispatch_tool(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    tool: AgentToolKind,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    match tool {
        AgentToolKind::ListSessions => list_sessions(server, ctx, arguments).await,
        AgentToolKind::ReadSessionTranscript => read_session(server, ctx, arguments).await,
        AgentToolKind::ReadSessionFiles => read_session_files(server, ctx, arguments).await,
        AgentToolKind::SendSessionMessage => send_session_message(server, ctx, arguments).await,
        AgentToolKind::LaunchChildSession => launch_session(server, ctx, arguments).await,
        AgentToolKind::LaunchJitOrchestrator => {
            Box::pin(launch_orchestrator_session(server, ctx, arguments)).await
        }
        AgentToolKind::StopChildSession => stop_session(server, ctx, arguments).await,
    }
}

fn bound_result(content: Value) -> (Value, bool) {
    let encoded_len = serde_json::to_vec(&content).map_or(usize::MAX, |bytes| bytes.len());
    if encoded_len <= MAX_TOOL_RESULT_BYTES {
        (content, false)
    } else {
        (
            json!({
                "error": "tool result exceeded 64 KiB cap",
                "truncated": true
            }),
            true,
        )
    }
}

async fn record_audit(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    tool: AgentToolKind,
    target: AuditTarget,
    outcome: AgentToolAuditOutcome,
    started: Instant,
) {
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let _ = server
        .record_agent_tool_audit(AgentToolAuditEntry {
            session_id: ctx.session_id,
            actor_id: ctx.actor_id,
            tool,
            target_session_id: target.session_id,
            target_template_id: target.template_id,
            target_path: target.path,
            outcome,
            latency_ms,
        })
        .await;
}
