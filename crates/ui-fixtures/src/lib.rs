//! Typed `uishot` fixture bundles serialized from real Gatehouse wire DTOs.

mod data;
mod scenarios;
mod scenarios_auth;
mod scenarios_coverage;
mod scenarios_routes;
mod scenarios_streaming;
mod scenarios_variants;
mod schema;

#[cfg(test)]
mod tests;

pub use scenarios::{
    CLOCK_EPOCH_MS, SAMPLE_ACCOUNT_ID, SAMPLE_SESSION_ID, SAMPLE_WORKFLOW_ID, SAMPLE_WORKSPACE_ID,
    bundle, scenario, scenario_names,
};
pub use schema::{FixtureBundle, Route, SCHEMA_VERSION, Scenario, SseEvent, SseRoute};
