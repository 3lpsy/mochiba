use std::collections::BTreeSet;

use gatehouse_wire::{
    ForgePermission, PreviewTunnel, PreviewTunnelList, PullRequest, PullRequests, PullReview,
    ReviewPatch,
};
use serde::Serialize;

use crate::data::common::{CLOCK_EPOCH_SECS, preview_id, second_preview_id, session_id};
use crate::data::session_filesystem_samples::SAMPLE_AUTH_DIFF;

#[derive(Debug, Clone, Serialize)]
pub struct Accepted {
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalOutput {
    pub is_running: bool,
    pub history_lost: bool,
    pub chunks: Vec<TerminalChunk>,
    pub next: u64,
    pub is_closed: bool,
}

pub fn terminal_accepted() -> Accepted {
    Accepted { accepted: true }
}

pub fn terminal_output() -> TerminalOutput {
    let text = concat!(
        "\x1b[32moperator@worker-alpha\x1b[0m:\x1b[34m/srv/workspaces/demo-api\x1b[0m$ cargo test -p mochiba-apiclient\r\n",
        "   Compiling mochiba-apiclient v0.1.3\r\n",
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.42s\r\n",
        "     Running unittests src/lib.rs\r\n",
        "running 18 tests\r\n",
        "test result: \x1b[32mok\x1b[0m. 18 passed; 0 failed; 0 ignored; 0 measured\r\n",
        "\x1b[32moperator@worker-alpha\x1b[0m:\x1b[34m/srv/workspaces/demo-api\x1b[0m$ "
    );
    TerminalOutput {
        is_running: true,
        history_lost: false,
        chunks: vec![TerminalChunk {
            sequence: 1,
            bytes: text.as_bytes().to_vec(),
        }],
        next: 1,
        is_closed: false,
    }
}

pub fn terminal_exited_output() -> TerminalOutput {
    let mut out = terminal_output();
    out.is_running = false;
    out.history_lost = true;
    out.is_closed = true;
    out
}

pub fn session_pulls() -> PullRequests {
    PullRequests {
        permissions: BTreeSet::from([
            ForgePermission::Read,
            ForgePermission::Push,
            ForgePermission::Open,
            ForgePermission::Review,
            ForgePermission::Merge,
        ]),
        items: vec![PullRequest {
            is_branch_review: false,
            is_branch_merge: false,
            number: 42,
            title: "Align browser API transport".to_owned(),
            head: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned(),
            base: "main".to_owned(),
            head_branch: "feat-api-transport".to_owned(),
            url: "https://git.example.invalid/demo/service/pulls/42".to_owned(),
        }],
        next: None,
    }
}

pub fn session_pull_review() -> PullReview {
    PullReview {
        files: vec![ReviewPatch {
            path: "webui/app/src/auth.rs".to_owned(),
            patch: Some(SAMPLE_AUTH_DIFF.to_owned()),
        }],
        next: None,
    }
}

pub fn editor_launch() -> serde_json::Value {
    serde_json::json!({ "url": "about:blank" })
}

pub fn preview_create_response() -> PreviewTunnel {
    PreviewTunnel {
        preview_id: preview_id(),
        session_id: session_id(),
        port: 3000,
        path: "/".to_owned(),
        url: "about:blank".to_owned(),
        created_at: CLOCK_EPOCH_SECS,
        expires_at: CLOCK_EPOCH_SECS + 3_000,
    }
}

pub fn preview_list_active() -> PreviewTunnelList {
    PreviewTunnelList {
        items: vec![
            preview_create_response(),
            PreviewTunnel {
                preview_id: second_preview_id(),
                session_id: session_id(),
                port: 5173,
                path: "/dashboard".to_owned(),
                url: "about:blank".to_owned(),
                created_at: CLOCK_EPOCH_SECS - 120,
                expires_at: CLOCK_EPOCH_SECS + 2_880,
            },
        ],
        available: true,
        unavailable_reason: None,
    }
}

pub fn preview_list_empty() -> PreviewTunnelList {
    PreviewTunnelList {
        items: Vec::new(),
        available: true,
        unavailable_reason: None,
    }
}

pub fn preview_list_unavailable() -> PreviewTunnelList {
    PreviewTunnelList {
        items: Vec::new(),
        available: false,
        unavailable_reason: Some(
            "Browser preview requires a separate preview origin and an orchestrator advertising ServiceTunnels."
                .to_owned(),
        ),
    }
}

pub fn policy_preview_allowed() -> serde_json::Value {
    serde_json::json!({
        "allowed": true,
        "decision": "allow",
        "reason": "Allowed by an explicit allow rule for the supplied addresses. This is a simulation, not a connection or access grant."
    })
}

pub fn policy_preview_prompt() -> serde_json::Value {
    serde_json::json!({
        "allowed": false,
        "decision": "prompt",
        "reason": "Unmatched public destination. In prompt mode, the session pauses and asks the user to allow once, allow for the session, or deny."
    })
}

pub fn enrollment_token() -> serde_json::Value {
    serde_json::json!({ "token": "mcb-enroll-fixture-token-01" })
}
