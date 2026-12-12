use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;

use mochiba_apiclient::{ApiBytesResponse, ApiClient, ApiRequest, Method, Transport};
use serde::{Serialize, de::DeserializeOwned};

use crate::ApiError;
use crate::transport::{DefaultTransport, SharedTransport};

type AuthCallback = Rc<dyn Fn()>;
type Hold = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = ()>>>>;

#[derive(Clone)]
pub struct Client {
    api: ApiClient<SharedTransport>,
    csrf_token: Rc<RefCell<Option<String>>>,
    on_unauthenticated: Rc<RefCell<Option<AuthCallback>>>,
    hold: Rc<RefCell<Option<Hold>>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(None)
    }
}

impl PartialEq for Client {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.csrf_token, &other.csrf_token)
    }
}

impl Eq for Client {}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client([REDACTED])")
    }
}

impl Client {
    pub fn new(csrf_token: Option<String>) -> Self {
        Self::with_transport(DefaultTransport, csrf_token)
    }

    /// Creates a browser API client backed by a custom [`Transport`], such as `WebTransport`.
    pub fn with_transport<T: Transport + 'static>(
        transport: T,
        csrf_token: Option<String>,
    ) -> Self {
        Self {
            api: ApiClient::new(SharedTransport(Rc::new(transport))),
            csrf_token: Rc::new(RefCell::new(csrf_token)),
            on_unauthenticated: Rc::default(),
            hold: Rc::default(),
        }
    }

    pub fn set_on_unauthenticated(&self, callback: AuthCallback) {
        *self.on_unauthenticated.borrow_mut() = Some(callback);
    }

    /// Every request first awaits the future `hold` returns, so a signed-out client sends nothing.
    pub fn set_hold(&self, hold: Hold) {
        *self.hold.borrow_mut() = Some(hold);
    }

    /// Refresh all mounted views without replacing their in-flight state or drafts.
    pub fn refresh_csrf_token(&self, token: String) -> Result<(), ApiError> {
        ApiRequest::validated(
            Method::Post,
            "/api/v1/browser/logout",
            None,
            Some(&token),
            true,
        )?;
        *self.csrf_token.borrow_mut() = Some(token);
        Ok(())
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        self.request("GET", path, None, false).await
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl Serialize,
    ) -> Result<T, ApiError> {
        self.mutate("POST", path, value).await
    }

    pub async fn put<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl Serialize,
    ) -> Result<T, ApiError> {
        self.mutate("PUT", path, value).await
    }

    pub async fn patch<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl Serialize,
    ) -> Result<T, ApiError> {
        self.mutate("PATCH", path, value).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        self.request("DELETE", path, None, true).await
    }

    pub async fn delete_json<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl Serialize,
    ) -> Result<T, ApiError> {
        self.mutate("DELETE", path, value).await
    }

    pub(crate) async fn post_bytes(
        &self,
        path: &str,
        value: &impl Serialize,
    ) -> Result<ApiBytesResponse, ApiError> {
        let body = serde_json::to_string(value).map_err(|_| ApiError::Invalid)?;
        let (request, on_unauthenticated) =
            self.prepare(Method::Post, path, Some(body), true).await?;
        self.api
            .send_bytes(request)
            .await
            .map_err(ApiError::from)
            .inspect_err(|error| notify_unauthenticated(*error, on_unauthenticated.as_ref()))
    }

    async fn mutate<T: DeserializeOwned>(
        &self,
        method: &'static str,
        path: &str,
        value: &impl Serialize,
    ) -> Result<T, ApiError> {
        let body = serde_json::to_string(value).map_err(|_| ApiError::Invalid)?;
        self.request(method, path, Some(body), true).await
    }

    /// Awaits any active auth hold so signed-out callers do not open HTTP or SSE requests.
    pub async fn await_hold(&self) {
        let hold = self.hold.borrow().clone();
        if let Some(hold) = hold {
            hold().await;
        }
    }

    pub(crate) fn csrf_token_snapshot(&self) -> Option<String> {
        self.csrf_token.borrow().clone()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn notify_unauthenticated(&self) {
        if let Some(callback) = self.on_unauthenticated.borrow().clone() {
            callback();
        }
    }

    pub(crate) async fn request<T: DeserializeOwned>(
        &self,
        method: &'static str,
        path: &str,
        body: Option<String>,
        needs_csrf: bool,
    ) -> Result<T, ApiError> {
        let parsed_method = Method::parse(method)?;
        let (request, on_unauthenticated) =
            self.prepare(parsed_method, path, body, needs_csrf).await?;
        self.api
            .send_json(request)
            .await
            .map_err(ApiError::from)
            .inspect_err(|error| notify_unauthenticated(*error, on_unauthenticated.as_ref()))
    }

    async fn prepare(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
        needs_csrf: bool,
    ) -> Result<(ApiRequest, Option<AuthCallback>), ApiError> {
        // Held before the token is read: a request that waits out a sign-in carries the new one.
        self.await_hold().await;
        let csrf_token = self.csrf_token_snapshot();
        let request = ApiRequest::validated(method, path, body, csrf_token.as_deref(), needs_csrf)?;
        // Logout completion belongs to the auth owner, including its expected 401 response.
        let on_unauthenticated = (path != "/api/v1/browser/logout")
            .then(|| self.on_unauthenticated.borrow().clone())
            .flatten();
        Ok((request, on_unauthenticated))
    }
}

fn notify_unauthenticated(error: ApiError, callback: Option<&AuthCallback>) {
    if error == ApiError::Unauthenticated
        && let Some(callback) = callback
    {
        callback();
    }
}

pub(crate) fn segment(value: &str) -> Result<&str, ApiError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        || matches!(value, "." | "..")
    {
        return Err(ApiError::Invalid);
    }
    Ok(value)
}

pub(crate) fn after(path: &str, cursor: Option<&str>) -> String {
    match cursor {
        Some(cursor) => format!(
            "{path}?{}",
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("after", cursor)
                .finish()
        ),
        None => path.into(),
    }
}
