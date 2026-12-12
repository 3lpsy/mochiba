use std::sync::Mutex;

use tracing_subscriber::layer::SubscriberExt;

use super::*;

type Observed = (
    String,
    String,
    Vec<(&'static str, String)>,
    Option<String>,
    bool,
);
static OBSERVED: Mutex<Vec<Observed>> = Mutex::new(Vec::new());

fn report(event: &ErrorEvent<'_>) {
    OBSERVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((
            event.target.into(),
            event.message.clone(),
            event.fields.clone(),
            event.file.map(str::to_owned),
            event.line.is_some() && event.field("http_status") == Some("503"),
        ));
}

#[test]
fn error_events_carry_their_message_fields_and_callsite() {
    let subscriber = tracing_subscriber::registry().with(ErrorLayer(report));
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("ordinary local information");
        tracing::warn!("ordinary local warning");
        tracing::error!(
            http_status = 503,
            url = "/api/v1/sessions/7/commands",
            server_error = %"session 7 is busy",
            "API server failed: {}",
            "session 7 is busy"
        );
    });
    let observed = OBSERVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(observed.len(), 1);
    let (target, message, fields, file, has_line_and_status) = &observed[0];
    assert_eq!(target, module_path!());
    assert_eq!(message, "API server failed: session 7 is busy");
    assert_eq!(
        fields,
        &[
            ("http_status", "503".to_owned()),
            ("url", "/api/v1/sessions/7/commands".to_owned()),
            ("server_error", "session 7 is busy".to_owned()),
        ]
    );
    assert!(*has_line_and_status);
    assert!(
        file.as_deref()
            .is_some_and(|file| file.ends_with("tests/errors.rs"))
    );
}
