use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::{networking, networking_traffic};
use mochiba_state::Gatehouse;

pub fn networking() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/network/presets", get(networking::presets))
        .route(
            "/api/v1/network/ssh/probe",
            post(networking::probe_ssh_host_key),
        )
        .route(
            "/api/v1/network/traffic/stream",
            get(networking_traffic::traffic_stream),
        )
        .route("/api/v1/network/policies", get(networking::policies))
        .route(
            "/api/v1/network/policies/simulate",
            post(networking::simulate),
        )
        .route(
            "/api/v1/network/policies/{id}",
            get(networking::policy)
                .put(networking::put_policy)
                .delete(networking::delete_policy),
        )
        .route(
            "/api/v1/network/policies/{id}/preview",
            post(networking::preview),
        )
        .route(
            "/api/v1/network/policies/{id}/rules/from-event",
            post(networking::promote_rule),
        )
        .route("/api/v1/network/tunnels", get(networking::tunnels))
        .route(
            "/api/v1/network/tunnels/{id}",
            get(networking::tunnel)
                .put(networking::put_tunnel)
                .delete(networking::delete_tunnel),
        )
}
