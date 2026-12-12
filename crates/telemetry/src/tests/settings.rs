use crate::TracingSettings;

#[test]
fn disabled_settings_read_only_enablement() {
    let settings = TracingSettings::from_lookup("ORCH", "gatehouse-orchestrator", |key| {
        assert_eq!(key, "ORCH_TRACING_ENABLED");
        None
    })
    .unwrap();
    assert!(!settings.enabled);
    assert!(settings.ca_file.is_none());
}

#[test]
fn custom_ca_file_uses_only_the_enabled_service_prefix() {
    assert!(TracingSettings::default().ca_file.is_none());
    for prefix in ["GATEHOUSE", "ORCH"] {
        for value in [None, Some(""), Some("collector-ca.pem")] {
            let settings = TracingSettings::from_lookup(prefix, "gatehouse", |key| {
                match key.strip_prefix(prefix).unwrap() {
                    "_TRACING_ENABLED" => Some("true".into()),
                    "_TRACING_ENDPOINT" => {
                        Some("https://collector.example.invalid/v1/traces".into())
                    }
                    "_TRACING_CA_FILE" => value.map(str::to_owned),
                    _ => None,
                }
            })
            .unwrap();
            assert_eq!(
                settings.ca_file,
                value
                    .filter(|value| !value.is_empty())
                    .map(std::path::PathBuf::from)
            );
        }
    }
}

#[test]
fn enabled_settings_reject_unsafe_transport_and_sampling() {
    let mut settings = TracingSettings {
        enabled: true,
        endpoint: "https://collector.example.invalid/v1/traces".into(),
        ..TracingSettings::default()
    };
    assert!(settings.validate().is_ok());
    for endpoint in [
        "http://collector.example.invalid/",
        "https://user:secret@collector.example.invalid/",
        "https://collector.example.invalid/?secret=value",
        "https://collector.example.invalid/#secret",
    ] {
        settings.endpoint = endpoint.into();
        assert!(settings.validate().is_err());
    }
    settings.endpoint = "https://collector.example.invalid/v1/traces".into();
    for rate in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
        settings.sample_rate = rate;
        assert!(settings.validate().is_err());
    }
}
