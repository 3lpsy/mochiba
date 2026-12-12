use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use mochiba_apiclient::ApiClient;

use crate::transport::WebTransport;

/// Typed API client bound to the page's own origin and browser failure reporting.
pub type WebApiClient = ApiClient<WebTransport>;

/// Shared browser API transport and client provided through Dioxus context.
#[derive(Clone, Copy, PartialEq)]
pub struct ApiContext {
    client: Signal<Rc<WebApiClient>>,
    transport: Signal<WebTransport>,
}

impl ApiContext {
    pub(crate) fn new() -> Self {
        let transport = WebTransport::same_origin();
        let client = ApiClient::new(transport.clone());
        Self {
            client: Signal::new(Rc::new(client)),
            transport: Signal::new(transport),
        }
    }

    /// Returns the shared `ApiClient<WebTransport>` without subscribing to signal updates.
    pub fn client(&self) -> Rc<WebApiClient> {
        self.client.peek().clone()
    }

    /// Returns a cloned handle to the shared browser transport.
    pub fn transport(&self) -> WebTransport {
        self.transport.peek().clone()
    }

    /// Builds a `mochiba-webui-api::Client` backed by the shared [`WebTransport`].
    pub fn browser_client(&self, csrf_token: Option<String>) -> Client {
        Client::with_transport(self.transport(), csrf_token)
    }
}
