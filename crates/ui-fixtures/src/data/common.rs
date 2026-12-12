use gatehouse_wire::{ActorId, CommandId, ProfileId, RequestId, SessionId, TurnId};
use serde::Serialize;
use uuid::Uuid;

/// Fixed UTC clock for deterministic UI renders (`2026-06-15T14:30:00Z`).
pub const CLOCK_EPOCH_MS: i64 = 1_781_533_800_000;

/// Fixed UTC timestamp in Unix seconds matching [`CLOCK_EPOCH_MS`].
pub const CLOCK_EPOCH_SECS: u64 = 1_781_533_800;

/// Sample profile `UUIDv7` used in fixture routes.
pub const SAMPLE_PROFILE_ID: &str = "01960000-0000-7000-8000-000000000011";

/// Sample active session `UUIDv7` used in fixture routes.
pub const SAMPLE_SESSION_ID: &str = "01960000-0000-7000-8000-000000000101";

/// Sample ended session `UUIDv7` used in fixture routes.
pub const SAMPLE_SECOND_SESSION_ID: &str = "01960000-0000-7000-8000-000000000102";

/// Sample archived / delegated child session `UUIDv7` used in fixture routes.
pub const SAMPLE_THIRD_SESSION_ID: &str = "01960000-0000-7000-8000-000000000103";

/// Sample secondary ready session `UUIDv7` used in checkpoint restore fixtures.
pub const SAMPLE_FOURTH_SESSION_ID: &str = "01960000-0000-7000-8000-000000000104";

/// Sample workspace slug used in fixture routes.
pub const SAMPLE_WORKSPACE_ID: &str = "ws-demo-api";

/// Sample scratch workspace slug used in fixture routes.
pub const SAMPLE_SCRATCH_WORKSPACE_ID: &str = "ws-demo-scratch";

/// Sample provider account slug used in fixture routes.
pub const SAMPLE_ACCOUNT_ID: &str = "acct-claude-primary";

/// Sample secondary provider account slug used in ambiguous-account fixtures.
pub const SAMPLE_SECOND_ACCOUNT_ID: &str = "acct-claude-backup";

/// Sample AI credential slug used in fixture routes.
pub const SAMPLE_CREDENTIAL_ID: &str = "cred-claude-key";

/// Sample general Git secret slug used in fixture routes.
pub const SAMPLE_GIT_SECRET_ID: &str = "sec-demo-git";

/// Sample general environment secret slug used in fixture routes.
pub const SAMPLE_ENV_SECRET_ID: &str = "sec-env-deploy";

/// Sample credentialless egress injection secret slug used in fixture routes.
pub const SAMPLE_EGRESS_SECRET_ID: &str = "sec-egress-anthropic";

/// Sample filtered Git SSH proxy secret slug used in fixture routes.
pub const SAMPLE_GIT_SSH_SECRET_ID: &str = "sec-git-ssh-github";

/// Sample `AssetFetch` credential slug used in remote asset fixture routes.
pub const SAMPLE_ASSET_SECRET_ID: &str = "asset-forge-token";

/// Sample `McpServer` stdio env credential slug used in external MCP fixture routes.
pub const SAMPLE_MCP_GIT_CREDENTIAL_ID: &str = "sec-mcp-git-token";

/// Sample `McpServer` HTTP header credential slug used in external MCP fixture routes.
pub const SAMPLE_MCP_LINEAR_CREDENTIAL_ID: &str = "sec-mcp-linear-key";

/// Sample network policy slug used in fixture routes.
pub const SAMPLE_POLICY_ID: &str = "policy-egress-api";

/// Sample default-allow network policy slug used in fixture routes.
pub const SAMPLE_ALLOW_POLICY_ID: &str = "policy-egress-allow";

/// Sample interactive-prompt network policy slug used in fixture routes.
pub const SAMPLE_PROMPT_POLICY_ID: &str = "policy-egress-prompt";

/// Sample service tunnel slug used in fixture routes.
pub const SAMPLE_TUNNEL_ID: &str = "tunnel-forge-https";

/// Sample workflow `UUIDv7` used in fixture routes.
pub const SAMPLE_WORKFLOW_ID: &str = "01960000-0000-7000-8000-000000000401";

/// Sample primary browser preview `UUIDv7` used in fixture routes.
pub const SAMPLE_PREVIEW_ID: &str = "01960000-0000-7000-8000-000000000410";

/// Sample secondary browser preview `UUIDv7` used in fixture routes.
pub const SAMPLE_SECOND_PREVIEW_ID: &str = "01960000-0000-7000-8000-000000000411";

pub fn actor_id() -> ActorId {
    "01960000-0000-7000-8000-000000000001"
        .parse()
        .expect("static UUIDv7 actor id")
}

pub fn secondary_actor_id() -> ActorId {
    "01960000-0000-7000-8000-000000000002"
        .parse()
        .expect("static UUIDv7 secondary actor id")
}

pub fn profile_id() -> ProfileId {
    SAMPLE_PROFILE_ID.parse().expect("static UUIDv7 profile id")
}

pub fn session_id() -> SessionId {
    SAMPLE_SESSION_ID.parse().expect("static UUIDv7 session id")
}

pub fn second_session_id() -> SessionId {
    SAMPLE_SECOND_SESSION_ID
        .parse()
        .expect("static UUIDv7 second session id")
}

pub fn third_session_id() -> SessionId {
    SAMPLE_THIRD_SESSION_ID
        .parse()
        .expect("static UUIDv7 third session id")
}

pub fn fourth_session_id() -> SessionId {
    SAMPLE_FOURTH_SESSION_ID
        .parse()
        .expect("static UUIDv7 fourth session id")
}

pub fn command_id() -> CommandId {
    "01960000-0000-7000-8000-000000000201"
        .parse()
        .expect("static UUIDv7 command id")
}

pub fn second_command_id() -> CommandId {
    "01960000-0000-7000-8000-000000000202"
        .parse()
        .expect("static UUIDv7 second command id")
}

pub fn third_command_id() -> CommandId {
    "01960000-0000-7000-8000-000000000203"
        .parse()
        .expect("static UUIDv7 third command id")
}

pub fn turn_id() -> TurnId {
    "01960000-0000-7000-8000-000000000301"
        .parse()
        .expect("static UUIDv7 turn id")
}

pub fn second_turn_id() -> TurnId {
    "01960000-0000-7000-8000-000000000302"
        .parse()
        .expect("static UUIDv7 second turn id")
}

pub fn third_turn_id() -> TurnId {
    "01960000-0000-7000-8000-000000000303"
        .parse()
        .expect("static UUIDv7 third turn id")
}

pub fn request_id() -> RequestId {
    SAMPLE_WORKFLOW_ID
        .parse()
        .expect("static UUIDv7 request id")
}

pub fn workflow_run_id() -> RequestId {
    "01960000-0000-7000-8000-000000000402"
        .parse()
        .expect("static UUIDv7 workflow run id")
}

pub fn approval_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000403"
        .parse()
        .expect("static UUIDv7 approval request id")
}

pub fn question_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000404"
        .parse()
        .expect("static UUIDv7 question request id")
}

pub fn goal_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000405"
        .parse()
        .expect("static UUIDv7 goal request id")
}

pub fn delegation_run_id() -> RequestId {
    "01960000-0000-7000-8000-000000000406"
        .parse()
        .expect("static UUIDv7 delegation run id")
}

pub fn fs_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000407"
        .parse()
        .expect("static UUIDv7 filesystem request id")
}

pub fn network_prompt_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000408"
        .parse()
        .expect("static UUIDv7 network prompt request id")
}

pub fn resolved_network_prompt_request_id() -> RequestId {
    "01960000-0000-7000-8000-000000000409"
        .parse()
        .expect("static UUIDv7 resolved network prompt request id")
}

pub fn git_ssh_prompt_request_id() -> RequestId {
    "01960000-0000-7000-8000-00000000040a"
        .parse()
        .expect("static UUIDv7 git ssh prompt request id")
}

pub fn preview_id() -> RequestId {
    SAMPLE_PREVIEW_ID.parse().expect("static UUIDv7 preview id")
}

pub fn second_preview_id() -> RequestId {
    SAMPLE_SECOND_PREVIEW_ID
        .parse()
        .expect("static UUIDv7 second preview id")
}

pub fn lease_uuid() -> Uuid {
    Uuid::parse_str("01960000-0000-7000-8000-000000000501").expect("static UUIDv7 lease id")
}

/// Paginated catalog wrapper matching Gatehouse `/api/v1/catalog/*` and `/api/v1/skills`.
#[derive(Debug, Clone, Serialize)]
pub struct Catalog<T> {
    pub items: Vec<Document<T>>,
    pub next: Option<String>,
}

/// Revisioned catalog row matching `mochiba-webui-api::Document`.
#[derive(Debug, Clone, Serialize)]
pub struct Document<T> {
    pub id: String,
    pub revision: u64,
    pub value: T,
}

/// Revisioned single resource matching `mochiba-webui-api::Versioned`.
#[derive(Debug, Clone, Serialize)]
pub struct Versioned<T> {
    pub revision: u64,
    pub value: T,
}
