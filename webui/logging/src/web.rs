use crate::errors::{ErrorEvent, ErrorLayer};
use gatehouse_webui_provider_rum::{ClientError, ClientErrorKind, report_error};
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

pub(super) fn init() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let console = tracing_wasm::WASMLayer::new(
            tracing_wasm::WASMLayerConfigBuilder::new()
                .set_max_level(if cfg!(debug_assertions) {
                    tracing::Level::DEBUG
                } else {
                    tracing::Level::INFO
                })
                .build(),
        );
        let _ = tracing_subscriber::registry()
            .with(console)
            .with(ErrorLayer(report).with_filter(tracing_subscriber::filter::LevelFilter::ERROR))
            .try_init();
    });
}

pub(super) fn ensure_panic_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info.location();
            let message = info.payload_as_str().unwrap_or("panic");
            report_error(&ClientError {
                kind: ClientErrorKind::Panic,
                target: "mochiba_webui_logging::panic",
                message,
                fields: &[],
                file: location.map(std::panic::Location::file),
                line: location.map(std::panic::Location::line),
                column: location.map(std::panic::Location::column),
            });
            previous(info);
        }));
    });
}

// An event names its kind in an `error_kind` field; the bridge sends that as `context.error_kind`.
fn report(event: &ErrorEvent<'_>) {
    let fields: Vec<_> = event
        .fields
        .iter()
        .filter(|(key, _)| *key != "error_kind")
        .cloned()
        .collect();
    report_error(&ClientError {
        kind: ClientErrorKind::from_field(event.field("error_kind")),
        target: event.target,
        message: &event.message,
        fields: &fields,
        file: event.file,
        line: event.line,
        column: None,
    });
}
