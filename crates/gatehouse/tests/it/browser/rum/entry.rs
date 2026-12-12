use super::{
    super::model::Result,
    backend, bridge_journey, harness, journey,
    model::{CANARIES, MISSING, trace},
    runtime::{Mode, Runtime},
    rust_error,
};
use std::collections::BTreeMap;

enum Proof {
    Production(journey::Proof),
    Rust(bridge_journey::Proof),
}

pub async fn run(mode: Mode) -> Result {
    let assets = if matches!(mode, Mode::RustBridge) {
        harness::assets()?
    } else {
        BTreeMap::new()
    };
    let mut runtime = Runtime::start(mode, assets)
        .await
        .map_err(|error| redacted(&error.to_string(), &[]))?;
    let observed = if matches!(mode, Mode::RustBridge) {
        bridge_journey::run(&runtime.page, &runtime.front, runtime.source)
            .await
            .map(Proof::Rust)
    } else {
        journey::run(&runtime.page, &runtime.front, runtime.source)
            .await
            .map(Proof::Production)
    };
    if observed.is_err() {
        let _ = runtime.page.screenshot("rum-failure.png").await;
        // The console names a failed module or WASM load; redact it like every other failure text.
        if let Ok(logs) = runtime.page.driver.get_log("browser").await {
            let credentials = runtime.front.credentials().unwrap_or_default();
            for entry in logs {
                let line = format!("{} {}", entry.level, entry.message);
                eprintln!("browser: {}", redacted(&line, &credentials));
            }
            // The error and failed resource events the SDK delivered, so a check's mismatch can be read.
            for event in runtime
                .front
                .snapshot()
                .unwrap_or_default()
                .iter()
                .filter(|event| {
                    event["type"] == "error"
                        || event["resource"]["status_code"].as_u64() >= Some(400)
                })
            {
                let line = serde_json::json!([
                    event["type"],
                    event["error"]["message"],
                    event["error"]["stack"],
                    event["error"]["fingerprint"],
                    event["resource"]["url"],
                    event["context"]
                ]);
                eprintln!("intake: {}", redacted(&line.to_string(), &credentials));
            }
        }
    }
    let stopped = runtime.stop_services().await;
    let checked = match (observed, stopped) {
        (Ok(proof), Ok(())) => verify(&runtime, &proof, mode),
        (Err(primary), Err(cleanup)) => {
            Err(format!("{primary}; owned RUM shutdown: {cleanup}").into())
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
    };
    let removed = runtime.remove_scratch();
    let result = match (checked, removed) {
        (Ok(events), Ok(())) => {
            println!(
                "RUM {} passed: events={events} source={}",
                mode.capture_name(),
                runtime.source.unwrap_or("none")
            );
            Ok(())
        }
        (Err(primary), Err(cleanup)) => {
            Err(format!("{primary}; owned RUM scratch removal: {cleanup}").into())
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
    };
    result.map_err(|error: Box<dyn std::error::Error + Send + Sync>| {
        redacted(
            &error.to_string(),
            &runtime.front.credentials().unwrap_or_default(),
        )
    })
}

fn verify(runtime: &Runtime, proof: &Proof, mode: Mode) -> Result<usize> {
    let log = runtime.backend_log()?;
    let mut credentials = runtime.front.credentials()?;
    match proof {
        Proof::Production(proof) => {
            credentials.push(proof.csrf.clone());
            let events = proof.verify_final(&runtime.front)?;
            println!("RUM consent transitions={}", proof.revocation_calls);
            if let Some(collector) = &runtime.collector {
                collector.ensure_accepted()?;
            }
            let counters = backend::verify(
                &log,
                &proof.trace,
                matches!(mode, Mode::Trusted),
                &credentials,
            )?;
            if let Some(collector) = &runtime.collector {
                let exchanges = runtime.front.exchanges()?;
                let matching = exchanges
                    .iter()
                    .filter(|e| {
                        e.path == MISSING
                            && e.status == 404
                            && trace(e.response.as_deref())
                                .is_ok_and(|identity| identity == proof.trace)
                    })
                    .collect::<Vec<_>>();
                if matching.len() != 1 || runtime.front.otlp_requests()? != 0 {
                    return Err(
                        "one actual traced response must join separate trusted collector".into(),
                    );
                }
                let parent = trace(matching[0].request.as_deref())?;
                let spans =
                    collector.verify(&proof.trace, &parent.span_id, &proof.identity, &counters)?;
                println!(
                    "trusted OTLP receiver ca_sha256={} spans={spans}",
                    collector.ca_sha256
                );
            } else {
                let tls = runtime
                    .front
                    .server
                    .tls
                    .lock()
                    .map_err(|_| "TLS counters poisoned")?;
                if tls.certificate_alerts == 0 || runtime.front.otlp_requests()? != 0 {
                    return Err("untrusted collector must be refused before HTTP export".into());
                }
            }
            Ok(events)
        }
        Proof::Rust(proof) => {
            credentials.push(proof.csrf.clone());
            credentials.extend(rust_error::PRIVATE_FIELDS.iter().map(ToString::to_string));
            backend::ensure_private(&log, &credentials)?;
            proof.verify_final(&runtime.front, runtime.source)
        }
    }
}
pub(super) fn redacted(
    message: &str,
    credentials: &[String],
) -> Box<dyn std::error::Error + Send + Sync> {
    let mut message = message.to_owned();
    for value in CANARIES.iter().chain(rust_error::PRIVATE_FIELDS.iter()) {
        message = message.replace(value, "<redacted>");
    }
    for value in credentials.iter().filter(|value| !value.is_empty()) {
        message = message.replace(value, "<redacted>");
    }
    message.into()
}
