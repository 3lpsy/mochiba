use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, AuthState, Client};
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_provider_api::{ApiProvider, use_api};

#[component]
pub fn App() -> Element {
    gatehouse_webui_logging::ensure_panic_hook();
    rsx! {
        ApiProvider {
            AuthShell {}
        }
    }
}

#[component]
fn AuthShell() -> Element {
    let api = use_api();
    let auth_generation = use_signal(|| 0_u64);
    let owner = use_hook(|| {
        crate::auth_owner::AuthOwner::new(std::rc::Rc::new(move |generation| {
            let mut auth_generation = auth_generation;
            if let Ok(mut value) = auth_generation.try_write() {
                *value = generation;
            }
        }))
    });
    let generation = auth_generation();
    let mut auth = use_signal(|| None::<AuthState>);
    let mut loading = use_signal(|| true);
    let mut connection_error = use_signal(String::new);
    let mut reauthenticate = use_signal(|| false);
    let mut unavailable = use_signal(std::collections::BTreeSet::new);
    use_context_provider(|| mochiba_webui_provider_workbench::polling::PollGate {
        reauthenticate,
        unavailable,
    });
    let initial_owner = owner.clone();
    let initial_client = api.browser_client(None);
    use_future(move || {
        load_identity(
            initial_client.clone(),
            initial_owner.begin(),
            auth,
            loading,
            connection_error,
        )
    });
    let retry_owner = owner.clone();
    let retry_client = api.browser_client(None);
    if loading() {
        return rsx! { main { class: "login", "Connecting to Gatehouse…" } };
    }
    if !connection_error().is_empty() {
        return rsx! { main { class:"login", p { role:"alert","{connection_error}" }
            button { onclick:move |_| { loading.set(true); connection_error.set(String::new()); spawn(load_identity(retry_client.clone(),retry_owner.begin(),auth,loading,connection_error)); }, "Retry connection" }
        } };
    }
    if let Some(state) = auth() {
        let workbench_owner = owner.clone();
        let expire_owner = owner.clone();
        rsx! {
            for state in [state] {
            div { key:"{state.principal.actor_id}", "inert": reauthenticate().then_some(""),
            AuthenticatedWorkbench {
                key:"{state.principal.actor_id}",
                csrf_token: state.csrf_token, principal: state.principal,
                owner: workbench_owner.clone(), generation,
                on_expired: move |()| reauthenticate.set(true),
                on_logout: move |()| {
                    auth.set(None); unavailable.write().clear(); reauthenticate.set(false);
                },
                on_reauthenticate: {
                    let expire_owner = expire_owner.clone();
                    move |()| { if expire_owner.ensure_invalidated_if(generation) { reauthenticate.set(true); } }
                },
            }
            }
            }
            if reauthenticate() {
                div { class:"reauth-overlay", role:"dialog", aria_modal:"true", aria_label:"Sign in again",
                    Login { owner:owner.clone(), on_login:move |state| { auth.set(Some(state)); unavailable.write().clear(); reauthenticate.set(false); } }
                }
            }
        }
    } else {
        rsx! { Login { owner:owner.clone(), on_login: move |state| {unavailable.write().clear(); auth.set(Some(state));} } }
    }
}

#[component]
fn AuthenticatedWorkbench(
    principal: gatehouse_webui_api::Principal,
    csrf_token: String,
    owner: crate::auth_owner::AuthOwner,
    generation: u64,
    on_expired: EventHandler<()>,
    on_logout: EventHandler<()>,
    on_reauthenticate: EventHandler<()>,
) -> Element {
    let api = use_api();
    let initial_token = csrf_token.clone();
    let client = use_hook(|| api.browser_client(Some(initial_token)));
    if let Err(error) = client.refresh_csrf_token(csrf_token) {
        return rsx! { p { role:"alert", "{error}" } };
    }
    let request_owner = owner.clone();
    client.set_on_unauthenticated(std::rc::Rc::new(move || {
        if request_owner.ensure_invalidated_if(generation) {
            on_expired.call(());
        }
    }));
    // Any view's request waits out a pending sign-in, whether or not its loop checks the gate.
    let gate = use_context::<mochiba_webui_provider_workbench::polling::PollGate>();
    client.set_hold(std::rc::Rc::new(move || Box::pin(gate.signed_in())));
    rsx! { crate::workbench::Workbench { client, principal, owner, generation, on_logout, on_reauthenticate } }
}

async fn load_identity(
    client: Client,
    attempt: crate::auth_owner::Attempt,
    mut auth: Signal<Option<AuthState>>,
    mut loading: Signal<bool>,
    mut error: Signal<String>,
) {
    let result = client.me().await;
    if !attempt.is_current() {
        return;
    }
    match result {
        Ok(state) => {
            if let Some(state) = attempt.accept(state) {
                auth.set(Some(state));
            }
        }
        Err(ApiError::Unauthenticated) => auth.set(None),
        Err(failure) => error.set(failure.to_string()),
    }
    loading.set(false);
}

#[component]
fn Login(owner: crate::auth_owner::AuthOwner, on_login: EventHandler<AuthState>) -> Element {
    let api = use_api();
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let config_client = api.browser_client(None);
    let mut config = use_resource(move || {
        let client = config_client.clone();
        async move { client.config().await }
    });
    let is_local = config
        .read()
        .as_ref()
        .is_some_and(|r| r.as_ref().is_ok_and(|c| c.local_login));
    let is_oidc = config
        .read()
        .as_ref()
        .is_some_and(|r| r.as_ref().is_ok_and(|c| c.oidc));
    rsx! {
        main { class: "login",
            form { class: "login-form", onsubmit: move |event| {
                event.prevent_default();
                if busy() || !is_local { return; }
                busy.set(true); error.set(String::new());
                let username=username(); let secret=std::mem::take(&mut *password.write());
                let attempt = owner.begin();
                let client = api.browser_client(None);
                spawn(async move {
                    let result = client.login(&username, &secret).await;
                    if !attempt.is_current() { return; }
                    match result {
                        Ok(_) => {
                            let result = client.me().await;
                            if !attempt.is_current() { return; }
                            match result {
                                Ok(state) => { if let Some(state) = attempt.accept(state) { on_login.call(state); } },
                                Err(e) => error.set(e.to_string()),
                            }
                        },
                        Err(e) => error.set(e.to_string()),
                    }
                    busy.set(false);
                });
            },
                a { class: "brand", href: "/", Icon { kind: Glyph::Brand, size: 22 } "mochiba" }
                h1 { "Your work, with agents." }
                p { class: "login-subtitle", "Sign in to your Gatehouse control plane." }
                if is_oidc { a { class: "button primary", href: "/api/v1/oidc/start", "Continue with your organization" } }
                if is_local {
                    label { r#for: "username", "Username" }
                    input { id: "username", autofocus:true, autocomplete: "username", required: true, value: username, oninput: move |e| username.set(e.value()) }
                    label { r#for: "password", "Password" }
                    input { id: "password", r#type: "password", autocomplete: "current-password", required: true, value: password, oninput: move |e| password.set(e.value()) }
                    button { class: "primary", disabled: busy(), r#type: "submit", if busy() { "Signing in…" } else { "Sign in" } }
                }
                if !error().is_empty() { p { role: "alert", class: "error", "{error}" } }
                match config.read().as_ref(){
                    None=>rsx!{p{"Loading sign-in options…"}},
                    Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{r#type:"button",onclick:move |_|config.restart(),"Retry"}},
                    Some(Ok(c)) if !c.local_login && !c.oidc => rsx!{p{role:"alert","No browser sign-in method is configured."}},
                    _=>rsx!{},
                }
            }
        }
    }
}
