use std::path::PathBuf;

/// Export of traces to an OTLP/HTTP collector. Off by default; the endpoint's credentials
/// live in `headers_file`, never here.
#[derive(Clone, Debug, PartialEq)]
pub struct TracingSettings {
    pub enabled: bool,
    pub endpoint: String,
    pub headers_file: Option<PathBuf>,
    pub ca_file: Option<PathBuf>,
    pub sample_rate: f64,
    pub service_name: String,
    pub environment: String,
}

impl Default for TracingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            headers_file: None,
            ca_file: None,
            sample_rate: 0.1,
            service_name: "gatehouse".into(),
            environment: "production".into(),
        }
    }
}

impl TracingSettings {
    /// Reads `<PREFIX>_TRACING_*`. Disabled, nothing but the switch is read.
    pub fn from_env(prefix: &str, service: &str) -> Result<Self, String> {
        Self::from_lookup(prefix, service, |key| std::env::var(key).ok())
    }

    pub fn from_lookup(
        prefix: &str,
        service: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let enabled = match get(&format!("{prefix}_TRACING_ENABLED")).as_deref() {
            None | Some("false" | "0" | "") => false,
            Some("true" | "1") => true,
            _ => return Err("TRACING_ENABLED must be true or false".into()),
        };
        let mut settings = Self {
            enabled,
            service_name: service.into(),
            ..Self::default()
        };
        if !enabled {
            return Ok(settings);
        }
        let value = |name: &str| get(&format!("{prefix}_TRACING_{name}"));
        settings.endpoint = value("ENDPOINT").unwrap_or_default();
        settings.headers_file = value("HEADERS_FILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        settings.ca_file = value("CA_FILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        settings.sample_rate = value("SAMPLE_RATE")
            .map_or(Ok(0.1), |v| v.parse())
            .map_err(|_| "TRACING_SAMPLE_RATE must be a finite ratio from 0 to 1")?;
        settings.service_name = value("SERVICE_NAME").unwrap_or(settings.service_name);
        settings.environment = value("ENVIRONMENT").unwrap_or(settings.environment);
        settings.validate()?;
        Ok(settings)
    }

    /// The startup line. It names neither the endpoint nor a header.
    pub fn describe(&self) -> String {
        if self.enabled {
            format!(
                "on, service {}, environment {}",
                self.service_name, self.environment
            )
        } else {
            "off".to_owned()
        }
    }

    /// Checks the settings an enabled exporter needs. Disabled, nothing is read or judged.
    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let endpoint = url::Url::parse(&self.endpoint)
            .map_err(|_| "TRACING_ENDPOINT must be a credential-free HTTPS URL")?;
        if endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || self.endpoint.chars().any(char::is_whitespace)
        {
            return Err("TRACING_ENDPOINT must be a credential-free HTTPS URL".into());
        }
        if !self.sample_rate.is_finite() || !(0.0..=1.0).contains(&self.sample_rate) {
            return Err("TRACING_SAMPLE_RATE must be a finite ratio from 0 to 1".into());
        }
        for value in [&self.service_name, &self.environment] {
            if value.is_empty()
                || value.len() > 64
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            {
                return Err("trace service and environment must be bounded identifiers".into());
            }
        }
        Ok(())
    }
}
