use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::ProfileId;

#[component]
pub fn AccountPicker(
    client: Client,
    refresh: Signal<u32>,
    profile: Option<ProfileId>,
    harness: String,
    mut selected: Signal<String>,
    mut runtime_default: Signal<bool>,
    mut models: Signal<Vec<String>>,
    mut model: Signal<String>,
    mut is_valid: Signal<bool>,
) -> Element {
    let api = client.clone();
    let mut accounts = use_resource(move || {
        let _ = refresh();
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.provider_accounts().await?,
                api.providers().await?,
                api.credentials().await?,
            ))
        }
    });
    let mut error = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut launch_supported = use_signal(|| true);
    let mut catalog_account = use_signal(String::new);
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let _ = refresh();
        let id = selected();
        let api = api.clone();
        async move {
            if *catalog_account.peek() != id {
                models.set(vec![]);
                catalog_account.set(id.clone());
            }
            error.set(String::new());
            loading.set(!id.is_empty());
            launch_supported.set(id.is_empty());
            if id.is_empty() {
                return;
            }
            match api.account_models(&id).await {
                Ok(catalog) => {
                    if selected() == id {
                        launch_supported.set(catalog.is_launch_supported);
                        models.set(catalog.models.into_iter().map(|m| m.id).collect());
                    }
                }
                Err(e) => {
                    if selected() == id {
                        error.set(e.to_string());
                    }
                }
            }
            if selected() == id {
                loading.set(false);
            }
        }
    });
    let rows = accounts
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|(accounts, providers, credentials)| {
            accounts
                .iter()
                .map(|row| {
                    let provider = providers
                        .iter()
                        .find(|p| p.value.id == row.value.provider_id);
                    let reason = if !row.value.enabled {
                        Some("Account disabled")
                    } else if !row.value.is_credential_usable {
                        Some("Credential access not granted")
                    } else if !profile.is_some_and(|id| row.value.allowed_profiles.contains(&id)) {
                        Some("Unavailable for this profile")
                    } else if !credentials.iter().any(|credential| {
                        credential.metadata.id == row.value.credential_id
                            && credential.metadata.is_active
                            && credential
                                .metadata
                                .ai
                                .as_ref()
                                .is_none_or(|binding| binding.provider_id == row.value.provider_id)
                            && profile.is_some_and(|id| {
                                credential.metadata.allowed_profiles.contains(&id)
                            })
                            && credential
                                .metadata
                                .allowed_harnesses
                                .iter()
                                .any(|kind| kind.to_string() == harness)
                    }) {
                        Some("Credential unavailable for this agent")
                    } else if !provider.is_some_and(|provider| {
                        provider.value.enabled && is_supported(&provider.value, &harness)
                    }) {
                        Some("Provider unavailable for this agent")
                    } else {
                        None
                    };
                    (row.value.id.clone(), row.value.label.clone(), reason)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let accounts_ready = *accounts.state().read() == UseResourceState::Ready
        && matches!(&*accounts.read(), Some(Ok(_)));
    let catalog_ready = *catalog.state().read() == UseResourceState::Ready;
    let available = rows
        .iter()
        .filter(|(_, _, reason)| reason.is_none())
        .map(|(id, _, _)| id.clone())
        .collect::<Vec<_>>();
    let mut hydrated_account_checked = use_signal(|| false);
    let has_available = !available.is_empty();
    let needs_choice = selected().is_empty() && !runtime_default() && has_available;
    use_effect(use_reactive!(|(available, accounts_ready, profile)| {
        if accounts_ready && profile.is_some() && !*hydrated_account_checked.peek() {
            hydrated_account_checked.set(true);
            let current = selected.peek().clone();
            if !current.is_empty() && !available.contains(&current) {
                selected.set(String::new());
                model.set(String::new());
            }
        }
        if accounts_ready
            && selected().is_empty()
            && !runtime_default()
            && let [id] = available.as_slice()
        {
            model.set(String::new());
            selected.set(id.clone());
        }
    }));
    let unavailable = !selected().is_empty()
        && !rows
            .iter()
            .any(|(id, _, reason)| *id == selected() && reason.is_none());
    let requires_model = accounts
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .is_some_and(|(accounts, providers, _)| {
            accounts
                .iter()
                .find(|account| account.value.id == selected())
                .is_some_and(|account| {
                    providers.iter().any(|provider| {
                        provider.value.id == account.value.provider_id
                            && (provider.value.endpoint.is_some()
                                || !provider.value.endpoints.is_empty())
                    })
                })
        });
    use_effect(use_reactive!(|(
        unavailable,
        requires_model,
        accounts_ready,
        catalog_ready,
        profile,
        needs_choice,
    )| {
        is_valid.set(
            accounts_ready
                && catalog_ready
                && profile.is_some()
                && !needs_choice
                && !unavailable
                && !loading()
                && launch_supported()
                && (!requires_model || !models.read().is_empty() || !model().trim().is_empty()),
        );
    }));
    rsx! {div{class:"account-picker",
        label{"Account" select{aria_label:"Provider account",disabled:!accounts_ready,value:if accounts_ready {if needs_choice {"__choose_account__".to_owned()}else{selected()}}else{"__accounts_pending__".to_owned()},onchange:move |e|{runtime_default.set(e.value().is_empty());selected.set(e.value());model.set(String::new());},
            if !accounts_ready { option{value:"__accounts_pending__",selected:true,disabled:true,if *accounts.state().read()==UseResourceState::Pending{"Loading accounts…"}else{"Accounts unavailable"}} }
            if accounts_ready && needs_choice { option{value:"__choose_account__",selected:true,disabled:true,"Choose an account"} }
            option{value:"",selected:accounts_ready && selected().is_empty() && !needs_choice,"Runtime default"}
            if !selected().is_empty() && !rows.iter().any(|(id,_,_)|*id==selected()) { option { value:selected(),selected:accounts_ready,disabled:true,"Selected account unavailable" } }
            for (id,label,reason) in rows {
                option { key:"{id}",value:id.clone(),selected:accounts_ready && selected()==id,disabled:reason.is_some(),"{label}" if let Some(reason)=reason { " · {reason}" } }
            }
        }}
        if *accounts.state().read() == UseResourceState::Pending {small{role:"status","Loading accounts…"}}
        if needs_choice { p { class:"error",role:"alert","Choose which account to use for this session." } }
        if unavailable { p { class:"error",role:"alert","Choose an available account. Your previous selection is kept." } }
        if !selected().is_empty() && !loading() && !launch_supported() && error().is_empty() {p{class:"error",role:"alert","This account cannot start a session with the selected agent."}}
        if loading(){small{role:"status","Loading models…"}}
        if requires_model && !loading() && models.read().is_empty() && model().trim().is_empty(){p{class:"error",role:"alert","This provider has no configured models. Enter a custom model below."}}
        if let Some(Err(e))=&*accounts.read_unchecked(){p{class:"error",role:"alert","{e}"}button{onclick:move |_|accounts.restart(),"Retry accounts"}}
        if !error().is_empty(){p{class:"error",role:"alert","Could not load models: {error}"}button{onclick:move |_|catalog.restart(),"Retry models"}}
        if unavailable || (accounts_ready && !has_available) {a{href:"/settings/accounts",onclick:move |event|{event.prevent_default();if let Err(failure)=mochiba_webui_settings_core::open_settings_page("accounts"){error.set(failure);}},"Set up accounts"}}
    }}
}
fn is_supported(provider: &gatehouse_webui_api::Provider, harness: &str) -> bool {
    if !provider.endpoints.is_empty() {
        return harness.parse().is_ok_and(|harness| {
            provider
                .endpoints
                .iter()
                .any(|endpoint| endpoint.protocol.is_harness_supported(harness))
        });
    }
    match provider.kind.as_str() {
        "anthropic_api" => matches!(harness, "claude" | "opencode"),
        "open_ai_api" => matches!(harness, "codex" | "opencode"),
        "gemini_api" => harness == "antigravity",
        "open_code_zen" => harness == "opencode",
        "claude_subscription" => harness == "claude",
        "codex_subscription" => harness == "codex",
        _ => false,
    }
}
