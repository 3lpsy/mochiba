use serde::Serialize;

use crate::data::auth::{Principal, principal};
use crate::data::common::CLOCK_EPOCH_SECS;

#[derive(Debug, Clone, Serialize)]
pub struct ApiToken {
    pub id: String,
    pub principal: Principal,
    pub expires_at: u64,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiTokenPage {
    pub server_time: u64,
    pub items: Vec<ApiToken>,
    pub next: Option<String>,
}

fn api_token(id: &str, admin: bool, expires_at: u64, revoked: bool) -> ApiToken {
    ApiToken {
        id: id.to_owned(),
        principal: principal(admin),
        expires_at,
        revoked,
    }
}

pub fn api_tokens(populated: bool) -> ApiTokenPage {
    let items = if populated {
        vec![api_token(
            "tok-cli-01",
            true,
            CLOCK_EPOCH_SECS + 86_400 * 30,
            false,
        )]
    } else {
        Vec::new()
    };
    ApiTokenPage {
        server_time: CLOCK_EPOCH_SECS,
        items,
        next: None,
    }
}

pub fn member_api_tokens() -> ApiTokenPage {
    ApiTokenPage {
        server_time: CLOCK_EPOCH_SECS,
        items: vec![
            api_token("tok-scoped-01", false, CLOCK_EPOCH_SECS + 86_400 * 7, false),
            api_token(
                "tok-expired-02",
                false,
                CLOCK_EPOCH_SECS.saturating_sub(3_600),
                false,
            ),
            api_token("tok-revoked-03", false, CLOCK_EPOCH_SECS + 86_400 * 7, true),
        ],
        next: None,
    }
}

pub fn issued_api_token() -> serde_json::Value {
    serde_json::json!({
        "id": "tok-cli-02",
        "token": "mcb_fixture_one_time_token_01"
    })
}
