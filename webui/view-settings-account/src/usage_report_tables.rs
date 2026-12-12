use dioxus::prelude::*;
use gatehouse_webui_api::{
    AccountBreakdown, BillingMode, ModelBreakdown, ObservedCounter, UserBreakdown,
};

#[component]
pub(super) fn ModelTable(rows: Vec<ModelBreakdown>, unit: Option<String>) -> Element {
    let unit_ref = unit.as_deref();
    rsx! {
        h3 { "By model" }
        if rows.is_empty() {
            p { class: "settings-empty", "No matching sessions." }
        } else {
            ul { class: "settings-list",
                for row in rows {
                    li { key: "{row.model}-{row.harness:?}-{row.billing_mode:?}",
                        strong { "{row.model}" }
                        span { class: "muted",
                            " | {row.harness:?} | {billing_label(row.billing_mode)} | {row.sessions} sessions | in {format_counter(&row.tokens.input)} / out {format_counter(&row.tokens.output)} | est {format_estimate(row.estimate.as_ref(), unit_ref)}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn AccountTable(rows: Vec<AccountBreakdown>, unit: Option<String>) -> Element {
    let unit_ref = unit.as_deref();
    rsx! {
        h3 { "By provider account" }
        if rows.is_empty() {
            p { class: "settings-empty", "No provider-attributed sessions." }
        } else {
            ul { class: "settings-list",
                for row in rows {
                    {
                        let label = row
                            .account_label
                            .clone()
                            .or_else(|| row.account_id.clone())
                            .unwrap_or_else(|| "Unattributed".to_owned());
                        let retired = if row.is_retired { " (retired)" } else { "" };
                        let key = format!(
                            "{}-{:?}",
                            row.account_id.as_deref().unwrap_or("none"),
                            row.billing_mode
                        );
                        rsx! {
                            li { key: "{key}",
                                strong { "{label}{retired}" }
                                span { class: "muted",
                                    " | {billing_label(row.billing_mode)} | {row.sessions} sessions | in {format_counter(&row.tokens.input)} / out {format_counter(&row.tokens.output)} | est {format_estimate(row.estimate.as_ref(), unit_ref)}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn UserTable(rows: Vec<UserBreakdown>, unit: Option<String>) -> Element {
    let unit_ref = unit.as_deref();
    rsx! {
        h3 { "By user" }
        if rows.is_empty() {
            p { class: "settings-empty", "No user sessions matched." }
        } else {
            ul { class: "settings-list",
                for row in rows {
                    {
                        let label = row
                            .username
                            .clone()
                            .unwrap_or_else(|| row.user_id.to_string());
                        rsx! {
                            li { key: "{row.user_id}",
                                strong { "{label}" }
                                span { class: "muted",
                                    " | {row.sessions} sessions | API in {format_counter(&row.api_tokens.input)} / out {format_counter(&row.api_tokens.output)} (est {format_estimate(row.api_estimate.as_ref(), unit_ref)}) | Sub in {format_counter(&row.subscription_tokens.input)} / out {format_counter(&row.subscription_tokens.output)}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn format_counter(counter: &ObservedCounter) -> String {
    match counter.known {
        None => "Unknown".to_owned(),
        Some(value) if counter.missing_intervals > 0 => format!("{value} (partial)"),
        Some(value) => value.to_string(),
    }
}

pub(super) fn format_estimate(counter: Option<&ObservedCounter>, unit: Option<&str>) -> String {
    let (Some(counter), Some(unit)) = (counter, unit) else {
        return "Not priced".to_owned();
    };
    match counter.known {
        None => "Unknown".to_owned(),
        Some(micro) => {
            let formatted = format!("{}.{:06} {unit}", micro / 1_000_000, micro % 1_000_000);
            if counter.missing_intervals > 0 {
                format!("{formatted} (partial)")
            } else {
                formatted
            }
        }
    }
}

fn billing_label(mode: BillingMode) -> &'static str {
    match mode {
        BillingMode::Api => "API",
        BillingMode::Subscription => "Subscription",
        BillingMode::Unknown => "Unclassified",
    }
}
