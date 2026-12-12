use gatehouse_wire::ProviderSessionId;
use orch_acp_wire::{AcpHeaderEntry, AcpMcpServer, Capabilities, Frame, Id, ModelSelector};
use orch_driver::{DriverError, DriverLaunchContext, McpBridgeTransport};
use serde_json::{Value, json};

use crate::transport::{HARNESS, Transport, invalid};

const MAX_INIT_FRAMES: usize = 16_384;

pub(crate) async fn initialize(io: &Transport) -> Result<Capabilities, DriverError> {
    io.request(
        1,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientInfo": { "name": "mochiba", "version": env!("CARGO_PKG_VERSION") },
            "clientCapabilities": {}
        }),
    )
    .await?;
    let result = response(io, 1)
        .await?
        .map_err(|_| invalid("ACP initialization rejected"))?;
    Capabilities::parse(&result).map_err(|_| invalid("agent must support ACP v1"))
}

pub(crate) struct Started {
    pub id: ProviderSessionId,
    pub models: ModelSelector,
    pub supports_plan: bool,
    pub capabilities: Capabilities,
}

pub(crate) async fn start(
    io: &Transport,
    ctx: &DriverLaunchContext,
    cwd: &str,
) -> Result<Started, DriverError> {
    let capabilities = initialize(io).await?;
    let mcp_servers = acp_mcp_servers(ctx);
    let (method, params) = if let Some(id) = &ctx.resume_provider_session_id {
        let method = capabilities
            .restoration
            .ok_or(DriverError::Unsupported {
                harness: HARNESS,
                operation: "provider session resume",
            })?
            .method();
        (
            method,
            json!({"cwd": cwd, "mcpServers": mcp_servers, "sessionId": id.as_str()}),
        )
    } else {
        (
            "session/new",
            json!({"cwd": cwd, "mcpServers": mcp_servers}),
        )
    };
    io.request(2, method, params).await?;
    let reply = response(io, 2)
        .await?
        .map_err(|_| invalid("ACP session start rejected"))?;
    let id = if let Some(id) = &ctx.resume_provider_session_id {
        if reply["sessionId"]
            .as_str()
            .is_some_and(|returned| returned != id.as_str())
        {
            return Err(invalid("resumed a different provider session"));
        }
        id.clone()
    } else {
        ProviderSessionId::parse(
            reply["sessionId"]
                .as_str()
                .ok_or_else(|| invalid("missing ACP session ID"))?,
        )?
    };
    let mut models =
        ModelSelector::parse(&reply).map_err(|_| invalid("invalid ACP model catalog"))?;
    if let Some(model) = &ctx.options.model
        && models.current.as_ref() != Some(model)
    {
        select_model(io, 3, &id, &models, model).await?;
        response(io, 3)
            .await?
            .map_err(|_| invalid("ACP agent rejected the selected model"))?;
        models.current = Some(model.clone());
    }
    let session_modes = &reply["modes"];
    let supports_plan = session_modes["availableModes"]
        .as_array()
        .is_some_and(|choices| {
            ["plan", "default"]
                .iter()
                .all(|mode_id| choices.iter().any(|mode| mode["id"] == *mode_id))
        });
    if ctx.options.is_plan_requested && !supports_plan {
        return Err(DriverError::Unsupported {
            harness: HARNESS,
            operation: "plan mode",
        });
    }
    if supports_plan && session_modes["currentModeId"] != mode_id(ctx.options.is_plan_requested) {
        set_mode(io, 4, &id, ctx.options.is_plan_requested).await?;
        response(io, 4)
            .await?
            .map_err(|_| invalid("ACP agent rejected the requested mode"))?;
    }
    Ok(Started {
        id,
        models,
        supports_plan,
        capabilities,
    })
}

pub(crate) fn acp_mcp_servers(ctx: &DriverLaunchContext) -> Vec<AcpMcpServer> {
    let mut servers = Vec::new();
    if let Some(bridge) = &ctx.mcp_bridge {
        match &bridge.transport {
            McpBridgeTransport::Stdio { command, args } => {
                servers.push(AcpMcpServer::Stdio {
                    name: "mochiba".into(),
                    command: command.clone(),
                    args: args.clone(),
                    env: Vec::new(),
                });
            }
            McpBridgeTransport::Http { url, .. } => {
                let mut headers = Vec::new();
                if let Some(secret) = &bridge.http_bearer_secret {
                    headers.push(AcpHeaderEntry {
                        name: "Authorization".into(),
                        value: format!("Bearer {}", secret.expose_secret()),
                    });
                }
                servers.push(AcpMcpServer::Http {
                    name: "mochiba".into(),
                    url: url.clone(),
                    headers,
                });
            }
        }
    }
    for external in &ctx.external_mcp_servers {
        match &external.transport {
            McpBridgeTransport::Stdio { command, args } => {
                servers.push(AcpMcpServer::Stdio {
                    name: external.id.clone(),
                    command: command.clone(),
                    args: args.clone(),
                    env: Vec::new(),
                });
            }
            McpBridgeTransport::Http { url, .. } => {
                servers.push(AcpMcpServer::Http {
                    name: external.id.clone(),
                    url: url.clone(),
                    headers: Vec::new(),
                });
            }
        }
    }
    servers
}

fn mode_id(enabled: bool) -> &'static str {
    if enabled { "plan" } else { "default" }
}

pub(crate) async fn set_mode(
    io: &Transport,
    request: i64,
    id: &ProviderSessionId,
    enabled: bool,
) -> Result<(), DriverError> {
    io.request(
        request,
        "session/set_mode",
        json!({"sessionId": id.as_str(), "modeId": mode_id(enabled)}),
    )
    .await
}

pub(crate) async fn select_model(
    io: &Transport,
    request: i64,
    id: &ProviderSessionId,
    models: &ModelSelector,
    model: &str,
) -> Result<(), DriverError> {
    if !models.values.is_empty() && !models.values.iter().any(|m| m == model) {
        return Err(invalid("model unavailable for this ACP agent"));
    }
    let (method, params) = models.option_id.as_ref().map_or_else(
        || {
            (
                "session/set_model",
                json!({"sessionId": id.as_str(), "modelId": model}),
            )
        },
        |key| {
            (
                "session/set_config_option",
                json!({"sessionId": id.as_str(), "configId": key, "value": model}),
            )
        },
    );
    io.request(request, method, params).await
}

async fn response(io: &Transport, request: i64) -> Result<Result<Value, i64>, DriverError> {
    for _ in 0..MAX_INIT_FRAMES {
        match io.next().await? {
            Some(Frame::Result {
                id: Id::Number(id),
                result,
            }) if id == request => return Ok(Ok(result)),
            Some(Frame::Error {
                id: Id::Number(id),
                code,
            }) if id == request => return Ok(Err(code)),
            Some(Frame::Notification { .. }) => {}
            Some(Frame::Request { id, method, .. }) if method == "session/request_permission" => {
                io.reply(&id, json!({"outcome": {"outcome": "cancelled"}}))
                    .await?;
            }
            Some(Frame::Request { id, .. }) => io.unsupported(&id).await?,
            _ => return Err(invalid("unexpected ACP initialization response")),
        }
    }
    Err(invalid("excessive ACP initialization updates"))
}
