const LOG_TARGET: &str = "gatehouse_server::http::logging";

pub(crate) async fn request_log(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use tracing::Instrument;
    let route = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or("unmatched", axum::extract::MatchedPath::as_str);
    let span = tracing::info_span!(
        target: LOG_TARGET,
        "http_request",
        method = %request.method(),
        route,
        trace_id = tracing::field::Empty,
        actor_id = tracing::field::Empty,
        session_id = tracing::field::Empty,
    );
    // With trace export on, a line names its trace so the two can be found from each other.
    if let Some(identity) = gatehouse_trace_context::current_identity() {
        span.record("trace_id", identity.trace_id.as_str());
    }
    async move {
        let started = std::time::Instant::now();
        tracing::debug!(target: LOG_TARGET, "request received");
        // Counts and time only: enough to tell a slow handler from a slow database.
        let (response, db) = gatehouse_trace_context::count_statements(next.run(request)).await;
        gatehouse_trace_context::note_statements(db);
        let status = response.status().as_u16();
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (db_statements, db_ms) = (db.count, db.elapsed_ms());
        let slow_request_ms =
            u64::try_from(gatehouse_logging::slow_request_threshold().as_millis())
                .unwrap_or(u64::MAX);
        if slow_request_ms > 0 && elapsed_ms >= slow_request_ms {
            tracing::warn!(target: LOG_TARGET,
                status,
                elapsed_ms,
                db_statements,
                db_ms,
                slow_request_ms,
                "slow request"
            );
        }
        let error = response
            .extensions()
            .get::<mochiba_state::ServerError>()
            .map(ToString::to_string)
            .or_else(|| match status {
                422 => Some("request JSON does not match the endpoint schema; check field types and enum values".to_owned()),
                415 => Some("request requires an application/json content type".to_owned()),
                _ => None,
            });
        if response.status().is_server_error() {
            tracing::error!(target: LOG_TARGET,
                status,
                elapsed_ms,
                db_statements,
                db_ms,
                error = error.as_deref(),
                "request completed"
            );
        } else if response.status().is_client_error() && !matches!(status, 401 | 404 | 409 | 410) {
            tracing::warn!(target: LOG_TARGET,
                status,
                elapsed_ms,
                db_statements,
                db_ms,
                error = error.as_deref(),
                "request completed"
            );
        } else {
            tracing::debug!(target: LOG_TARGET,
                status,
                elapsed_ms,
                db_statements,
                db_ms,
                error = error.as_deref(),
                "request completed"
            );
        }
        response
    }
    .instrument(span)
    .await
}
