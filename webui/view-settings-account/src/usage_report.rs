use crate::usage_report_tables::{
    AccountTable, ModelTable, UserTable, format_counter, format_estimate,
};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, RateCard, ReportScope, UsageReportQuery};

#[component]
pub fn UsageReportView(client: Client, is_admin: bool) -> Element {
    let harness = use_signal(String::new);
    let model = use_signal(String::new);
    let account_id = use_signal(String::new);
    let user_id = use_signal(String::new);
    let ratecard = use_signal(String::new);

    let card_api = client.clone();
    let cards = use_resource(move || {
        let api = card_api.clone();
        async move { api.ratecards().await }
    });

    let mut report = use_resource(move || {
        let api = client.clone();
        let query = UsageReportQuery {
            since: None,
            until: None,
            user_id: if is_admin { Some(user_id()) } else { None }.filter(|s| !s.trim().is_empty()),
            provider_account_id: Some(account_id()).filter(|s| !s.trim().is_empty()),
            model: Some(model()).filter(|s| !s.trim().is_empty()),
            harness: Some(harness()).filter(|s| !s.trim().is_empty()),
            ratecard: Some(ratecard()).filter(|s| !s.trim().is_empty()),
            limit: None,
        };
        async move { api.usage_report(&query).await }
    });

    let card_list = cards
        .read_unchecked()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();

    rsx! {
        div { class: "settings-heading",
            h2 { "Usage Report" }
            button { onclick: move |_| report.restart(), "Refresh" }
        }
        p {
            "Cross-session token and internal estimate rollups. Subscription sessions are tracked separately from API rate-card estimates; missing usage is shown as unknown, never zero."
        }
        ReportFilters { is_admin, harness, model, account_id, user_id, ratecard, cards: card_list }
        match &*report.read_unchecked() {
            None => rsx! { p { role: "status", "Loading usage report..." } },
            Some(Err(error)) => rsx! {
                p { role: "alert", "{error}" }
                button { onclick: move |_| report.restart(), "Retry" }
            },
            Some(Ok(data)) => {
                let unit = data.ratecard.as_ref().map(|card| card.value.unit.as_str());
                let scope_text = match data.scope {
                    ReportScope::Own => "Personal scope (your sessions only)",
                    ReportScope::Organization => "Organization scope (all matching sessions)",
                };
                rsx! {
                    p { class: "muted", "{scope_text} | Matched {data.sessions_matched} of {data.sessions_scanned} scanned sessions | Coverage: {data.coverage.observed} observed, {data.coverage.partial} partial, {data.coverage.unavailable} unavailable" }
                    if data.is_truncated {
                        p { role: "status", "Results reached the scan limit and are truncated." }
                    }
                    div { class: "management-fields full",
                        div {
                            h3 { "API metered sessions ({data.api.sessions})" }
                            p { "Input: {format_counter(&data.api.tokens.input)} | Output: {format_counter(&data.api.tokens.output)}" }
                            p { "Estimate: {format_estimate(data.api.estimate.as_ref(), unit)}" }
                        }
                        div {
                            h3 { "Subscription sessions ({data.subscription.sessions})" }
                            p { "Input: {format_counter(&data.subscription.tokens.input)} | Output: {format_counter(&data.subscription.tokens.output)}" }
                            p { class: "muted", "Excluded from API rate-card estimates." }
                        }
                    }
                    ModelTable { rows: data.by_model.clone(), unit: unit.map(str::to_owned) }
                    AccountTable { rows: data.by_account.clone(), unit: unit.map(str::to_owned) }
                    if is_admin {
                        UserTable { rows: data.by_user.clone(), unit: unit.map(str::to_owned) }
                    }
                }
            }
        }
    }
}

#[component]
fn ReportFilters(
    is_admin: bool,
    mut harness: Signal<String>,
    mut model: Signal<String>,
    mut account_id: Signal<String>,
    mut user_id: Signal<String>,
    mut ratecard: Signal<String>,
    cards: Vec<Document<RateCard>>,
) -> Element {
    rsx! {
        div { class: "management-fields full",
            label { "Harness"
                select {
                    aria_label: "Filter harness",
                    value: harness(),
                    onchange: move |e| harness.set(e.value()),
                    option { value: "", "All harnesses" }
                    option { value: "claude", "Claude" }
                    option { value: "codex", "Codex" }
                    option { value: "opencode", "OpenCode" }
                    option { value: "antigravity", "Antigravity" }
                    option { value: "acp", "ACP" }
                }
            }
            label { "Model"
                input {
                    aria_label: "Filter model",
                    value: model(),
                    placeholder: "Exact model ID",
                    oninput: move |e| model.set(e.value()),
                }
            }
            label { "Provider account ID"
                input {
                    aria_label: "Filter provider account",
                    value: account_id(),
                    placeholder: "Account ID",
                    oninput: move |e| account_id.set(e.value()),
                }
            }
            if is_admin {
                label { "User ID"
                    input {
                        aria_label: "Filter user ID",
                        value: user_id(),
                        placeholder: "Actor UUID",
                        oninput: move |e| user_id.set(e.value()),
                    }
                }
            }
            label { "API rate card"
                select {
                    aria_label: "Select rate card",
                    value: ratecard(),
                    onchange: move |e| ratecard.set(e.value()),
                    option { value: "", "No estimate" }
                    for row in cards {
                        option {
                            key: "{row.id}",
                            value: row.id.clone(),
                            "{row.value.revision} ({row.value.unit})"
                        }
                    }
                }
            }
        }
    }
}
