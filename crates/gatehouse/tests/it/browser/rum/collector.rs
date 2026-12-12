use super::{
    super::model::Result,
    backend::{Counters, positive_counters},
    intake::receive,
    model::Trace,
    otlp::ObservedSpan,
    server::Server,
    tls::Identity,
};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

pub(super) const HEADER: &str = "Bearer private-export-canary";
pub(super) struct State {
    pub(super) spans: Vec<ObservedSpan>,
    pub(super) bodies: Vec<String>,
    pub(super) bytes: usize,
    /// The first batch the collector refused, and why; the exporter only sees a failed batch.
    failure: Option<String>,
}
pub struct Configuration {
    pub endpoint: String,
    pub ca_file: PathBuf,
    pub headers_file: PathBuf,
}
pub struct Collector {
    pub server: Server,
    state: Arc<Mutex<State>>,
    ca: String,
    pub ca_sha256: String,
}

impl Collector {
    pub async fn start(source: Option<String>, version: String) -> Result<Self> {
        let identity = Identity::collector()?;
        let ca = identity
            .ca
            .as_ref()
            .ok_or("fixture collector CA required")?
            .clone();
        let ca_sha256 = format!("{:x}", Sha256::digest(ca.as_bytes()));
        let state = Arc::new(Mutex::new(State {
            spans: Vec::new(),
            bodies: Vec::new(),
            bytes: 0,
            failure: None,
        }));
        let handler_state = state.clone();
        let authority = Arc::new(OnceLock::<String>::new());
        let handler_authority = authority.clone();
        let server = Server::start(&identity, move |request| {
            let source = source.clone();
            let version = version.clone();
            let authority = handler_authority.clone();
            let state = handler_state.clone();
            async move {
                let result =
                    receive(request, &authority, &state, source.as_deref(), &version).await;
                if let Err(error) = &result {
                    state
                        .lock()
                        .map_err(|_| "OTLP receiver state poisoned")?
                        .failure
                        .get_or_insert_with(|| error.to_string());
                }
                result
            }
        })
        .await?;
        authority
            .set(
                server
                    .origin
                    .strip_prefix("https://")
                    .ok_or("HTTPS collector required")?
                    .to_owned(),
            )
            .map_err(|_| "collector authority already set")?;
        Ok(Self {
            server,
            state,
            ca,
            ca_sha256,
        })
    }
    pub fn prepare(&self, directory: &Path) -> Result<Configuration> {
        let ca_file = directory.join("collector-ca.pem");
        let headers_file = directory.join("collector-headers.json");
        let mut ca = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&ca_file)?;
        ca.write_all(self.ca.as_bytes())?;
        let mut headers = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&headers_file)?;
        serde_json::to_writer(&mut headers, &serde_json::json!({"Authorization":HEADER}))?;
        Ok(Configuration {
            endpoint: format!("{}/v1/traces", self.server.origin),
            ca_file,
            headers_file,
        })
    }
    pub async fn close(&mut self) -> Result {
        self.server.close().await
    }
    /// Names the first refused batch, which the exporter's counters only count.
    pub fn ensure_accepted(&self) -> Result {
        let state = self
            .state
            .lock()
            .map_err(|_| "OTLP receiver state poisoned")?;
        match &state.failure {
            Some(reason) => Err(format!("trusted collector refused a batch: {reason}").into()),
            None => Ok(()),
        }
    }
    pub fn verify(
        &self,
        identity: &Trace,
        parent: &str,
        actor: &str,
        counters: &Counters,
    ) -> Result<usize> {
        if !self.server.is_closed() {
            return Err("trusted collector must close before verification".into());
        }
        self.ensure_accepted()?;
        positive_counters(counters)?;
        let tls = self
            .server
            .tls
            .lock()
            .map_err(|_| "TLS counters poisoned")?;
        let state = self
            .state
            .lock()
            .map_err(|_| "OTLP receiver state poisoned")?;
        if tls.completed == 0
            || tls.completed > 64
            || tls.certificate_alerts != 0
            || tls.other_failures != 0
            || u64::try_from(state.spans.len())? != counters["exported_spans"]
        {
            return Err("trusted collector failed or count differs from exported spans".into());
        }
        let matching: Vec<_> = state
            .spans
            .iter()
            .filter(|span| span.trace_id == identity.trace_id && span.span_id == identity.span_id)
            .collect();
        if matching.len() != 1 {
            return Err("one exported span must join real response".into());
        }
        let span = matching[0];
        let mut attributes = span.attributes.clone();
        // The handler looked the session up, so the span counts at least that statement.
        let statements = attributes.remove("gatehouse.db.statements");
        if span.parent_span_id != parent
            || span.name != "http.request.handle"
            || span.kind != 2
            || statements.and_then(|count| count.as_u64()).unwrap_or(0) == 0
            || attributes
                != std::collections::BTreeMap::from([
                    ("http.request.method".into(), serde_json::json!("GET")),
                    (
                        "http.route".into(),
                        serde_json::json!("/api/v1/sessions/{id}"),
                    ),
                    ("http.response.status_code".into(), serde_json::json!(404)),
                    ("gatehouse.actor_id".into(), serde_json::json!(actor)),
                ])
        {
            return Err("exported span did not join actual response and backend log".into());
        }
        Ok(state.spans.len())
    }
}
