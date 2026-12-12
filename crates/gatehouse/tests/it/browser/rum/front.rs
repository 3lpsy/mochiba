use super::{super::model::Result, model::Exchange, server::Server, tls::Identity};

use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

mod http;
use http::handle;

const INTAKE: &str = "/rum/v1/fixture-org/rum";
struct State {
    events: Vec<Value>,
    bytes: usize,
    exchanges: Vec<Exchange>,
    credentials: BTreeSet<String>,
    otlp_requests: u32,
    failure: bool,
}
pub struct Front {
    pub server: Server,
    state: Arc<Mutex<State>>,
    pub spki: String,
}

impl Front {
    pub async fn start(backend: u16, assets: BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let identity = Identity::front()?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        let state = Arc::new(Mutex::new(State {
            events: Vec::new(),
            bytes: 0,
            exchanges: Vec::new(),
            credentials: BTreeSet::new(),
            otlp_requests: 0,
            failure: false,
        }));
        let authority = Arc::new(OnceLock::<String>::new());
        let handler_authority = authority.clone();
        let handler_state = state.clone();
        let assets = Arc::new(assets);
        let server = Server::start(&identity, move |request| {
            let client = client.clone();
            let state = handler_state.clone();
            let authority = handler_authority.clone();
            let assets = assets.clone();
            async move {
                let result = handle(request, backend, &client, &authority, &state, &assets).await;
                if result.is_err() {
                    state
                        .lock()
                        .map_err(|_| "RUM front state poisoned")?
                        .failure = true;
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
                    .ok_or("HTTPS front required")?
                    .to_owned(),
            )
            .map_err(|_| "RUM front authority already set")?;
        Ok(Self {
            server,
            state,
            spki: identity.spki,
        })
    }
    pub fn snapshot(&self) -> Result<Vec<Value>> {
        let state = self.state.lock().map_err(|_| "RUM front state poisoned")?;
        if state.failure {
            return Err("loopback RUM front refused a request".into());
        }
        Ok(state.events.clone())
    }
    pub fn credentials(&self) -> Result<Vec<String>> {
        Ok(self
            .state
            .lock()
            .map_err(|_| "RUM front state poisoned")?
            .credentials
            .iter()
            .cloned()
            .collect())
    }
    pub fn exchanges(&self) -> Result<Vec<Exchange>> {
        Ok(self
            .state
            .lock()
            .map_err(|_| "RUM front state poisoned")?
            .exchanges
            .clone())
    }
    pub fn otlp_requests(&self) -> Result<u32> {
        Ok(self
            .state
            .lock()
            .map_err(|_| "RUM front state poisoned")?
            .otlp_requests)
    }
    pub async fn close(&mut self) -> Result {
        self.server.close().await
    }
}
