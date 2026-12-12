use std::time::Duration;

use http::{HeaderMap, HeaderValue};
use opentelemetry::trace::TraceContextExt;

use crate::{
    DatabaseSystem, Operation, Unit, current_identity, in_remote_context, is_plain_id,
    operation_result, parent, parse_parent, set_slow_query_threshold, slow_query_threshold,
};

mod line;

const PARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

#[test]
fn a_traceparent_is_taken_only_whole_lowercase_and_once() {
    let context = parse_parent(PARENT).unwrap();
    assert_eq!(
        context.trace_id().to_string(),
        "0af7651916cd43dd8448eb211c80319c"
    );
    assert!(context.is_sampled() && context.is_remote());
    for refused in [
        "",
        "01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        "00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01",
        "00-00000000000000000000000000000000-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319c-0000000000000000-01",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-extra",
    ] {
        assert!(parse_parent(refused).is_none(), "{refused}");
    }

    let mut headers = HeaderMap::new();
    headers.append("traceparent", HeaderValue::from_static(PARENT));
    assert!(parent(&headers).span().span_context().is_valid());
    // Two parents are no parent: nothing says which one is the caller's.
    headers.append("traceparent", HeaderValue::from_static(PARENT));
    assert!(!parent(&headers).span().span_context().is_valid());
}

#[tokio::test]
async fn work_another_process_asked_for_continues_its_trace_or_starts_fresh() {
    let continued = in_remote_context(Some(PARENT), async {
        current_identity().map(|identity| identity.trace_id)
    })
    .await;
    assert_eq!(
        continued.as_deref(),
        Some("0af7651916cd43dd8448eb211c80319c")
    );
    let refused = in_remote_context(Some("00-forged"), async { current_identity() }).await;
    assert_eq!(refused, None);
    assert_eq!(
        in_remote_context(None, async { current_identity() }).await,
        None
    );
}

#[test]
fn every_operation_has_its_own_dotted_name() {
    let mut names: Vec<&str> = Operation::ALL.iter().map(|op| op.name()).collect();
    assert!(names.iter().all(|name| name.contains('.')));
    assert!(names.iter().all(|name| Operation::is_name(name)));
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), Operation::ALL.len());
    assert!(!Operation::is_name("GET /api/v1/sessions"));
}

#[test]
fn only_plain_ids_may_ride_on_a_span() {
    assert!(is_plain_id("7f3a9c1e-0000-4000-8000-000000000001"));
    assert!(!is_plain_id(""));
    assert!(!is_plain_id("fix the failing test"));
    assert!(!is_plain_id(&"a".repeat(129)));
}

#[tokio::test]
async fn a_unit_returns_what_its_future_does_with_no_provider_installed() {
    let unit = Unit::new(Operation::SpeechSynthesize)
        .with_model("local/model:q4")
        .with_model("not a model name")
        .with_session("session-1")
        .with_action("respond_approval");
    assert_eq!(unit.run(async { 7 }).await, 7);
    let failed: Result<(), &str> =
        operation_result(Operation::SessionDispatch, async { Err("no") }).await;
    assert_eq!(failed, Err("no"));
    // Without a provider there is no trace to name on a log line.
    assert_eq!(current_identity(), None);
}

#[test]
fn the_slow_query_threshold_is_one_setting_for_the_process() {
    set_slow_query_threshold(Duration::from_millis(350));
    assert_eq!(slow_query_threshold(), Duration::from_millis(350));
    // No span is current, so this is only the warning's path.
    crate::database_query(DatabaseSystem::Postgresql, Duration::from_millis(400));
}

#[test]
fn only_kubernetes_takes_a_missing_or_replaced_object_as_an_answer() {
    assert!(Operation::KubernetesRequest.is_answer(404));
    assert!(Operation::KubernetesRequest.is_answer(409));
    assert!(!Operation::KubernetesRequest.is_answer(500));
    assert!(!Operation::ForgeCall.is_answer(404));
    assert!(Operation::ForgeCall.is_answer(204));
}

#[test]
fn outbound_units_name_a_known_destination_kind_and_no_other_unit_does() {
    for operation in Operation::ALL {
        let verb = operation.name().rsplit('.').next();
        match operation.destination() {
            Some(kind) => assert!(Operation::DESTINATIONS.contains(&kind), "{kind}"),
            None => assert!(!matches!(verb, Some("request" | "send" | "call"))),
        }
    }
    for kind in Operation::DESTINATIONS {
        assert!(
            Operation::ALL
                .iter()
                .any(|op| op.destination() == Some(kind))
        );
    }
}

#[tokio::test]
async fn outbound_notes_are_harmless_with_no_provider_installed() {
    let unit = Unit::new(Operation::WebhookSend).with_items(8);
    let answered = unit.run(async {
        crate::note_status(200);
        crate::note_resends(2);
        "ok"
    });
    assert_eq!(answered.await, "ok");
}

#[tokio::test]
async fn statements_are_counted_for_the_scope_they_ran_in_and_for_the_one_around_it() {
    let query = |ms| crate::database_query(DatabaseSystem::Postgresql, Duration::from_millis(ms));
    // Outside any scope a statement is counted nowhere.
    query(1);
    let (inner, outer) = crate::count_statements(async {
        query(2);
        let ((), inner) = crate::count_statements(async {
            query(3);
            tokio::task::yield_now().await;
            query(4);
        })
        .await;
        inner
    })
    .await;
    assert_eq!((inner.count, inner.elapsed_ms()), (2, 7));
    assert_eq!((outer.count, outer.elapsed_ms()), (3, 9));
}

// The scope hands back the future that outlives it, which is the point.
#[allow(clippy::async_yields_async)]
#[tokio::test]
async fn work_that_outlives_its_scope_counts_nowhere() {
    let query = || crate::database_query(DatabaseSystem::Sqlite, Duration::from_millis(5));
    let ((), around) = crate::count_statements(async {
        let (leftover, _) = crate::count_statements(async {
            query();
            // A stream's body or a spawned task keeps the context after its unit returned.
            crate::in_current_context(async move { query() })
        })
        .await;
        leftover.await;
    })
    .await;
    assert_eq!(around.count, 1);
}
